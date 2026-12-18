//! Metadata widgets shared by immediate Settings edits and the RTC transaction builder.

use std::collections::BTreeSet;

use super::rtc::{RtcPropertyDrafts, RtcScalarProposal};
use super::{
    PropertyEditor, edit_value, property_display_name, property_scope_id, property_tooltip,
};
use crate::{
    artifact::{ArtifactPreview, CatalogSelection, ParameterBinding},
    client::{
        ClientIntent, ClientSnapshot, PropertyKey, PropertySnapshot, PropertyValue,
        SourceControlSnapshot,
    },
    configuration::{CatalogArtifact, ConfigurationSnapshot},
    rtc::{RtcCommand, RtcLastOutcome, RtcRequest, RtcScalar, RtcSnapshot},
    view_panel::RtcPanelAction,
};

pub(crate) struct RtcPropertySession<'a> {
    pub snapshot: &'a RtcSnapshot,
    pub matches: bool,
    pub actions: &'a mut Vec<RtcPanelAction>,
}

struct Target {
    graph: String,
    controls: SourceControlSnapshot,
    drafts: RtcPropertyDrafts,
    // At most one completed value per advertised property, still fenced by drafts.
    completed: BTreeSet<PropertyKey>,
    last_visible_frame: Option<u64>,
}

impl Target {
    fn new(graph: &str, controls: &SourceControlSnapshot) -> Self {
        Self {
            graph: graph.into(),
            controls: controls.clone(),
            drafts: RtcPropertyDrafts::default(),
            completed: BTreeSet::new(),
            last_visible_frame: None,
        }
    }

    fn update(&mut self, controls: &SourceControlSnapshot, rtc: &RtcSnapshot, matches: bool) {
        self.drafts.reconcile(&self.graph, controls, rtc, matches);
        if !self.drafts.has_drafts() || self.drafts.has_conflict(rtc) {
            self.completed.clear();
        }
        self.controls = controls.clone();
    }
}

#[derive(Default)]
pub(crate) struct RtcPropertyEditor {
    single: Option<Target>,
    transaction: Option<Target>,
    candidates: Vec<(String, SourceControlSnapshot)>,
    composer: Option<Proposal>,
    session_matches: bool,
    error: Option<String>,
    last_issued: Option<(String, String)>,
    pending_reload: Option<(u64, Option<String>, String)>,
    pending_submit: Option<SubmitIntent>,
    bindings: Vec<ParameterBinding>,
    artifacts: Vec<ArtifactDraft>,
    configuration: ConfigurationSnapshot,
    artifact_session: Option<(u64, String)>,
    batch_busy: bool,
    submission_busy: bool,
    preparation_busy: bool,
    batch_status: Option<String>,
}

enum Proposal {
    Scalar {
        proposal: RtcScalarProposal,
        value: PropertyValue,
    },
    Artifact(Box<ArtifactDraft>),
}

struct ArtifactDraft {
    binding: ParameterBinding,
    selection: Option<CatalogSelection>,
    label: String,
    preview: Option<ArtifactPreview>,
}

/// One explicit gesture may wait only for the read already in flight. Draft
/// bases, values and declarations remain local and are rechecked before dispatch.
struct SubmitIntent {
    observation: RtcRequest,
    graph: String,
    source: crate::client::NodeIdentity,
    info_revision: u64,
    changes: Vec<(PropertyKey, RtcScalar, PropertyValue)>,
    properties: Option<RtcCommand>,
    bindings: Vec<ParameterBinding>,
    artifacts: Vec<CatalogSelection>,
}

impl SubmitIntent {
    fn matches(&self, editor: &RtcPropertyEditor, rtc: &RtcSnapshot) -> bool {
        rtc.generation == self.observation.generation
            && rtc.session_id == self.observation.session_id
            && editor.bindings == self.bindings
            && editor.transaction.as_ref().is_some_and(|target| {
                target.graph == self.graph
                    && target.controls.source == self.source
                    && target.controls.prop_info_revision == self.info_revision
                    && target.drafts.changes().eq(self
                        .changes
                        .iter()
                        .map(|(key, base, value)| (key, base, value)))
            })
            && editor
                .artifacts
                .iter()
                .filter_map(|row| row.selection.as_ref())
                .eq(&self.artifacts)
            && editor
                .transaction_command(rtc)
                .is_ok_and(|command| command == self.properties)
    }
}

impl RtcPropertyEditor {
    /// Take a deliberate read before automatic observations resume.
    pub(crate) fn take_reload_values(&mut self, rtc: &RtcSnapshot) -> Option<RtcCommand> {
        let (generation, session, graph) = self.pending_reload.as_ref()?;
        if !rtc.connected
            || *generation != rtc.generation
            || session != &rtc.session_id
            || self
                .transaction
                .as_ref()
                .is_none_or(|target| &target.graph != graph)
        {
            self.pending_reload = None;
            return None;
        }
        if rtc.pending.is_some() {
            return None;
        }
        let (_, _, graph) = self.pending_reload.take()?;
        Some(if rtc.fresh_status {
            RtcCommand::Properties { graph }
        } else {
            RtcCommand::Status
        })
    }

    pub(crate) fn set_configuration(&mut self, configuration: ConfigurationSnapshot) {
        self.configuration = configuration;
    }

    pub(crate) fn set_parameter_bindings(&mut self, bindings: &[ParameterBinding]) {
        if self.bindings != bindings {
            self.pending_submit = None;
            self.artifacts.clear();
            self.composer = None;
            self.bindings = bindings.to_vec();
        }
    }

