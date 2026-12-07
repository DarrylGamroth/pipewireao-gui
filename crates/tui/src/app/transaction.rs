mod artifacts;

pub use artifacts::{ArtifactImportView, ArtifactPicker, StagedArtifact};
use pipewireao_gui_native::rtc_session::PreparedUpdate;

use super::*;
use pipewireao_gui::{
    artifact::ParameterBinding,
    client::PropertyValue,
    property_editor::{RtcScalarProposal, observed_rtc_control},
    rtc::{UpdateBatch, UpdateProgress, transaction_graph},
};

#[derive(Default)]
pub struct Transaction {
    graph: usize,
    pub row: usize,
    pub(super) drafts: RtcPropertyDrafts,
    pub(super) reload: bool,
    pub(super) artifacts: Vec<StagedArtifact>,
    proposal: Option<Proposal>,
}

enum Proposal {
    Scalar(TransactionInput),
    Artifact {
        binding: ParameterBinding,
        prepared: Option<StagedArtifact>,
    },
}

#[derive(Clone)]
pub struct TransactionInput {
    proposal: RtcScalarProposal,
    replace: bool,
    staged: bool,
    pub text: String,
}

impl TransactionInput {
    pub fn staged_key(&self) -> Option<&PropertyKey> {
        self.staged.then_some(&self.proposal.key)
    }

    fn toggle_boolean(&mut self) -> bool {
        if !matches!(self.proposal.observed, RtcScalar::Bool(_)) {
            return false;
        }
        self.text = (self.text == "false").to_string();
        true
    }
}

pub struct ControlRow<'a> {
    pub info: &'a pipewireao_gui::client::PropInfoSnapshot,
    pub key: &'a PropertyKey,
    pub observed: &'a RtcScalar,
    pub proposed: Option<&'a PropertyValue>,
}

impl ControlRow<'_> {
    pub fn observed_text(&self) -> String {
        match self.observed {
            RtcScalar::Bool(value) => checkbox(*value).into(),
            value => value.value_text(),
        }
    }

    pub fn proposed_text(&self) -> String {
        match self.proposed {
            Some(PropertyValue::Boolean(value)) => checkbox(*value).into(),
            Some(value) => value_text(value),
            None => "—".into(),
        }
    }
}

pub enum TransactionRow<'a> {
    Scalar(ControlRow<'a>),
    Artifact {
        binding: &'a ParameterBinding,
        proposed: Option<&'a StagedArtifact>,
    },
}

