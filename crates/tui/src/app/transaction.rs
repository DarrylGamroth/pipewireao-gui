mod artifacts;

pub use artifacts::{ArtifactPicker, StagedArtifact};
use pipewireao_gui_native::rtc_session::PreparedUpdate;

use super::*;
use pipewireao_gui::{
    artifact::ParameterBinding,
    client::{NodeIdentity, PropertyValue},
    property_editor::observed_rtc_control,
    rtc::{UpdateBatch, UpdateProgress, transaction_graph},
};

#[derive(Default)]
pub struct Transaction {
    graph: usize,
    pub row: usize,
    pub(super) drafts: RtcPropertyDrafts,
    pub(super) reload: bool,
    pub(super) artifacts: Vec<StagedArtifact>,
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

pub enum TransactionRow<'a> {
    Scalar(ControlRow<'a>),
    Artifact {
        binding: &'a ParameterBinding,
        proposed: Option<&'a StagedArtifact>,
    },
}

pub(super) struct TransactionBatch {
    updates: UpdateBatch<PreparedUpdate>,
    scalar: Option<(String, BTreeMap<String, RtcScalar>)>,
}

impl TransactionBatch {
    pub(super) fn disconnected_status(self, rtc: &pipewireao_gui::rtc::RtcSnapshot) -> String {
        self.updates.disconnected_status(rtc)
    }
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
        !self.transaction_has_drafts()
            && self.transaction_batch.is_none()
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

    fn transaction_parameters(&self) -> &[ParameterBinding] {
        self.resolved_parameters.as_deref().unwrap_or_else(|| {
            self.mirrors
                .document()
                .map_or(&[], |document| document.parameters())
        })
    }

    pub fn transaction_rows(&self) -> Vec<TransactionRow<'_>> {
        let Some(graph) = self.transaction_graph() else {
            return Vec::new();
        };
        let (drafts, artifacts) = match &self.edit {
            Some(Edit::Confirm(submission) | Edit::Checking { submission, .. })
                if submission.from_transaction =>
            {
                (&submission.drafts, &submission.artifacts)
            }
            _ => (&self.transaction.drafts, &self.transaction.artifacts),
        };
        let mut rows = self
            .scalar_rows(graph, drafts)
            .map(TransactionRow::Scalar)
            .collect::<Vec<_>>();
        rows.extend(self.transaction_parameters().iter().filter_map(|binding| {
            if binding.graph != graph {
                return None;
            }
            Some(TransactionRow::Artifact {
                binding,
                proposed: artifacts
                    .iter()
                    .find(|artifact| artifact.prepared.binding == *binding),
            })
        }));
        rows
    }