    pub(crate) fn artifact_prepared(
        &mut self,
        selection: &CatalogSelection,
        preview: ArtifactPreview,
    ) -> bool {
        let Some(row) = self
            .artifacts
            .iter_mut()
            .chain(
                self.composer
                    .iter_mut()
                    .filter_map(|proposal| match proposal {
                        Proposal::Artifact(row) => Some(row.as_mut()),
                        Proposal::Scalar { .. } => None,
                    }),
            )
            .find(|row| row.selection.as_ref() == Some(selection))
        else {
            return false;
        };
        row.preview = Some(preview);
        true
    }

    pub(crate) fn registered_artifact(
        &mut self,
        artifact: &CatalogArtifact,
        binding: &ParameterBinding,
    ) -> Option<CatalogSelection> {
        if !crate::artifact::catalog_matches_parameter(artifact, binding) {
            return None;
        }
        let row = self
            .artifacts
            .iter_mut()
            .chain(
                self.composer
                    .iter_mut()
                    .filter_map(|proposal| match proposal {
                        Proposal::Artifact(row) => Some(row.as_mut()),
                        Proposal::Scalar { .. } => None,
                    }),
            )
            .find(|row| &row.binding == binding)?;
        let selection = CatalogSelection {
            id: artifact.id.clone(),
            binding: binding.clone(),
        };
        row.selection = Some(selection.clone());
        row.label = artifact.label().to_owned();
        row.preview = None;
        Some(selection)
    }

    pub(crate) fn transaction_submitted(&mut self) {
        self.pending_submit = None;
        if let Some(target) = &mut self.transaction {
            target.drafts.clear_drafts();
        }
        self.artifacts.clear();
        self.composer = None;
        self.error = None;
    }

    pub(crate) fn set_submission_busy(&mut self, busy: bool) {
        self.submission_busy = busy;
        if busy {
            self.pending_submit = None;
        }
        if busy && let Some(target) = &mut self.single {
            target.completed.clear();
        }
    }

    /// Leaving a scalar surface cancels local edits, including completion waiting on a read.
    pub(crate) fn cancel_single_edits(&mut self) {
        self.single = None;
    }

    pub(crate) fn finish_frame(&mut self, frame: u64) {
        if self
            .transaction
            .as_ref()
            .is_none_or(|target| target.last_visible_frame != Some(frame))
        {
            self.pending_submit = None;
        }
        if self
            .single
            .as_ref()
            .is_some_and(|target| target.last_visible_frame != Some(frame))
        {
            self.cancel_single_edits();
        }
    }

    pub(crate) fn has_completed_scalar_edit(&self) -> bool {
        self.pending_submit.is_some()
            || self
                .single
                .as_ref()
                .is_some_and(|target| !target.completed.is_empty())
    }

    pub(crate) fn set_preparation_busy(&mut self, busy: bool) {
        self.preparation_busy = busy;
        if busy && !self.artifacts.is_empty() {
            self.pending_submit = None;
        }
    }

    pub(crate) fn set_batch_state(&mut self, busy: bool, status: Option<String>) {
        self.batch_busy = busy;
        if busy {
            self.pending_submit = None;
        }
        self.batch_status = status;
    }

    pub(crate) fn update(
        &mut self,
        client: &ClientSnapshot,
        rtc: &RtcSnapshot,
        graphs: &[String],
        matches: bool,
    ) {
        let session = rtc
            .session_id
            .as_ref()
            .map(|id| (rtc.generation, id.clone()));
        let transient_query = rtc.pending.is_some() && self.artifact_session == session;
        if self.artifact_session != session
            || !rtc.connected
            || ((!rtc.fresh_status || !matches) && !transient_query)
        {
            self.artifacts.clear();
            self.composer = None;
        }
        self.artifact_session = session;
        if (!matches || !rtc.connected || !rtc.fresh_status)
            && matches!(self.composer, Some(Proposal::Scalar { .. }))
        {
            self.composer = None;
        }
        self.session_matches = matches;
        self.candidates = graphs
            .iter()
            .filter_map(|graph| {
                super::rtc::rtc_graph_controls(client, graph)
                    .map(|controls| (graph.clone(), controls.clone()))
            })
            .collect();
        if matches!(self.composer, Some(Proposal::Scalar { .. }))
            && self.transaction.as_ref().is_some_and(|target| {
                self.candidates
                    .iter()
                    .find(|(graph, _)| graph == &target.graph)
                    .is_none_or(|(_, controls)| {
                        controls.source != target.controls.source
                            || controls.prop_info_revision != target.controls.prop_info_revision
                    })
            })
        {
            self.composer = None;
        }
        for slot in [&mut self.single, &mut self.transaction] {
            let Some(target) = slot.as_mut() else {
                continue;
            };
            let had_drafts = target.drafts.has_drafts();
            if let Some((_, controls)) = self.candidates.iter().find(|(graph, controls)| {
                graph == &target.graph && controls.source == target.controls.source
            }) {
                target.update(controls, rtc, matches);
                if had_drafts && !target.drafts.has_drafts() {
                    self.error = Some("Pending edits were discarded because the graph metadata or RTC session changed.".into());
                }
            } else {
                *slot = None;
                if had_drafts {
                    self.error = Some("Pending edits were discarded because the graph node changed or disappeared.".into());
                }
            }
        }
        if self.transaction.is_none() {
            self.artifacts.clear();
            self.composer = None;
        }
        self.reconcile_submit(rtc);
    }