impl TransactionRow<'_> {
    pub fn label(&self) -> &str {
        match self {
            Self::Scalar(row) => pipewireao_gui::property_editor::property_display_name(row.info),
            Self::Artifact { binding, .. } => &binding.title,
        }
    }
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
            self.transaction.proposal = None;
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
        self.transaction_rows_for(true)
    }

    pub fn transaction_targets(&self) -> Vec<TransactionRow<'_>> {
        self.transaction_rows_for(false)
    }

    fn transaction_rows_for(&self, staged: bool) -> Vec<TransactionRow<'_>> {
        let Some(graph) = self.transaction_graph() else {
            return Vec::new();
        };
        let (drafts, artifacts) = match &self.edit {
            Some(Edit::Checking { submission, .. }) if submission.from_transaction => {
                (&submission.drafts, &submission.artifacts)
            }
            _ => (&self.transaction.drafts, &self.transaction.artifacts),
        };
        let mut rows = self
            .scalar_rows(graph, drafts)
            .filter(|row| row.proposed.is_some() == staged)
            .map(TransactionRow::Scalar)
            .collect::<Vec<_>>();
        rows.extend(self.transaction_parameters().iter().filter_map(|binding| {
            if binding.graph != graph {
                return None;
            }
            let proposed = artifacts
                .iter()
                .find(|artifact| artifact.prepared.binding == *binding);
            (proposed.is_some() == staged).then_some(TransactionRow::Artifact { binding, proposed })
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
                    info,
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
            let background = self.page != Page::Transaction;
            if let Err(error) = self.submit_request(RtcCommand::Properties { graph }, background) {
                self.error(error);
            }
            return true;
        }
        cleared
    }

    pub fn choose_transaction_target(&mut self) {
        if self.transaction_is_editable() && !self.transaction_targets().is_empty() {
            self.edit = Some(Edit::TransactionTarget(0));
        }
    }

    pub(super) fn transaction_target_key(&mut self, row: usize, key: KeyCode) {
        match key {
            KeyCode::Esc => {}
            KeyCode::Enter => self.select_transaction_target(row),
            key => {
                let row = match key {
                    KeyCode::Up => row.saturating_sub(1),
                    KeyCode::Down => {
                        (row + 1).min(self.transaction_targets().len().saturating_sub(1))
                    }
                    _ => row,
                };
                self.edit = Some(Edit::TransactionTarget(row));
            }
        }
    }

    fn select_transaction_target(&mut self, index: usize) {
        if !self.transaction_is_editable() {
            return;
        }
        let targets = self.transaction_targets();
        self.transaction.proposal = match targets.get(index) {
            Some(TransactionRow::Scalar(row)) => {
                self.scalar_input(row, false).map(Proposal::Scalar)
            }
            Some(TransactionRow::Artifact { binding, .. }) => Some(Proposal::Artifact {
                binding: (*binding).clone(),
                prepared: None,
            }),
            None => return,
        };
        self.transaction.row = self.transaction_rows().len();
        self.status.clear();
    }

    fn scalar_input(&self, row: &ControlRow<'_>, staged: bool) -> Option<TransactionInput> {
        let graph = self.transaction_graph()?;
        let controls = rtc_graph_controls(self.graph.snapshot(), graph)?;
        let proposal =
            RtcScalarProposal::new(graph, row.key, controls, self.rtc.snapshot_ref()).ok()?;
        Some(TransactionInput {
            proposal,
            replace: true,
            staged,
            text: row
                .proposed
                .map_or_else(|| row.observed.value_text(), value_text),
        })
    }

    pub fn begin_transaction_edit(&mut self) {
        if !self.transaction_is_editable() {
            return;
        }
        let rows = self.transaction_rows();
        match rows.get(self.transaction.row) {
            Some(TransactionRow::Scalar(row)) => {
                if let Some(input) = self.scalar_input(row, true) {
                    self.edit_transaction_scalar(input);
                }
            }
            Some(TransactionRow::Artifact { binding, .. }) => {
                self.pick_transaction_artifact((*binding).clone(), true);
            }
            None => match &self.transaction.proposal {
                Some(Proposal::Scalar(input)) => {
                    self.edit_transaction_scalar(input.clone());
                }
                Some(Proposal::Artifact { binding, .. }) => {
                    self.pick_transaction_artifact(binding.clone(), false);
                }
                None => self.choose_transaction_target(),
            },
        }
    }

    fn edit_transaction_scalar(&mut self, mut input: TransactionInput) {
        self.status.clear();
        if input.toggle_boolean() {
            if let Err(error) = self.apply_transaction_input(input) {
                self.error(error);
            }
        } else {
            input.replace = true;
            self.edit = Some(Edit::Property(input));
        }
    }

    fn pick_transaction_artifact(&mut self, binding: ParameterBinding, staged: bool) {
        let result = ArtifactPicker::new(
            binding,
            self.rtc.snapshot_ref(),
            &self.selected.as_ref().expect("verified RTC").record.label,
        );
        match result {
            Ok(mut picker) => {
                picker.staged = staged;
                self.edit = Some(Edit::Artifact(Box::new(picker)));
                self.status.clear();
            }
            Err(error) => self.error(error),
        }
    }

    pub fn transaction_proposal(&self) -> Option<[String; 3]> {
        match self.transaction.proposal.as_ref()? {
            Proposal::Scalar(input) => {
                let graph = self.transaction_graph()?;
                let row = self
                    .scalar_rows(graph, &self.transaction.drafts)
                    .find(|row| row.key == &input.proposal.key);
                let label = row.as_ref().map_or_else(
                    || match &input.proposal.key {
                        PropertyKey::Name(name) => name.clone(),
                        PropertyKey::Id(id) => id.to_string(),
                    },
                    |row| {
                        pipewireao_gui::property_editor::property_display_name(row.info).to_owned()
                    },
                );
                let observed = row
                    .as_ref()
                    .map_or_else(|| "Unobserved".into(), ControlRow::observed_text);
                let proposed = if matches!(input.proposal.observed, RtcScalar::Bool(_)) {
                    checkbox(input.text == "true").into()
                } else {
                    input.text.clone()
                };
                Some([label, observed, proposed])
            }
            Proposal::Artifact { binding, prepared } => Some([
                binding.title.clone(),
                "Unobserved".into(),
                prepared.as_ref().map_or_else(
                    || "Select artifact".into(),
                    |artifact| artifact.prepared.preview.file.clone(),
                ),
            ]),
        }
    }

    pub fn transaction_proposal_conflict(&self) -> Option<String> {
        let Proposal::Scalar(input) = self.transaction.proposal.as_ref()? else {
            return None;
        };
        let graph = self.transaction_graph()?;
        let controls = rtc_graph_controls(self.graph.snapshot(), graph)?;
        input
            .proposal
            .validate(graph, controls, self.rtc.snapshot_ref())
            .err()
    }

    pub fn can_add_transaction_proposal(&self) -> bool {
        self.transaction_is_editable()
            && match &self.transaction.proposal {
                Some(Proposal::Scalar(input)) => self
                    .validate_transaction_input(input, &mut RtcPropertyDrafts::default())
                    .is_ok(),
                Some(Proposal::Artifact {
                    prepared: Some(artifact),
                    ..
                }) => {
                    self.transaction.artifacts.len() < 64 && self.artifact_binding_current(artifact)
                }
                _ => false,
            }
    }

    pub fn add_transaction_proposal(&mut self) {
        if !self.transaction_is_editable() {
            return;
        }
        match self.transaction.proposal.take() {
            Some(Proposal::Scalar(input)) => {
                let mut drafts = std::mem::take(&mut self.transaction.drafts);
                let result = self.validate_transaction_input(&input, &mut drafts);
                self.transaction.drafts = drafts;
                if let Err(error) = result {
                    self.transaction.proposal = Some(Proposal::Scalar(input));
                    self.error(error);
                    return;
                }
            }
            Some(Proposal::Artifact {
                binding,
                prepared: Some(artifact),
            }) if self.transaction.artifacts.len() < 64
                && self.artifact_binding_current(&artifact) =>
            {
                debug_assert_eq!(artifact.prepared.binding, binding);
                self.transaction.artifacts.push(artifact);
            }
            proposal => {
                self.transaction.proposal = proposal;
                return;
            }
        }
        self.transaction.row = self.transaction_rows().len();
        self.status.clear();
    }

    pub fn remove_transaction_row(&mut self, index: usize) {
        if !self.transaction_is_editable() {
            return;
        }
        match self.transaction_rows().get(index) {
            Some(TransactionRow::Scalar(row)) => {
                let key = row.key.clone();
                self.transaction.drafts.remove(&key);
            }
            Some(TransactionRow::Artifact { binding, .. }) => {
                let binding = (*binding).clone();
                self.transaction
                    .artifacts
                    .retain(|entry| entry.prepared.binding != binding);
            }
            None => return,
        }
        self.transaction.row = self.transaction.row.min(self.transaction_rows().len());
    }

    pub fn can_discard_transaction(&self) -> bool {
        self.edit.is_none()
            && (self.transaction_has_drafts() || self.transaction.proposal.is_some())
    }

    pub fn discard_transaction(&mut self) {
        if self.can_discard_transaction() {
            self.transaction.drafts = RtcPropertyDrafts::default();
            self.transaction.artifacts.clear();
            self.transaction.proposal = None;
            self.transaction.row = 0;
            self.status.clear();
        }
    }

    pub(super) fn transaction_submitted(&mut self) {
        self.transaction.proposal = None;
        self.transaction.row = 0;
    }

    pub fn transaction_conflicts(&self) -> bool {
        self.transaction
            .drafts
            .has_conflict(self.rtc.snapshot_ref())
    }

    pub fn keep_transaction_proposals(&mut self) {
        if !self.transaction_is_editable() || !self.transaction_conflicts() {
            return;
        }
        let Some(graph) = self.transaction_graph() else {
            return;
        };
        let Some(controls) = rtc_graph_controls(self.graph.snapshot(), graph) else {
            return;
        };
        let matches = self.matches();
        match self
            .transaction
            .drafts
            .rebase(controls, self.rtc.snapshot_ref(), matches)
        {
            Ok(()) => self.status.clear(),
            Err(error) => self.error(error),
        }
    }

    pub fn submit_transaction(&mut self) {
        if self.transaction_is_editable()
            && self.transaction_has_drafts()
            && !self.transaction_conflicts()
        {
            let graph = self
                .transaction_graph()
                .expect("drafts belong to a graph")
                .to_owned();
            let submission = Submission {
                graph,
                drafts: std::mem::take(&mut self.transaction.drafts),
                artifacts: std::mem::take(&mut self.transaction.artifacts),
                from_transaction: true,
            };
            self.status.clear();
            self.confirm(submission);
        }
    }

    pub(super) fn artifact_picker_key(&mut self, mut picker: Box<ArtifactPicker>, key: KeyCode) {
        if key == KeyCode::Esc {
            if picker.back() {
                self.status.clear();
                self.edit = Some(Edit::Artifact(picker));
            }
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
                if picker.staged {
                    if let Some(existing) = self
                        .transaction
                        .artifacts
                        .iter_mut()
                        .find(|entry| entry.prepared.binding == artifact.prepared.binding)
                    {
                        *existing = artifact;
                    }
                } else {
                    self.transaction.proposal = Some(Proposal::Artifact {
                        binding: picker.binding.clone(),
                        prepared: Some(artifact),
                    });
                }
                self.status.clear();
                true
            }
            Some(Err(error)) => {
                if picker.import_view().is_some() {
                    self.edit = Some(Edit::Artifact(picker));
                }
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
                self.transaction_submitted();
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

    fn validate_transaction_input(
        &self,
        input: &TransactionInput,
        drafts: &mut RtcPropertyDrafts,
    ) -> Result<(), String> {
        let graph = self
            .transaction_graph()
            .ok_or("No transaction graph configured")?
            .to_owned();
        let matches = self.matches();
        let controls = rtc_graph_controls(self.graph.snapshot(), &graph)
            .ok_or("Graph properties are unavailable.")?;
        let rtc = self.rtc.snapshot_ref();
        input.proposal.validate(&graph, controls, rtc)?;
        drafts.reconcile(&graph, controls, rtc, matches);
        drafts.stage_text(&input.proposal.key, &input.text, controls, rtc)
    }

    pub(super) fn transaction_input(&mut self, mut input: TransactionInput, key: KeyCode) {
        match key {
            KeyCode::Esc => return,
            KeyCode::Enter => match self.apply_transaction_input(input.clone()) {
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

    fn apply_transaction_input(&mut self, input: TransactionInput) -> Result<(), String> {
        if input.staged {
            let mut drafts = std::mem::take(&mut self.transaction.drafts);
            let result = self.validate_transaction_input(&input, &mut drafts);
            self.transaction.drafts = drafts;
            result
        } else {
            self.validate_transaction_input(&input, &mut RtcPropertyDrafts::default())?;
            self.transaction.proposal = Some(Proposal::Scalar(input));
            Ok(())
        }
    }

    pub(super) fn transaction_key(&mut self, key: KeyCode) -> bool {
        match key {
            KeyCode::Left | KeyCode::Right => self.switch_transaction_graph(key == KeyCode::Right),
            KeyCode::Up => self.transaction.row = self.transaction.row.saturating_sub(1),
            KeyCode::Down => {
                self.transaction.row =
                    (self.transaction.row + 1).min(self.transaction_rows().len());
            }
            KeyCode::Enter => self.begin_transaction_edit(),
            KeyCode::Char('t') => self.choose_transaction_target(),
            KeyCode::Char('a') => self.add_transaction_proposal(),
            KeyCode::Char('x') => self.remove_transaction_row(self.transaction.row),
            KeyCode::Char('k') => self.keep_transaction_proposals(),
            KeyCode::Char('s') => self.reload_transaction(),
            KeyCode::Char('u') => self.submit_transaction(),
            KeyCode::Delete => self.discard_transaction(),
            _ => return false,
        }
        true
    }
}

fn checkbox(value: bool) -> &'static str {
    if value { "[x]" } else { "[ ]" }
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