    fn scalar_rows<'a>(
        &'a self,
        graph: &str,
        drafts: &'a RtcPropertyDrafts,
    ) -> impl Iterator<Item = ControlRow<'a>> {
        let values = self.rtc.snapshot_ref().properties.get(graph);
        let controls = rtc_graph_controls(self.graph.snapshot(), graph);
        controls
            .into_iter()
            .flat_map(|controls| &controls.properties)
            .filter_map(move |property| {
                let info = &property.info;
                let observed = values?.get(&info.name)?;
                if !observed_rtc_control(info, observed) {
                    return None;
                }
                Some(ControlRow {
                    key: &info.key,
                    observed,
                    proposed: drafts.proposed(&info.key),
                })
            })
    }

    pub fn transaction_is_editable(&self) -> bool {
        self.page == Page::Transaction
            && !self.busy()
            && self.edit.is_none()
            && self.write.is_none()
            && self.matches()
    }

    pub fn transaction_has_drafts(&self) -> bool {
        self.edit.is_none()
            && (self.transaction.drafts.has_drafts() || !self.transaction.artifacts.is_empty())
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
        if matches!(self.edit, Some(Edit::Artifact(_))) {
            return self.poll_artifact_picker();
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
        let previous_artifacts = self.transaction.artifacts.len();
        let mut staged = std::mem::take(&mut self.transaction.artifacts);
        staged.retain(|artifact| matches && self.artifact_binding_current(artifact));
        self.transaction.artifacts = staged;
        let cleared = (had_drafts && !self.transaction.drafts.has_drafts())
            || previous_artifacts != self.transaction.artifacts.len();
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
        let row = match row {
            TransactionRow::Scalar(row) => row,
            TransactionRow::Artifact { binding, .. } => {
                let result = ArtifactPicker::new(
                    (*binding).clone(),
                    self.rtc.snapshot_ref(),
                    &self.selected.as_ref().expect("verified RTC").record.label,
                );
                match result {
                    Ok(picker) => {
                        self.edit = Some(Edit::Artifact(Box::new(picker)));
                        self.status.clear();
                    }
                    Err(error) => self.error(error),
                }
                return;
            }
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
            self.transaction.artifacts.clear();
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
                artifacts: std::mem::take(&mut self.transaction.artifacts),
                from_transaction: true,
            }));
            self.status.clear();
        }
    }

    pub(super) fn artifact_picker_key(&mut self, mut picker: Box<ArtifactPicker>, key: KeyCode) {
        if key == KeyCode::Esc {
            return;
        }
        match picker.key(key) {
            Ok(()) => {
                self.status.clear();
                self.edit = Some(Edit::Artifact(picker));
            }

            Err(error) => {
                self.edit = Some(Edit::Artifact(picker));
                self.error(error);
            }
        }
    }

    fn poll_artifact_picker(&mut self) -> bool {
        let Some(Edit::Artifact(picker)) = &self.edit else {
            return false;
        };
        if !picker.belongs_to(self.rtc.snapshot_ref())
            || !self.matches()
            || !self.transaction_parameters().contains(&picker.binding)
        {
            self.edit = None;
            self.error("RTC binding changed during artifact preparation.".into());
            return true;
        }
        let Some(Edit::Artifact(mut picker)) = self.edit.take() else {
            unreachable!()
        };
        match picker.poll() {
            Some(Ok(Some(artifact))) => {
                let staged = &mut self.transaction.artifacts;
                if let Some(existing) = staged
                    .iter_mut()
                    .find(|entry| entry.prepared.binding == artifact.prepared.binding)
                {
                    *existing = artifact;
                } else {
                    staged.push(artifact);
                }
                self.status.clear();
                true
            }
            Some(Err(error)) => {
                self.error(error);
                true
            }
            result => {
                self.edit = Some(Edit::Artifact(picker));
                result.is_some()
            }
        }
    }

    fn artifact_binding_current(&self, artifact: &StagedArtifact) -> bool {
        artifact.belongs_to(self.rtc.snapshot_ref())
            && self
                .transaction_parameters()
                .contains(&artifact.prepared.binding)
    }

    pub(super) fn begin_transaction_batch(&mut self, submission: Submission) {
        let result = (|| {
            if !self.matches()
                || submission.artifacts.iter().any(|artifact| {
                    artifact.prepared.binding.graph != submission.graph
                        || !self.artifact_binding_current(artifact)
                })
            {
                return Err("RTC or parameter declaration changed. Review the transaction.".into());
            }
            let scalar = if submission.drafts.has_drafts() {
                Some(self.write_command(&submission)?)
            } else {
                None
            };
            transaction_graph(
                scalar.as_ref(),
                submission
                    .artifacts
                    .iter()
                    .map(|artifact| &artifact.prepared.binding),
            )?;
            Ok(scalar)
        })();
        let scalar = match result {
            Ok(scalar) => scalar,
            Err(error) => {
                self.restore_drafts(submission);
                self.error(error);
                return;
            }
        };
        let readback = scalar.as_ref().and_then(|command| match command {
            RtcCommand::PropertiesSet { graph, values } => Some((graph.clone(), values.clone())),
            _ => None,
        });
        let updates = scalar
            .into_iter()
            .map(PreparedUpdate::scalar)
            .chain(
                submission
                    .artifacts
                    .iter()
                    .map(|artifact| PreparedUpdate::artifact(&artifact.prepared)),
            )
            .collect();
        match UpdateBatch::new(self.rtc.snapshot_ref(), updates) {
            Ok(updates) => {
                self.transaction_batch = Some(TransactionBatch {
                    updates,
                    scalar: readback,
                });
                self.advance_transaction_batch();
            }
            Err(error) => self.error(error),
        }
    }

    pub(super) fn advance_transaction_batch(&mut self) -> bool {
        let Some(mut batch) = self.transaction_batch.take() else {
            return false;
        };
        let updates = &mut batch.updates;
        match updates.observe(self.rtc.snapshot_ref()) {
            UpdateProgress::Waiting => {
                self.transaction_batch = Some(batch);
                return false;
            }
            UpdateProgress::Stopped(reason) => self.error(updates.stopped_status(&reason)),
            UpdateProgress::Complete => {
                let total = updates.total();
                self.status = if total == 1 {
                    "Artifact acknowledged.".into()
                } else {
                    format!("All {total} operations acknowledged.")
                };
                if let Some((graph, expected)) = batch.scalar {
                    self.read_back_transaction(graph, expected, total);
                }
            }
            UpdateProgress::Ready => {
                if !self.matches() {
                    self.error(updates.stopped_status("RTC graph binding changed"));
                    return true;
                }
                let update = updates.next_update().expect("ready batch has an update");
                if update
                    .binding
                    .as_ref()
                    .is_some_and(|binding| !self.transaction_parameters().contains(binding))
                {
                    self.error(updates.stopped_status("RTC parameter declaration changed"));
                    return true;
                }
                match self
                    .submit_with_artifact(update.command.clone(), update.file.clone(), false)
                    .and_then(|request| updates.mark_submitted(&request))
                {
                    Ok(()) => {
                        self.status = format!(
                            "Submitting operation {} of {}…",
                            updates.acknowledged() + 1,
                            updates.total()
                        );
                        self.transaction_batch = Some(batch);
                    }
                    Err(error) => self.error(updates.stopped_status(&error)),
                }
            }
        }
        true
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