    fn transaction_command(&self, rtc: &RtcSnapshot) -> Result<Option<RtcCommand>, String> {
        if self.batch_busy
            || self.submission_busy
            || !self.session_matches
            || !rtc.connected
            || !rtc.fresh_status
            || rtc.session_id.is_none()
            || rtc
                .pending
                .as_ref()
                .is_some_and(|request| !rtc.pending_observation || request.command.is_mutation())
        {
            return Err("A fresh matching RTC session is required to submit.".into());
        }
        let target = self
            .transaction
            .as_ref()
            .ok_or("Select a transaction graph.")?;
        if !target.drafts.has_drafts() && self.artifacts.is_empty() {
            return Err("No pending changes.".into());
        }
        if !self.artifacts.is_empty() && self.preparation_busy
            || !self.artifacts.iter().all(|row| {
                self.bindings.contains(&row.binding)
                    && row.binding.graph == target.graph
                    && row.binding.validate().is_ok()
                    && row.preview.is_some()
                    && row
                        .selection
                        .as_ref()
                        .is_some_and(|selection| selection.binding == row.binding)
            })
        {
            return Err("Prepare every artifact for its declared target before submitting.".into());
        }
        target
            .drafts
            .has_drafts()
            .then(|| {
                if rtc.pending.is_some() {
                    target.drafts.command_during_observation(
                        &target.controls,
                        rtc,
                        self.session_matches,
                    )
                } else {
                    target
                        .drafts
                        .command(&target.controls, rtc, self.session_matches)
                }
            })
            .transpose()
    }

    fn reconcile_submit(&mut self, rtc: &RtcSnapshot) {
        if self.pending_submit.as_ref().is_some_and(|intent| {
            !intent.matches(self, rtc) || match &rtc.pending {
                Some(request) => request != &intent.observation,
                None => !matches!(&rtc.last, Some(RtcLastOutcome::Accepted { request, .. }) if request == &intent.observation),
            }
        }) {
            self.pending_submit = None;
            self.error = Some("Submit cancelled because the observation or transaction changed. Review and submit again.".into());
        }
    }

    fn submit_transaction(
        &mut self,
        properties: Option<RtcCommand>,
        actions: &mut Vec<RtcPanelAction>,
    ) {
        let target = self
            .transaction
            .as_mut()
            .expect("validated transaction target");
        self.last_issued = target
            .drafts
            .changes()
            .next()
            .and_then(|(key, _, _)| match key {
                PropertyKey::Name(name) => Some((target.graph.clone(), name.clone())),
                _ => None,
            });
        if self.artifacts.is_empty() {
            if let Some(command) = properties {
                actions.push(RtcPanelAction::Command(command));
            }
            target.drafts.clear_drafts();
        } else {
            actions.push(RtcPanelAction::SubmitUpdates {
                properties,
                artifacts: self
                    .artifacts
                    .iter()
                    .filter_map(|row| row.selection.clone())
                    .collect(),
            });
        }
        self.error = None;
    }

    pub(crate) fn selected_settings_controls(&self) -> Option<&SourceControlSnapshot> {
        let selected = self.single.as_ref().map(|target| target.graph.as_str());
        self.candidates
            .iter()
            .find(|(graph, _)| selected.is_none_or(|selected| graph == selected))
            .map(|(_, controls)| controls)
    }

    /// Reuse the metadata editor without requiring selection in the graph inspector.
    pub(crate) fn show_settings(
        &mut self,
        ui: &mut egui::Ui,
        editor: &mut PropertyEditor,
        session: RtcPropertySession<'_>,
    ) {
        let mut selected = self
            .single
            .as_ref()
            .map(|target| target.graph.clone())
            .or_else(|| self.candidates.first().map(|(graph, _)| graph.clone()))
            .unwrap_or_default();
        let dirty = self
            .single
            .as_ref()
            .is_some_and(|target| target.drafts.has_drafts());
        ui.horizontal(|ui| {
            ui.label("Graph");
            ui.add_enabled_ui(!dirty, |ui| {
                egui::ComboBox::from_id_salt("scalar-settings-graph")
                    .selected_text(&selected)
                    .show_ui(ui, |ui| {
                        for (graph, _) in &self.candidates {
                            ui.selectable_value(&mut selected, graph.clone(), graph);
                        }
                    });
            });
        });
        let Some((graph, controls)) = self
            .candidates
            .iter()
            .find(|(graph, _)| *graph == selected)
            .cloned()
        else {
            self.cancel_single_edits();
            ui.weak("Connect to a session with declared graph controls.");
            return;
        };
        self.show_single(ui, editor, Some(&controls), true, &graph, session);
    }

