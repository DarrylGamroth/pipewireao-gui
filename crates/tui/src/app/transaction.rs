use super::*;
use pipewireao_gui::{
    client::{NodeIdentity, PropertyValue},
    property_editor::observed_rtc_control,
};

#[derive(Default)]
pub struct Transaction {
    graph: usize,
    pub row: usize,
    pub(super) drafts: RtcPropertyDrafts,
    pub(super) reload: bool,
}

pub struct TransactionInput {
    key: PropertyKey,
    base: RtcScalar,
    source: NodeIdentity,
    revision: u64,
    replace: bool,
    pub text: String,
}

pub struct ControlRow<'a> {
    pub key: &'a PropertyKey,
    pub observed: &'a RtcScalar,
    pub proposed: Option<&'a PropertyValue>,
}

impl App {
    fn transaction_graphs(&self) -> &[String] {
        self.binding.as_ref().map_or(&[], |binding| &binding.graphs)
    }

    pub fn transaction_graph(&self) -> Option<&str> {
        self.transaction_graphs()
            .get(self.transaction.graph)
            .map(String::as_str)
    }

    pub fn can_switch_transaction_graph(&self, forward: bool) -> bool {
        !self.transaction.drafts.has_drafts()
            && self.edit.is_none()
            && self.write.is_none()
            && if forward {
                self.transaction.graph + 1 < self.transaction_graphs().len()
            } else {
                self.transaction.graph > 0
            }
    }

    pub fn switch_transaction_graph(&mut self, forward: bool) {
        if self.can_switch_transaction_graph(forward) {
            if forward {
                self.transaction.graph += 1;
            } else {
                self.transaction.graph -= 1;
            }
            self.transaction.row = 0;
            self.transaction.reload = true;
        }
    }