    pub(crate) fn show_single(
        &mut self,
        ui: &mut egui::Ui,
        editor: &mut PropertyEditor,
        controls: Option<&SourceControlSnapshot>,
        show_tooltips: bool,
        graph: &str,
        session: RtcPropertySession<'_>,
    ) {
        let Some(controls) = controls else {
            self.cancel_single_edits();
            ui.weak("Loading property metadata…");
            return;
        };
        let target = self
            .single
            .get_or_insert_with(|| Target::new(graph, controls));
        // A filter stage can change without changing its parent node or revision.
        // Never carry a hidden edit into the newly selected stage.
        if target.graph != graph
            || target.controls.source != controls.source
            || target
                .drafts
                .changes()
                .any(|(key, _, _)| !controls.properties.iter().any(|p| &p.info.key == key))
        {
            *target = Target::new(graph, controls);
        }
        target.update(controls, session.snapshot, session.matches);
        let frame = ui.ctx().cumulative_frame_nr();
        if target
            .last_visible_frame
            .is_some_and(|last| frame > last.saturating_add(1))
        {
            target.drafts.clear_drafts();
            target.completed.clear();
        }
        target.last_visible_frame = Some(frame);
        let projection =
            target
                .drafts
                .projected_controls(controls, session.snapshot, session.matches);
        if !session.matches {
            ui.weak("A fresh status from the matching RTC session is required to edit.");
        }
        let mut edits = Vec::new();
        // Routine observation does not change local widget availability. A finished
        // edit waits for that read, then uses the same fenced draft validation.
        let observing = session.snapshot.pending_observation
            && session
                .snapshot
                .pending
                .as_ref()
                .is_some_and(|request| !request.command.is_mutation());
        let editable = !self.submission_busy && (session.snapshot.pending.is_none() || observing);
        let changes = ui
            .add_enabled_ui(editable, |ui| {
                ui.push_id(
                    (
                        graph,
                        session.snapshot.generation,
                        &session.snapshot.session_id,
                    ),
                    |ui| {
                        editor.show_with_commits(
                            ui,
                            "rtc-properties",
                            Some(&projection),
                            super::PropertyTreeOptions {
                                searching: false,
                                flatten_controls: true,
                                show_tooltips,
                                direct_engineering_access: true,
                            },
                            &mut edits,
                        )
                    },
                )
                .inner
            })
            .inner;
        for edit in edits {
            if let ClientIntent::UpdatePropertyDraft { key, value, .. } = edit {
                target.completed.remove(&key);
                if let Err(error) = target.drafts.stage(&key, value, controls, session.snapshot) {
                    self.error = Some(error);
                }
            }
        }
        if ui.input(|input| !input.focused || input.key_pressed(egui::Key::Escape)) {
            target.drafts.clear_drafts();
            target.completed.clear();
        }
        target
            .completed
            .retain(|key| changes.shown.contains(key) && !changes.started.contains(key));
        if editable {
            target
                .completed
                .extend(changes.completed.into_iter().filter(|key| {
                    target
                        .drafts
                        .changes()
                        .any(|(pending, _, _)| pending == key)
                }));
        } else {
            target.completed.clear();
        }
        let completed: Vec<_> = target.completed.iter().cloned().collect();
        if !completed.is_empty() && session.snapshot.pending.is_none() {
            // Taking completion before construction prevents automatic retry after
            // a conflict or failed admission. Only a new completion can submit again.
            target.completed.clear();
            match target
                .drafts
                .command_for(&completed, controls, session.snapshot, session.matches)
            {
                Ok(command) => {
                    self.last_issued = completed.first().and_then(|key| match key {
                        PropertyKey::Name(name) => Some((graph.into(), name.clone())),
                        _ => None,
                    });
                    session.actions.push(RtcPanelAction::Command(command));
                    for key in &completed {
                        target.drafts.remove(key);
                    }
                    self.error = None;
                }
                Err(error) => self.error = Some(error),
            }
        }
        if target.drafts.has_conflict(session.snapshot) {
            ui.label("The observed value changed. Review the edit before sending it.");
            if ui.button("Discard edit").clicked() {
                target.drafts.clear_drafts();
                target.completed.clear();
            }
            if ui.button("Keep edit").clicked()
                && let Err(error) =
                    target
                        .drafts
                        .rebase(controls, session.snapshot, session.matches)
            {
                self.error = Some(error);
            }
        }
        self.show_error(ui);
        if let Some((graph, key)) = &self.last_issued {
            crate::view_panel::rtc_graph_controls::observations::show_target_request(
                ui,
                session.snapshot,
                graph,
                key,
                false,
            );
        }
    }

    pub(crate) fn show_transaction(
        &mut self,
        ui: &mut egui::Ui,
        rtc: &RtcSnapshot,
        actions: &mut Vec<RtcPanelAction>,
    ) {
        let frame = ui.ctx().cumulative_frame_nr();
        if self.transaction.as_ref().is_some_and(|target| {
            target
                .last_visible_frame
                .is_some_and(|last| frame > last.saturating_add(1))
        }) {
            self.pending_submit = None;
        }
        if let Some(status) = &self.batch_status {
            ui.label(status);
        }
        ui.add_enabled_ui(!self.batch_busy && !self.submission_busy, |ui| {
            self.show_transaction_editor(ui, rtc, actions)
        });
        if let Some(target) = &mut self.transaction {
            target.last_visible_frame = Some(frame);
        }
        if !self.batch_busy
            && !self.submission_busy
            && let Some(command) = self.take_reload_values(rtc)
        {
            actions.push(RtcPanelAction::Command(command));
        }
    }

    fn show_transaction_editor(
        &mut self,
        ui: &mut egui::Ui,
        rtc: &RtcSnapshot,
        actions: &mut Vec<RtcPanelAction>,
    ) {
        let has_drafts = self
            .transaction
            .as_ref()
            .is_some_and(|target| target.drafts.has_drafts())
            || !self.artifacts.is_empty();
        let mut selected = self
            .transaction
            .as_ref()
            .map(|target| target.graph.clone())
            .unwrap_or_default();
        crate::view_panel::layout::show_settings_grid(ui, "rtc-transaction-target", |ui| {
            ui.label("Graph");
            ui.add_enabled_ui(!has_drafts, |ui| {
                egui::ComboBox::from_id_salt("transaction-graph")
                    .truncate()
                    .selected_text(if selected.is_empty() {
                        "Select graph"
                    } else {
                        &selected
                    })
                    .show_ui(ui, |ui| {
                        for (graph, _) in &self.candidates {
                            ui.selectable_value(&mut selected, graph.clone(), graph);
                        }
                    });
            });
            ui.end_row();
        });
        if selected.is_empty()
            && let Some((graph, _)) = self.candidates.first()
        {
            selected = graph.clone();
        }
        if self
            .transaction
            .as_ref()
            .is_none_or(|target| target.graph != selected)
            && let Some((graph, controls)) =
                self.candidates.iter().find(|(graph, _)| graph == &selected)
        {
            self.transaction = Some(Target::new(graph, controls));
            self.composer = None;
            self.artifacts.clear();
        }
        let Some(target) = self.transaction.as_mut() else {
            ui.weak("Connect to a session with declared graph controls.");
            return;
        };
        target
            .drafts
            .reconcile(&target.graph, &target.controls, rtc, self.session_matches);
        let projected =
            target
                .drafts
                .projected_controls(&target.controls, rtc, self.session_matches);
        let eligible: Vec<_> = projected
            .properties
            .iter()
            .filter(|property| property.info.writable && property.draft.is_none())
            .collect();
        let artifact_eligible: Vec<_> = self
            .bindings
            .iter()
            .filter(|binding| {
                binding.graph == target.graph
                    && binding.validate().is_ok()
                    && !self.artifacts.iter().any(|row| {
                        row.binding.graph == binding.graph
                            && row.binding.parameter == binding.parameter
                    })
            })
            .collect();
        let mut edits = Vec::new();
        let mut removed = Vec::new();
        let mut artifact_removed = Vec::new();
        let mut table = TransactionTable {
            properties: projected
                .properties
                .iter()
                .filter(|property| property.draft.is_some())
                .collect(),
            eligible: &eligible,
            composer: &mut self.composer,
            controls: &target.controls,
            rtc,
            graph: &target.graph,
            session_matches: self.session_matches,
            artifact_eligible: &artifact_eligible,
            artifacts: &mut self.artifacts,
            artifact_removed: &mut artifact_removed,
            configuration: &self.configuration,
            preparation_busy: self.preparation_busy,
            actions,
            add_requested: false,
            observed: rtc.properties.get(&target.graph),
            edits: &mut edits,
            removed: &mut removed,
        };
        let rows = table.properties.len() + table.artifacts.len() + 1;
        if ui.available_width() < 600.0 {
            table.show_stacked(ui, rows);
        } else {
            let artifact_rows = table.artifacts.len()
                + usize::from(matches!(table.composer, Some(Proposal::Artifact(_))));
            let height = (28.0 + 44.0 * rows as f32 + 32.0 * artifact_rows as f32).min(360.0);
            ui.allocate_ui(egui::vec2(ui.available_width(), height), |ui| {
                egui_table::Table::new()
                    .id_salt("rtc-transaction-properties")
                    .num_rows(rows as u64)
                    .columns([
                        egui_table::Column::new(280.0).range(160.0..=f32::INFINITY),
                        egui_table::Column::new(110.0).range(80.0..=180.0),
                        egui_table::Column::new(130.0).range(90.0..=220.0),
                        egui_table::Column::new(112.0).range(100.0..=160.0),
                    ])
                    .num_sticky_cols(1)
                    .headers([egui_table::HeaderRow::new(28.0)])
                    .auto_size_mode(egui_table::AutoSizeMode::Always)
                    .show(ui, &mut table);
            });
        }
        if let Some(Proposal::Scalar { proposal, .. }) = table.composer.as_ref()
            && let Err(error) = proposal.validate(table.graph, table.controls, table.rtc)
        {
            ui.colored_label(ui.visuals().warn_fg_color, error);
        }
        let add_requested = table.add_requested;
        if add_requested && let Some(proposal) = self.composer.take() {
            match proposal {
                Proposal::Artifact(row)
                    if self.artifacts.len() < 64
                        && artifact_eligible.contains(&&row.binding)
                        && row.selection.is_some()
                        && row.preview.is_some() =>
                {
                    self.artifacts.push(*row);
                    self.error = None;
                }
                Proposal::Scalar { proposal, value } => {
                    match proposal
                        .validate(&target.graph, &target.controls, rtc)
                        .and_then(|()| {
                            target
                                .drafts
                                .stage(&proposal.key, value.clone(), &target.controls, rtc)
                        }) {
                        Ok(()) => self.error = None,
                        Err(error) => {
                            self.error = Some(error);
                            self.composer = Some(Proposal::Scalar { proposal, value });
                        }
                    }
                }
                proposal => self.composer = Some(proposal),
            }
        }
        if !target.drafts.has_drafts() && self.artifacts.is_empty() {
            ui.weak("No pending changes.");
        }
        for index in artifact_removed.into_iter().rev() {
            self.artifacts.remove(index);
        }
        for (key, value) in edits {
            if let Err(error) = target.drafts.stage(&key, value, &target.controls, rtc) {
                self.error = Some(error);
            }
        }
        for key in removed {
            target.drafts.remove(&key);
        }
        if target.drafts.has_conflict(rtc) {
            ui.colored_label(
                ui.visuals().warn_fg_color,
                "Observed values changed. Review the transaction.",
            );
            if ui.button("Keep proposed values").clicked()
                && let Err(error) =
                    target
                        .drafts
                        .rebase(&target.controls, rtc, self.session_matches)
            {
                self.error = Some(error);
            }
        }
        if self.artifacts.len() + usize::from(target.drafts.has_drafts()) > 1 {
            ui.colored_label(
                ui.visuals().warn_fg_color,
                "Updates run in sequence and stop on a failed or unknown result.",
            );
        }
        let command = self.transaction_command(rtc);
        let ready = command.is_ok() && self.pending_submit.is_none();
        let mut submit = false;
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(ready, egui::Button::new("Submit transaction"))
                .clicked()
            {
                submit = true;
            }
            if ui
                .add_enabled(
                    self.transaction.as_ref().is_some_and(|target| target.drafts.has_drafts())
                        || !self.artifacts.is_empty() || self.composer.is_some(),
                    egui::Button::new("Discard transaction"),
                )
                .clicked()
            {
                submit = false;
                self.pending_submit = None;
                self.transaction.as_mut().unwrap().drafts.clear_drafts();
                self.artifacts.clear();
                self.composer = None;
                self.error = None;
            }
            if ui
                .add_enabled(
                    rtc.connected && (rtc.pending.is_none()
                        || (rtc.pending_observation && rtc.pending.as_ref().is_some_and(|request| !request.command.is_mutation()))),
                    egui::Button::new("Reload values"),
                )
                .on_hover_text("Re-query the RTC's reported values. Refreshes session status first when needed; staged changes are not submitted.")
                .clicked()
            {
                submit = false;
                self.pending_submit = None;
                self.pending_reload = Some((rtc.generation, rtc.session_id.clone(), self.transaction.as_ref().unwrap().graph.clone()));
            }
        });
        if submit && let Ok(properties) = command {
            self.pending_reload = None;
            if let Some(observation) = &rtc.pending {
                let target = self.transaction.as_ref().unwrap();
                self.pending_submit = Some(SubmitIntent {
                    observation: observation.clone(),
                    graph: target.graph.clone(),
                    source: target.controls.source,
                    info_revision: target.controls.prop_info_revision,
                    changes: target
                        .drafts
                        .changes()
                        .map(|(key, base, value)| (key.clone(), base.clone(), value.clone()))
                        .collect(),
                    properties,
                    bindings: self.bindings.clone(),
                    artifacts: self
                        .artifacts
                        .iter()
                        .filter_map(|row| row.selection.clone())
                        .collect(),
                });
                self.error = None;
            } else {
                self.submit_transaction(properties, actions);
            }
        }
        self.reconcile_submit(rtc);
        if rtc.pending.is_none()
            && let Some(intent) = self.pending_submit.take()
        {
            // Taking the intent before dispatch prevents automatic retry. Its
            // exact read was accepted, and the complete current draft was checked.
            self.submit_transaction(intent.properties, actions);
        }
        if self.pending_submit.is_some() {
            ui.weak("Waiting for the current RTC observation before submitting.");
        }
        self.show_error(ui);
    }

    fn show_error(&self, ui: &mut egui::Ui) {
        if let Some(error) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
    }
}