    pub fn transaction_rows(&self) -> Vec<ControlRow<'_>> {
        let Some(graph) = self.transaction_graph() else {
            return Vec::new();
        };
        let Some(controls) = rtc_graph_controls(self.graph.snapshot(), graph) else {
            return Vec::new();
        };
        let Some(values) = self.rtc.snapshot_ref().properties.get(graph) else {
            return Vec::new();
        };
        // Keep the preview visible during confirmation and preflight.
        let drafts = match &self.edit {
            Some(Edit::Confirm(submission) | Edit::Checking { submission, .. })
                if submission.from_transaction =>
            {
                &submission.drafts
            }
            _ => &self.transaction.drafts,
        };
        controls
            .properties
            .iter()
            .filter_map(|property| {
                let info = &property.info;
                let observed = values.get(&info.name)?;
                if !observed_rtc_control(info, observed) {
                    return None;
                }
                Some(ControlRow {
                    key: &info.key,
                    observed,
                    proposed: drafts.proposed(&info.key),
                })
            })
            .collect()
    }

    pub fn transaction_is_editable(&self) -> bool {
        self.page == Page::Transaction
            && !self.busy()
            && self.edit.is_none()
            && self.write.is_none()
            && self.matches()
    }

    pub fn transaction_has_drafts(&self) -> bool {
        self.transaction.drafts.has_drafts() && self.edit.is_none()
    }

    pub fn can_reload_transaction(&self) -> bool {
        self.rtc.snapshot_ref().connected
            && self.selected_owner_matches()
            && self.transaction_graph().is_some()
            && self.page == Page::Transaction
            && !self.busy()
            && self.edit.is_none()
            && self.write.is_none()
    }

    pub fn reload_transaction(&mut self) {
        if self.can_reload_transaction() {
            self.status.clear();
            self.transaction.reload = true;
            if !self.rtc.snapshot_ref().fresh_status
                && !self.busy()
                && let Err(error) = self.submit(RtcCommand::Status)
            {
                self.error(error);
            }
        }
    }

    pub(super) fn poll_transaction(&mut self) -> bool {
        if self.page != Page::Transaction {
            return false;
        }
        let Some(graph) = self.transaction_graph().map(str::to_owned) else {
            return false;
        };
        let matches = self.matches();
        let controls = rtc_graph_controls(self.graph.snapshot(), &graph);
        let had_drafts = self.transaction.drafts.has_drafts();
        if let Some(controls) = controls {
            self.transaction
                .drafts
                .reconcile(&graph, controls, self.rtc.snapshot_ref(), matches);
        } else {
            self.transaction.drafts = RtcPropertyDrafts::default();
        }
        let cleared = had_drafts && !self.transaction.drafts.has_drafts();
        if cleared {
            self.status = "Staged values cleared because the RTC binding changed.".into();
        }
        if matches
            && self.transaction.reload
            && !self.busy()
            && self.edit.is_none()
            && self.write.is_none()
        {
            self.transaction.reload = false;
            if let Err(error) = self.submit(RtcCommand::Properties { graph }) {
                self.error(error);
            }
            return true;
        }
        cleared
    }

    pub fn begin_transaction_edit(&mut self) {
        if !self.transaction_is_editable() {
            return;
        }
        let rows = self.transaction_rows();
        let Some(row) = rows.get(self.transaction.row.min(rows.len().saturating_sub(1))) else {
            return;
        };
        let graph = self
            .transaction_graph()
            .expect("a property row belongs to a graph");
        let controls = rtc_graph_controls(self.graph.snapshot(), graph)
            .expect("a property row has a control snapshot");
        self.edit = Some(Edit::Property(TransactionInput {
            key: row.key.clone(),
            base: row.observed.clone(),
            source: controls.source,
            revision: controls.prop_info_revision,
            replace: true,
            text: row
                .proposed
                .map_or_else(|| row.observed.value_text(), value_text),
        }));
        self.status.clear();
    }

    pub fn discard_transaction(&mut self) {
        if self.transaction_has_drafts() {
            self.transaction.drafts = RtcPropertyDrafts::default();
            self.status.clear();
        }
    }

    pub fn review_transaction(&mut self) {
        if self.transaction_is_editable() && self.transaction_has_drafts() {
            let graph = self
                .transaction_graph()
                .expect("drafts belong to a graph")
                .to_owned();
            self.edit = Some(Edit::Confirm(Submission {
                graph,
                drafts: std::mem::take(&mut self.transaction.drafts),
                from_transaction: true,
            }));
            self.status.clear();
        }
    }

    fn stage_transaction_input(&mut self, input: &TransactionInput) -> Result<(), String> {
        let graph = self
            .transaction_graph()
            .ok_or("No transaction graph configured")?
            .to_owned();
        let matches = self.matches();
        let controls = rtc_graph_controls(self.graph.snapshot(), &graph)
            .filter(|controls| {
                controls.source == input.source && controls.prop_info_revision == input.revision
            })
            .ok_or("The graph's property metadata changed. Edit again.")?;
        let rtc = self.rtc.snapshot_ref();
        let PropertyKey::Name(key) = &input.key else {
            return Err("The RTC requires a named property.".into());
        };
        if rtc
            .properties
            .get(&graph)
            .and_then(|values| values.get(key))
            != Some(&input.base)
        {
            return Err("The observed value changed. Edit again.".into());
        }
        self.transaction
            .drafts
            .reconcile(&graph, controls, rtc, matches);
        self.transaction
            .drafts
            .stage_text(&input.key, &input.text, controls, rtc)
    }

    pub(super) fn transaction_input(&mut self, mut input: TransactionInput, key: KeyCode) {
        match key {
            KeyCode::Esc => return,
            KeyCode::Enter => match self.stage_transaction_input(&input) {
                Ok(()) => {
                    self.status.clear();
                    return;
                }
                Err(error) => self.error(error),
            },
            KeyCode::Char(ch) if input.replace || input.text.len() < 256 => {
                if input.replace {
                    input.text.clear();
                    input.replace = false;
                }
                input.text.push(ch);
            }
            KeyCode::Backspace => {
                input.replace = false;
                input.text.pop();
            }
            _ => {}
        }
        self.edit = Some(Edit::Property(input));
    }

    pub(super) fn transaction_key(&mut self, key: KeyCode) -> bool {
        match key {
            KeyCode::Left | KeyCode::Right => self.switch_transaction_graph(key == KeyCode::Right),
            KeyCode::Up => self.transaction.row = self.transaction.row.saturating_sub(1),
            KeyCode::Down => {
                self.transaction.row =
                    (self.transaction.row + 1).min(self.transaction_rows().len().saturating_sub(1));
            }
            KeyCode::Enter => self.begin_transaction_edit(),
            KeyCode::Char('s') => self.reload_transaction(),
            KeyCode::Char('u') => self.review_transaction(),
            KeyCode::Delete => self.discard_transaction(),
            _ => return false,
        }
        true
    }
}

pub fn value_text(value: &PropertyValue) -> String {
    match value {
        PropertyValue::Boolean(value) => value.to_string(),
        PropertyValue::Integer(value) => value.to_string(),
        PropertyValue::Float(value) => value.to_string(),
        PropertyValue::Enumeration(value) => value.to_string(),
        PropertyValue::String(value) => value.clone(),
    }
}