struct TransactionTable<'a> {
    properties: Vec<&'a PropertySnapshot>,
    eligible: &'a [&'a PropertySnapshot],
    composer: &'a mut Option<Proposal>,
    controls: &'a SourceControlSnapshot,
    rtc: &'a RtcSnapshot,
    graph: &'a str,
    session_matches: bool,
    artifact_eligible: &'a [&'a ParameterBinding],
    artifacts: &'a mut Vec<ArtifactDraft>,
    artifact_removed: &'a mut Vec<usize>,
    configuration: &'a ConfigurationSnapshot,
    preparation_busy: bool,
    actions: &'a mut Vec<RtcPanelAction>,
    add_requested: bool,
    observed: Option<&'a std::collections::BTreeMap<String, RtcScalar>>,
    edits: &'a mut Vec<(PropertyKey, PropertyValue)>,
    removed: &'a mut Vec<PropertyKey>,
}

fn show_observed_scalar(ui: &mut egui::Ui, value: Option<&RtcScalar>) {
    match value {
        Some(RtcScalar::Bool(value)) => {
            let mut checked = *value;
            ui.add_enabled(false, egui::Checkbox::without_text(&mut checked))
                .on_disabled_hover_text(if *value {
                    "Observed: true"
                } else {
                    "Observed: false"
                });
        }
        Some(value) => {
            ui.label(value.value_text());
        }
        None => {
            ui.weak("Unobserved");
        }
    }
}

/// Shared artifact proposal control for both the composer and staged rows.
fn show_artifact_proposal(
    ui: &mut egui::Ui,
    row: &mut ArtifactDraft,
    configuration: &ConfigurationSnapshot,
    preparation_busy: bool,
    actions: &mut Vec<RtcPanelAction>,
) {
    ui.vertical(|ui| {
        ui.add_enabled_ui(!preparation_busy && !configuration.busy && configuration.available, |ui| {
            let previous = row.selection.clone();
            let mut selected = row.selection.as_ref().map(|selection| selection.id.clone());
            egui::ComboBox::from_id_salt("catalog-artifact")
                .width(ui.available_width())
                .selected_text(if row.selection.is_some() { row.label.as_str() } else { "Select artifact" })
                .show_ui(ui, |ui| {
                    if configuration.available && !configuration.busy && !configuration.catalog_requested {
                        actions.push(RtcPanelAction::RefreshCatalog(None));
                    }
                    for artifact in configuration.catalog.items.iter().filter(|artifact| crate::artifact::catalog_matches_parameter(artifact, &row.binding)) {
                        ui.selectable_value(&mut selected, Some(artifact.id.clone()), artifact.label()).on_hover_text(format!("{}\n{}", artifact.id, artifact.manifest));
                    }
                    if !configuration.catalog.items.iter().any(|artifact| crate::artifact::catalog_matches_parameter(artifact, &row.binding)) {
                        ui.weak(if !configuration.catalog_requested || configuration.busy {
                            "Loading artifacts…"
                        } else {
                            "No compatible artifacts on this catalog page"
                        });
                    }
                }).response.on_hover_text(row.selection.as_ref().map_or_else(|| "Choose a registered compatible artifact to prepare it.".into(), |selection| {
                    let mut detail = format!("{}\n{}", row.label, selection.id);
                    if let Some(preview) = &row.preview {
                        detail.push_str(&format!("\n{} · {} · {}\nShape: {:?}\nUnits: {}", preview.file, preview.dataset, preview.source_type, preview.shape, preview.units.as_deref().map(crate::units::compact_units).unwrap_or("—")));
                        for (key, value) in &preview.attributes { detail.push_str(&format!("\n{key}: {value}")); }
                    }
                    detail
                }));
            row.selection = selected.map(|id| CatalogSelection { id, binding: row.binding.clone() });
            if row.selection != previous {
                row.preview = None;
                if let Some(selection) = &row.selection {
                    row.label = configuration.catalog.items.iter().find(|artifact| artifact.id == selection.id).map(|artifact| artifact.label().to_owned()).unwrap_or_else(|| selection.id.clone());
                    actions.push(RtcPanelAction::LoadCatalogArtifact(selection.id.clone(), selection.binding.clone()));
                }
            }
            if let Some(selection) = &row.selection {
                if row.preview.is_some() { ui.weak("Prepared"); }
                else { ui.horizontal(|ui| {
                    ui.weak("Not prepared");
                    if ui.small_button("Prepare").on_hover_text("Prepare the selected catalog artifact; this does not update the RTC").clicked() {
                        actions.push(RtcPanelAction::LoadCatalogArtifact(selection.id.clone(), selection.binding.clone()));
                    }
                }); }
            }
            if ui.small_button("Import file…").on_hover_text("Register a file for this target in the catalog; registration does not update the RTC").clicked() {
                actions.push(RtcPanelAction::ChooseArtifact(row.binding.clone()));
            }
        });
    });
}

impl TransactionTable<'_> {
    fn scalar_scope_id(&self, parent: egui::Id, key: &PropertyKey) -> egui::Id {
        let parent = parent.with((self.graph, self.rtc.generation, &self.rtc.session_id));
        property_scope_id(parent, self.controls, key)
    }

    fn show_stacked(&mut self, ui: &mut egui::Ui, rows: usize) {
        egui::ScrollArea::vertical()
            .id_salt("rtc-transaction-properties")
            .max_height(360.0)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for row in 0..rows {
                    ui.push_id(row, |ui| {
                        egui::Frame::group(ui.style()).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            self.cell(ui, row, 0);
                            ui.weak("Observed");
                            self.cell(ui, row, 1);
                            ui.weak("Proposed");
                            self.cell(ui, row, 2);
                            self.cell(ui, row, 3);
                        });
                    });
                    ui.add_space(ui.spacing().item_spacing.y);
                }
            });
    }

    fn cell(&mut self, ui: &mut egui::Ui, row: usize, column: usize) {
        if row == self.properties.len() + self.artifacts.len() {
            self.add_row(ui, column);
            return;
        }
        if row >= self.properties.len() {
            self.artifact_cell(ui, row - self.properties.len(), column);
            return;
        }
        let property = self.properties[row];
        egui::Frame::new()
            .inner_margin(egui::Margin::symmetric(6, 3))
            .show(ui, |ui| {
                let scope = self.scalar_scope_id(ui.scope_id(), &property.info.key);
                ui.scope_builder(egui::UiBuilder::new().scope_id(scope), |ui| match column {
                    0 => {
                        ui.vertical(|ui| {
                            ui.add(
                                egui::Label::new(property_display_name(&property.info)).truncate(),
                            )
                            .on_hover_text(property_tooltip(&property.info));
                            if let Some(group) = &property.info.group {
                                let group = group.join(" / ");
                                ui.add(
                                    egui::Label::new(egui::RichText::new(&group).weak()).truncate(),
                                )
                                .on_hover_text(group);
                            }
                        });
                    }
                    1 => {
                        show_observed_scalar(
                            ui,
                            self.observed
                                .and_then(|values| values.get(&property.info.name)),
                        );
                    }
                    2 => {
                        let mut value = property.draft.as_ref().unwrap().value.clone();
                        let response = ui
                            .add_enabled_ui(property.info.writable, |ui| {
                                edit_value(ui, &property.info, &mut value)
                            })
                            .inner;
                        if response.enabled() && response.changed() {
                            self.edits.push((property.info.key.clone(), value));
                        }
                    }
                    3 => {
                        if ui
                            .add(
                                egui::Button::new("- Remove")
                                    .min_size(egui::vec2(88.0, ui.spacing().interact_size.y)),
                            )
                            .on_hover_text("Remove this staged property without changing the RTC")
                            .clicked()
                        {
                            self.removed.push(property.info.key.clone());
                        }
                    }
                    _ => unreachable!(),
                });
            });
    }

    fn artifact_cell(&mut self, ui: &mut egui::Ui, index: usize, column: usize) {
        let row = &mut self.artifacts[index];
        egui::Frame::new().inner_margin(egui::Margin::symmetric(6, 3)).show(ui, |ui| {
            ui.push_id(("artifact", row.binding.graph.clone(), row.binding.parameter.clone()), |ui| match column {
                0 => { ui.add(egui::Label::new(&row.binding.title).truncate()).on_hover_text(format!("Artifact target: {} / {}\nShape: {:?}\nSchema: {}\nLayout: {:?}\nUnits: {}", row.binding.graph, row.binding.parameter, row.binding.shape, row.binding.schema, row.binding.layout, row.binding.units.as_deref().map(crate::units::compact_units).unwrap_or("—"))); }
                1 => { ui.weak("Unobserved"); }
                2 => show_artifact_proposal(ui, row, self.configuration, self.preparation_busy, self.actions),
                3 => {
                    if ui.add(egui::Button::new("- Remove").min_size(egui::vec2(88.0, ui.spacing().interact_size.y))).on_hover_text("Remove this staged artifact without changing the RTC").clicked() { self.artifact_removed.push(index); }
                }
                _ => unreachable!(),
            });
        });
    }

    fn scalar_ready(&self, proposal: &RtcScalarProposal, value: &PropertyValue) -> bool {
        if proposal
            .validate(self.graph, self.controls, self.rtc)
            .is_err()
            || !self
                .eligible
                .iter()
                .any(|property| property.info.key == proposal.key)
        {
            return false;
        }
        let mut drafts = RtcPropertyDrafts::default();
        drafts.reconcile(self.graph, self.controls, self.rtc, self.session_matches);
        drafts
            .stage(&proposal.key, value.clone(), self.controls, self.rtc)
            .is_ok()
    }

    fn add_row(&mut self, ui: &mut egui::Ui, column: usize) {
        egui::Frame::new().inner_margin(egui::Margin::symmetric(6, 3)).show(ui, |ui| match column {
            0 => {
                let label = match self.composer.as_ref() {
                    Some(Proposal::Scalar { proposal, .. }) => self.eligible.iter().find(|property| property.info.key == proposal.key).map_or("Select target", |property| property_display_name(&property.info)),
                    Some(Proposal::Artifact(row)) => row.binding.title.as_str(),
                    None => "Select target",
                }.to_owned();
                ui.add_enabled_ui(!self.eligible.is_empty() || !self.artifact_eligible.is_empty(), |ui| {
                    egui::ComboBox::from_id_salt("transaction-property").width(ui.available_width().min(480.0)).selected_text(label).show_ui(ui, |ui| {
                        ui.strong("Scalars");
                        for property in self.eligible {
                            let selected = self.composer.as_ref().and_then(|value| match value {
                                Proposal::Scalar { proposal, .. } if proposal.key == property.info.key => Some(proposal),
                                _ => None,
                            });
                            let label = property.info.group.as_ref().map_or_else(|| property_display_name(&property.info).to_owned(), |group| format!("{} / {}", group.join(" / "), property_display_name(&property.info)));
                            let scope = self.scalar_scope_id(ui.scope_id(), &property.info.key);
                            if ui.scope_builder(egui::UiBuilder::new().scope_id(scope), |ui| {
                                ui.selectable_label(selected.is_some(), label).on_hover_text(property_tooltip(&property.info))
                            }).inner.clicked()
                                && selected.is_none_or(|proposal| proposal.validate(self.graph, self.controls, self.rtc).is_err())
                                && let crate::client::ObservedPropertyValue::Value(value) = &property.observed
                                && let Ok(proposal) = RtcScalarProposal::new(self.graph, &property.info.key, self.controls, self.rtc)
                            {
                                *self.composer = Some(Proposal::Scalar { proposal, value: value.clone() });
                            }
                        }
                        ui.separator();
                        ui.strong("Artifacts");
                        if self.artifacts.len() >= 64 { ui.weak("Maximum 64 artifact targets"); }
                        else { for binding in self.artifact_eligible {
                            let selected = matches!(self.composer.as_ref(), Some(Proposal::Artifact(row)) if &row.binding == *binding);
                            if ui.selectable_label(selected, &binding.title).on_hover_text(format!("{} / {}", binding.graph, binding.parameter)).clicked() && !selected {
                                *self.composer = Some(Proposal::Artifact(Box::new(ArtifactDraft { binding: (*binding).clone(), selection: None, label: String::new(), preview: None })));
                            }
                        } }
                    });
                });
            }
            1 => {
                match self.composer.as_ref() {
                    Some(Proposal::Scalar { proposal, .. }) => {
                        if let Some(property) = self.eligible.iter().find(|property| property.info.key == proposal.key) {
                            show_observed_scalar(ui, self.observed.and_then(|values| values.get(&property.info.name)));
                        }
                    }
                    Some(Proposal::Artifact(_)) => { ui.weak("Unobserved"); }
                    None => {}
                }
            }
            2 => {
                let scalar_parent = ui.scope_id().with((self.graph, self.rtc.generation, &self.rtc.session_id));
                match self.composer.as_mut() {
                    Some(Proposal::Scalar { proposal, value }) => {
                        if let Some(property) = self.eligible.iter().find(|property| property.info.key == proposal.key) {
                            let scope = property_scope_id(scalar_parent, self.controls, &property.info.key);
                            let mut draft = value.clone();
                            let response = ui.scope_builder(egui::UiBuilder::new().scope_id(scope), |ui| {
                                ui.add_enabled_ui(property.info.writable, |ui| edit_value(ui, &property.info, &mut draft)).inner
                            }).inner;
                            if response.enabled() && response.changed() {
                                *value = draft;
                            }
                        }
                    }
                    Some(Proposal::Artifact(row)) => {
                        ui.push_id(("artifact-composer", row.binding.parameter.clone()), |ui| show_artifact_proposal(ui, row, self.configuration, self.preparation_busy, self.actions));
                    }
                    None => {}
                }
            }
            3 => {
                let ready = match self.composer.as_ref() {
                    Some(Proposal::Scalar { proposal, value }) => self.scalar_ready(proposal, value),
                    Some(Proposal::Artifact(row)) => self.artifacts.len() < 64 && self.artifact_eligible.contains(&&row.binding) && row.selection.is_some() && row.preview.is_some() && !self.preparation_busy,
                    None => false,
                };
                if ui.add_enabled(ready, egui::Button::new("+ Add").min_size(egui::vec2(88.0, ui.spacing().interact_size.y))).on_hover_text("Append this completed proposal to the staged rows without changing the RTC").clicked() { self.add_requested = true; }
            }
            _ => unreachable!(),
        });
    }
}

impl egui_table::TableDelegate for TransactionTable<'_> {
    fn header_cell_ui(&mut self, ui: &mut egui::Ui, cell: &egui_table::HeaderCellInfo) {
        egui::Frame::new().inner_margin(6.0).show(ui, |ui| {
            ui.strong(["Property", "Observed", "Proposed", ""][cell.col_range.start]);
        });
    }

    fn row_ui(&mut self, ui: &mut egui::Ui, row: u64) {
        if row.is_multiple_of(2) {
            ui.painter()
                .rect_filled(ui.max_rect(), 0.0, ui.visuals().faint_bg_color);
        }
    }

    fn default_row_height(&self) -> f32 {
        44.0
    }

    fn row_top_offset(&self, _ctx: &egui::Context, _table_id: egui::Id, row: u64) -> f32 {
        let row = row as usize;
        let scalars = row.min(self.properties.len());
        let artifacts = row
            .saturating_sub(self.properties.len())
            .min(self.artifacts.len());
        let composer = usize::from(
            row > self.properties.len() + self.artifacts.len()
                && matches!(self.composer, Some(Proposal::Artifact(_))),
        );
        scalars as f32 * 44.0
            + (artifacts + composer) as f32 * 76.0
            + if row > self.properties.len() + self.artifacts.len() && composer == 0 {
                44.0
            } else {
                0.0
            }
    }

    fn cell_ui(&mut self, ui: &mut egui::Ui, cell: &egui_table::CellInfo) {
        self.cell(ui, cell.row_nr as usize, cell.col_nr);
    }
}

#[cfg(test)]
mod tests;
