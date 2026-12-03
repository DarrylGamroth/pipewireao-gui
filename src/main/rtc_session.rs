use super::PipeWireAoApp;
use pipewireao_gui::{
    rtc::{
        RtcAdapterEvent, RtcAdapterRequest, RtcCommand, RtcEvent, RtcSessionEntry,
        RtcSessionLifecycle, RtcSessionRecord,
    },
    view_panel::RtcPanelAction,
};

const MAX_RTC_SESSION_ENTRIES: usize = 128;

impl PipeWireAoApp {
    pub(super) fn poll_rtc(&mut self, context: &super::egui::Context) {
        if self.rtc_auto_select
            && !self.panel_preview
            && self.rtc_discovery.is_none()
            && std::time::Instant::now() >= self.rtc_discovery_after
        {
            self.refresh_rtc_sessions();
        }
        let discovery = self.rtc_discovery.as_ref().and_then(|worker| worker.poll());
        if let Some(result) = discovery {
            self.rtc_discovery = None;
            match result {
                Ok(entries) => {
                    self.rtc_session_entries = entries;
                    self.rtc_discovery_error = None;
                    if self.rtc_auto_select && !self.panel_preview {
                        let mut candidates = self
                            .rtc_session_entries
                            .iter()
                            .filter(|entry| {
                                self.session_binding.as_ref().is_none_or(|binding| {
                                    entry
                                        .record
                                        .as_ref()
                                        .is_some_and(|record| record.label == binding.label)
                                })
                            })
                            .filter(|entry| {
                                entry.verification
                                    == pipewireao_gui::rtc::RtcSessionVerification::Unverified
                                    || entry.verification
                                        == pipewireao_gui::rtc::RtcSessionVerification::Verified
                            })
                            .filter_map(|entry| entry.record.as_ref());
                        let first = candidates.next().cloned();
                        let multiple = candidates.next().is_some();
                        if multiple {
                            self.rtc_auto_select = false;
                            self.open_connection_dialog(super::ConnectionDialog::Session);
                        } else if let Some(record) = first {
                            self.select_rtc_session(record);
                        }
                    }
                }
                Err(error) => {
                    self.event_log.error("RTC", &error);
                    self.rtc_discovery_error = Some(error);
                }
            }
        }

        self.poll_pending_rtc_selection();
        let events = self
            .rtc_adapter
            .as_mut()
            .map(pipewireao_gui::rtc::RtcAdapter::poll)
            .transpose()
            .unwrap_or_else(|detail| {
                Some(vec![RtcAdapterEvent::Rtc(RtcEvent::ConnectionLost {
                    generation: self.rtc_model.snapshot().generation,
                    detail,
                })])
            })
            .unwrap_or_default();
        for event in events {
            let event = match event {
                RtcAdapterEvent::Selected { .. } | RtcAdapterEvent::SelectionFailed { .. } => {
                    continue;
                }
                RtcAdapterEvent::Rtc(event) => event,
                RtcAdapterEvent::Rejected(detail) => {
                    self.event_log.error("RTC", &detail);
                    self.rtc_panel.set_error(detail);
                    continue;
                }
                RtcAdapterEvent::Enabled(_) => continue,
            };
            let previous = self.rtc_model.snapshot().last;
            self.apply_rtc_event(event);
            let snapshot = self.rtc_model.snapshot();
            if snapshot.last != previous
                && let Some(pipewireao_gui::rtc::RtcLastOutcome::Accepted { request, .. }) =
                    &snapshot.last
                && matches!(request.command, RtcCommand::Status)
            {
                self.queue_session_properties();
            }
            for command in
                pipewireao_gui::rtc::RtcRefresh::after_update(previous.as_ref(), &snapshot)
            {
                if !self.rtc_queries.contains(&command) {
                    self.rtc_queries.push_back(command);
                }
            }
            self.reconcile_selected_status();
            // Revoke access at each event, even when either panel is hidden.
            self.update_rtc_panels();
        }
        self.update_rtc_panels();
        self.advance_updates();
        let snapshot = self.rtc_model.snapshot();
        if self.update_batch.is_none()
            && let Some(action) = self.rtc_panel.take_action(&snapshot)
        {
            self.process_rtc_actions(vec![action]);
        }
        let snapshot = self.rtc_model.snapshot();
        if self.update_batch.is_none()
            && let Some(command) = self
                .rtc_panel
                .take_refresh(&snapshot)
                .or_else(|| self.rtc_graph_controls_panel.take_reload_values(&snapshot))
        {
            self.submit_rtc_command(command);
        }
        let snapshot = self.rtc_model.snapshot();
        if !snapshot.connected {
            self.rtc_queries.clear();
        } else if self.update_batch.is_none()
            && !self.rtc_graph_controls_panel.has_completed_scalar_edit()
            && snapshot.fresh_status
            && snapshot.pending.is_none()
            && let Some(command) = self.rtc_queries.pop_front()
        {
            self.submit_rtc_observation(command);
        }
        let snapshot = self.rtc_model.snapshot();
        if let Some(command) = self.rtc_refresh.next_command(
            &snapshot,
            self.session_binding
                .as_ref()
                .map_or(&[], |binding| binding.graphs.as_slice()),
            self.rtc_refresh_started.elapsed().as_secs_f64(),
            self.update_batch.is_none()
                && !self.rtc_graph_controls_panel.has_completed_scalar_edit()
                && self.rtc_queries.is_empty()
                && self.rtc_adapter.is_some()
                && !super::egui::Popup::is_any_open(context)
                && !context.input(|input| input.pointer.any_down() || input.pointer.any_released())
                && !context.text_edit_focused()
                && !context.egui_is_using_pointer(),
        ) {
            self.submit_rtc_observation(command);
        }
    }

    fn update_rtc_panels(&mut self) {
        self.reconcile_instrument_views();
        let snapshot = self.rtc_model.snapshot();
        for view in &mut self.views {
            view.update_dm_control(&snapshot);
        }
        self.rtc_panel.update(&snapshot);
        self.rtc_panel.update_correction_loops(
            self.session_binding
                .as_ref()
                .map_or(&[], |binding| binding.correction_loops.as_slice()),
            self.native_shape_session_matches(),
            self.update_batch.is_some(),
        );
        self.rtc_panel
            .update_recovery(&snapshot, recovery_clock_ns());
        let matches = self.graph_session_matches();
        self.rtc_graph_controls_panel.update_advertised_controls(
            self.client_model.snapshot(),
            &snapshot,
            self.session_binding
                .as_ref()
                .map_or(&[], |binding| binding.graphs.as_slice()),
            matches,
        );
    }

    fn reconcile_selected_status(&mut self) {
        let snapshot = self.rtc_model.snapshot();
        self.rtc_selected_status_fresh = snapshot.fresh_status;
        if !snapshot.fresh_status {
            if let Some(session_id) = self
                .rtc_selected_session
                .as_ref()
                .map(|session| session.record.session_id.clone())
                && let Some(entry) = self.rtc_session_entries.iter_mut().find(|entry| {
                    entry
                        .record
                        .as_ref()
                        .is_some_and(|record| record.session_id == session_id)
                })
            {
                entry.verification = pipewireao_gui::rtc::RtcSessionVerification::Unverified;
                entry.detail =
                    "Fresh native session status is required before displaying lifecycle.".into();
            }
            return;
        }
        let Some(selected) = self.rtc_selected_session.as_mut() else {
            self.rtc_selected_status_fresh = false;
            return;
        };
        let lifecycle = snapshot.state.map(|state| match state {
            pipewireao_gui::rtc::RtcState::Offline => RtcSessionLifecycle::Offline,
            pipewireao_gui::rtc::RtcState::Configuring => RtcSessionLifecycle::Configuring,
            pipewireao_gui::rtc::RtcState::Ready => RtcSessionLifecycle::SessionReady,
            pipewireao_gui::rtc::RtcState::Running => RtcSessionLifecycle::Running,
            pipewireao_gui::rtc::RtcState::Fault => RtcSessionLifecycle::Fault,
        });
        let Some(lifecycle) = lifecycle else {
            // A selected session without a fresh state cannot display lifecycle.
            self.rtc_selected_status_fresh = false;
            return;
        };
        selected.lifecycle = lifecycle;
        if let Some(entry) = self.rtc_session_entries.iter_mut().find(|entry| {
            entry
                .record
                .as_ref()
                .is_some_and(|record| record.session_id == selected.record.session_id)
        }) {
            entry.verification = pipewireao_gui::rtc::RtcSessionVerification::Verified;
            entry.detail.clear();
        }
    }

    pub(super) fn disconnect_rtc(&mut self) {
        if let Some(mut adapter) = self.rtc_adapter.take()
            && let Ok(events) = pipewireao_gui::rtc::RtcAdapter::poll(&mut adapter)
        {
            // Record queued outcomes without dispatching work on the old session.
            for event in events {
                if let RtcAdapterEvent::Rtc(event) = event {
                    self.apply_rtc_event(event);
                }
            }
        }
        self.cancel_simulator_reconnect();
        self.clear_artifact();
        self.forget_staged_artifacts();
        self.rtc_auto_select = false;
        self.rtc_graph_pending = None;
        self.rtc_queries.clear();
        self.rtc_refresh = Default::default();
        if self.rtc_graph_remote.take().is_some() {
            self.adapter = None;
            self.client_model = pipewireao_gui::client::ClientModel::default();
            self.retire_stale_port_inspectors();
            self.graph_panel.update(self.client_model.snapshot());
            self.connection_error = None;
            self.direct_engineering_access = false;
        }
        self.pending_rtc_adapter = None;
        self.rtc_selection_pending = None;
        self.rtc_attach_pending = false;
        self.rtc_selected_status_fresh = false;
        if let Some(session_id) = self
            .rtc_selected_session
            .as_ref()
            .map(|session| session.record.session_id.clone())
            && let Some(entry) = self.rtc_session_entries.iter_mut().find(|entry| {
                entry
                    .record
                    .as_ref()
                    .is_some_and(|record| record.session_id == session_id)
            })
        {
            entry.verification = pipewireao_gui::rtc::RtcSessionVerification::Unverified;
            entry.detail.clear();
        }
        self.rtc_selected_session = None;
        self.rtc_model.disconnect();
        self.event_log
            .observe_rtc(self.rtc_model.snapshot_ref(), None);
        if let Some(batch) = self.update_batch.take() {
            let status = batch.disconnected_status(self.rtc_model.snapshot_ref());
            self.rtc_graph_controls_panel
                .set_batch_state(false, Some(status));
        }
        self.rtc_panel.reset_access();
        self.update_rtc_panels();
    }

    pub(super) fn process_rtc_actions(&mut self, actions: Vec<RtcPanelAction>) {
        if self.panel_preview {
            return;
        }
        for action in actions {
            match action {
                RtcPanelAction::RemoteLoop { .. } => self
                    .rtc_panel
                    .set_error("Remote loop intent is unavailable in native host".into()),
                RtcPanelAction::Connect(path) => {
                    let candidate = super::rtc_adapter::RtcAdapter::start(
                        path.into(),
                        self.rtc_model.snapshot().generation.wrapping_add(1),
                    );
                    self.stage_rtc_selection(candidate, None);
                }
                RtcPanelAction::Disconnect => self.disconnect_rtc(),
                RtcPanelAction::ViewGraph => self.rtc_graph_pending = Some(true),
                RtcPanelAction::OpenTransaction => {
                    self.reveal_panel(super::workspace::PanelTab::RtcTransaction);
                }
                RtcPanelAction::Command(command) => self.submit_rtc_command(command),
                RtcPanelAction::SetCorrectionLoop {
                    binding,
                    closed,
                    generation,
                    session_id,
                } => {
                    match self.correction_loop_command(&binding, closed, generation, &session_id) {
                        Ok(command) => self.submit_rtc_command(command),
                        Err(error) => self.rtc_panel.set_error(error),
                    }
                }
                action @ (RtcPanelAction::ReconcileRecovery { .. }
                | RtcPanelAction::RestoreReference { .. }
                | RtcPanelAction::AllowCorrectionClose { .. }) => {
                    match self.recovery_command(&action, recovery_clock_ns()) {
                        Ok(command) => self.submit_rtc_command(command),
                        Err(error) => self.rtc_panel.set_error(error),
                    }
                }
                RtcPanelAction::ChooseArtifact(binding) => self.choose_artifact(binding),
                RtcPanelAction::ReadArtifact(dataset) => self.read_artifact(dataset),
                RtcPanelAction::RefreshCatalog(after) => self.refresh_catalog(after),
                RtcPanelAction::LoadCatalogArtifact(id, binding) => {
                    self.load_catalog_artifact(id, binding)
                }
                RtcPanelAction::SubmitUpdates {
                    properties,
                    artifacts,
                } => self.submit_updates(properties, artifacts),
                RtcPanelAction::ClearArtifact => self.clear_artifact(),
                RtcPanelAction::ApplyDmOffset {
                    source,
                    view_id,
                    binding,
                    values,
                    generation,
                    session_id,
                } => {
                    self.apply_dm_offset(view_id, binding, values, generation, session_id, source);
                }
            }
        }
    }

    fn correction_loop_command(
        &self,
        binding: &pipewireao_gui::operator_view::CorrectionLoopBinding,
        closed: bool,
        generation: u64,
        session_id: &str,
    ) -> Result<RtcCommand, String> {
        self.validate_correction_binding(binding, generation, session_id)?;
        let mut panel = self.rtc_panel.clone();
        panel.update_correction_loops(
            self.session_binding
                .as_ref()
                .map_or(&[], |session| session.correction_loops.as_slice()),
            true,
            false,
        );
        panel.resolve_loop_intent(
            &binding.id,
            &pipewireao_gui::rtc_bridge::LoopIntent::Set(closed),
            &self.rtc_model.snapshot(),
            recovery_clock_ns(),
        )
    }

    fn recovery_command(
        &mut self,
        action: &RtcPanelAction,
        now_ns: Option<u64>,
    ) -> Result<RtcCommand, String> {
        let (binding, generation, session_id) = match action {
            RtcPanelAction::ReconcileRecovery {
                binding,
                generation,
                session_id,
                ..
            }
            | RtcPanelAction::RestoreReference {
                binding,
                generation,
                session_id,
                ..
            }
            | RtcPanelAction::AllowCorrectionClose {
                binding,
                generation,
                session_id,
                ..
            } => (binding, generation, session_id),
            _ => return Err("Not a recovery action".into()),
        };
        self.validate_correction_binding(binding, *generation, session_id)?;
        self.rtc_panel.update_correction_loops(
            self.session_binding
                .as_ref()
                .map_or(&[], |session| session.correction_loops.as_slice()),
            true,
            false,
        );
        self.rtc_panel
            .resolve_loop_action(action, &self.rtc_model.snapshot(), now_ns)
    }

    fn validate_correction_binding(
        &self,
        binding: &pipewireao_gui::operator_view::CorrectionLoopBinding,
        generation: u64,
        session_id: &str,
    ) -> Result<(), String> {
        let snapshot = self.rtc_model.snapshot();
        let declared = self.session_binding.as_ref().is_some_and(|session| {
            session.graphs.contains(&binding.graph) && session.correction_loops.contains(binding)
        });
        let observed = snapshot
            .properties
            .get(&binding.graph)
            .and_then(|values| values.get(&binding.property));
        if !declared
            || !self.native_shape_session_matches()
            || self.update_batch.is_some()
            || snapshot.pending.is_some()
            || snapshot.generation != generation
            || snapshot.session_id.as_deref() != Some(session_id)
            || !matches!(observed, Some(pipewireao_gui::rtc::RtcScalar::Bool(_)))
        {
            return Err(
                "Session or correction-loop observation changed; refresh before applying.".into(),
            );
        }
        Ok(())
    }

    fn apply_dm_offset(
        &mut self,
        view_id: String,
        binding: pipewireao_gui::artifact::ParameterBinding,
        values: Vec<f32>,
        generation: u64,
        session_id: String,
        source: pipewireao_gui::client::NodeIdentity,
    ) {
        let snapshot = self.rtc_model.snapshot();
        let declared = self
            .views
            .iter()
            .find(|view| view.id() == view_id)
            .and_then(|view| view.dm_shape_control_binding())
            .is_some_and(|control| control.parameter == binding)
            && self
                .views
                .iter()
                .find(|view| view.id() == view_id)
                .and_then(|view| view.dm_control_source())
                == Some(source);
        let verified = self.rtc_selected_session.as_ref().is_some_and(|selected| {
            selected.record.session_id == session_id
                && self
                    .session_binding
                    .as_ref()
                    .is_some_and(|configured| configured.label == selected.record.label)
        });
        let result = if !declared
            || !verified
            || !self.rtc_selected_status_fresh
            || !snapshot.connected
            || !snapshot.fresh_status
            || snapshot.pending.is_some()
            || snapshot.generation != generation
            || snapshot.session_id.as_deref() != Some(&session_id)
        {
            Err("Session or shape-control declaration changed; inspect the current offset before applying".into())
        } else {
            crate::artifact_loader::stage_parameter_values(&binding, &values)
        };
        match result {
            Ok(file) => {
                let command = RtcCommand::Parameter {
                    graph: binding.graph,
                    parameter: binding.parameter,
                    element_type: "F32_LE".into(),
                    dimensions: binding.shape,
                    schema: binding.schema,
                    path: file.path().to_string_lossy().into_owned(),
                };
                self.submit_rtc_command_for_view(command, Some(file), Some(&view_id), false);
            }
            Err(error) => {
                if let Some(view) = self.views.iter_mut().find(|view| view.id() == view_id) {
                    view.set_dm_control_error(error);
                }
            }
        }
    }

    pub(super) fn refresh_rtc_sessions(&mut self) {
        if self.rtc_discovery.is_some() {
            return;
        }
        self.rtc_discovery_error = None;
        self.rtc_discovery_after = std::time::Instant::now() + std::time::Duration::from_secs(5);
        match super::rtc_adapter::RtcDiscovery::start() {
            Ok(discovery) => self.rtc_discovery = Some(discovery),
            Err(error) => self.rtc_discovery_error = Some(error),
        }
    }

    pub(super) fn connect_pending_session_graph(&mut self, context: &super::egui::Context) {
        if self.connection_dialog == Some(super::ConnectionDialog::PipeWire) {
            return;
        }
        let Some(focus) = self.rtc_graph_pending else {
            return;
        };
        let snapshot = self.rtc_model.snapshot();
        // Selection's Status must finish before observation can attach. Discovery
        // records alone never supply the observer's remote.
        if !snapshot.fresh_status && snapshot.pending.is_some() {
            return;
        }
        self.rtc_graph_pending = None;
        let Some(selected) = self.rtc_selected_session.as_ref() else {
            return;
        };
        if !snapshot.connected
            || !snapshot.fresh_status
            || !self.rtc_selected_status_fresh
            || snapshot.session_id.as_deref() != Some(selected.record.session_id.as_str())
        {
            self.rtc_panel
                .set_error("Refresh session status to view its graph.".into());
            return;
        }
        let remote = selected.record.remote.clone();
        if self.rtc_graph_remote.as_ref() != Some(&remote)
            || self.adapter.is_none()
            || self.client_model.snapshot().connection_status
                == pipewireao_gui::client::ConnectionStatus::Disconnected
        {
            self.remote = remote.clone();
            self.connect(context);
            self.rtc_graph_remote = Some(remote);
        }
        if focus {
            self.reveal_panel(super::workspace::PanelTab::Graph);
            self.navigation.select(super::workspace::PanelTab::Graph);
        }
    }

    pub(super) fn queue_session_properties(&mut self) {
        self.rtc_queries.clear();
        if self.panel_preview {
            return;
        }
        if let Some(binding) = &self.session_binding
            && self
                .rtc_selected_session
                .as_ref()
                .is_some_and(|selected| selected.record.label == binding.label)
        {
            self.rtc_queries.extend(
                binding
                    .graphs
                    .iter()
                    .cloned()
                    .map(|graph| RtcCommand::Properties { graph }),
            );
        }
    }

    pub(super) fn select_rtc_session(&mut self, record: RtcSessionRecord) {
        let candidate = super::rtc_adapter::RtcAdapter::select(
            record.clone(),
            self.rtc_model.snapshot().generation.wrapping_add(1),
        );
        self.stage_rtc_selection(candidate, Some(record));
    }

    fn stage_rtc_selection(
        &mut self,
        candidate: Result<super::rtc_adapter::RtcAdapter, String>,
        record: Option<RtcSessionRecord>,
    ) {
        self.rtc_auto_select = false;
        self.workspace_open = true;
        match candidate {
            Ok(adapter) => {
                self.rtc_discovery_error = None;
                self.rtc_selection_pending = record.map(|record| record.session_id);
                self.rtc_attach_pending = true;
                self.pending_rtc_adapter = Some(adapter);
            }
            Err(detail) => self.reject_session_selection(RtcSessionEntry {
                record,
                verification: pipewireao_gui::rtc::RtcSessionVerification::Inaccessible,
                detail,
            }),
        }
    }

    fn poll_pending_rtc_selection(&mut self) {
        let Some(result) = self
            .pending_rtc_adapter
            .as_ref()
            .and_then(|adapter| adapter.poll_session())
        else {
            return;
        };
        let adapter = self.pending_rtc_adapter.take();
        self.rtc_selection_pending = None;
        self.rtc_attach_pending = false;
        match result {
            Ok(session) => {
                let generation = self.rtc_model.snapshot().generation.wrapping_add(1);
                self.disconnect_rtc();
                self.set_panel_preview(false);
                self.mark_selection_verified(&session);
                self.last_rtc_session = Some(session.record.clone());
                self.rtc_selected_session = Some(session);
                self.rtc_selected_status_fresh = true;
                self.rtc_adapter = adapter;
                self.rtc_model.connect_generation(generation);
                self.event_log.observe_rtc(
                    self.rtc_model.snapshot_ref(),
                    self.rtc_selected_session.as_ref(),
                );
                self.connection_dialog = None;
                self.submit_rtc_command(RtcCommand::Status);
                self.rtc_graph_pending = Some(false);
                self.queue_session_properties();
            }
            Err(entry) => self.reject_session_selection(entry),
        }
    }

    fn reject_session_selection(&mut self, entry: RtcSessionEntry) {
        let detail = if entry.detail.is_empty() {
            "RTC session verification failed".into()
        } else {
            entry.detail.clone()
        };
        self.record_selection_failure(entry);
        self.event_log.error("RTC", &detail);
        self.rtc_discovery_error = Some(detail.clone());
        self.rtc_panel.set_error(detail);
        self.connection_dialog = Some(super::ConnectionDialog::Session);
    }

    fn record_selection_failure(&mut self, entry: RtcSessionEntry) {
        if let Some(session_id) = entry
            .record
            .as_ref()
            .map(|record| record.session_id.clone())
            && let Some(existing) = self.rtc_session_entries.iter_mut().find(|candidate| {
                candidate
                    .record
                    .as_ref()
                    .is_some_and(|record| record.session_id == session_id)
            })
        {
            *existing = entry;
        } else if self.rtc_session_entries.len() < MAX_RTC_SESSION_ENTRIES {
            self.rtc_session_entries.push(entry);
        } else {
            self.rtc_discovery_error = Some(format!(
                "Session list limit ({MAX_RTC_SESSION_ENTRIES}) reached; selection failure was not added to the list."
            ));
        }
    }

    fn mark_selection_verified(&mut self, session: &pipewireao_gui::rtc::RtcSelectedSession) {
        if let Some(entry) = self.rtc_session_entries.iter_mut().find(|entry| {
            entry
                .record
                .as_ref()
                .is_some_and(|record| record.session_id == session.record.session_id)
        }) {
            entry.verification = pipewireao_gui::rtc::RtcSessionVerification::Verified;
            entry.detail.clear();
        }
    }

    fn submit_rtc_command(&mut self, command: RtcCommand) {
        self.submit_rtc_command_with_artifact(command, None);
    }

    pub(super) fn submit_rtc_command_with_artifact(
        &mut self,
        command: RtcCommand,
        artifact: Option<std::sync::Arc<crate::artifact_loader::StagedFile>>,
    ) {
        self.submit_rtc_command_for_view(command, artifact, None, false);
    }

    fn submit_rtc_observation(&mut self, command: RtcCommand) {
        self.submit_rtc_command_for_view(command, None, None, true);
    }

    fn submit_rtc_command_for_view(
        &mut self,
        command: RtcCommand,
        artifact: Option<std::sync::Arc<crate::artifact_loader::StagedFile>>,
        view_id: Option<&str>,
        observation: bool,
    ) {
        if self.update_batch.is_some() {
            self.rtc_graph_controls_panel.set_error(
                "Wait for the staged update sequence to finish before issuing another RTC command"
                    .into(),
            );
            return;
        }
        if command.is_mutation() {
            // Property/parameter writes preserve the verified instrument and
            // observations. Only lifecycle commands invalidate lifecycle status;
            // transport loss and identity changes retain their existing fences.
            if matches!(
                command,
                RtcCommand::SessionStart
                    | RtcCommand::SessionStop
                    | RtcCommand::Reset
                    | RtcCommand::StartGroup { .. }
                    | RtcCommand::StopGroup { .. }
            ) {
                self.rtc_selected_status_fresh = false;
            }
            self.rtc_queries.clear();
        }
        let request = if observation {
            self.rtc_model.request_observation(command)
        } else {
            self.rtc_model.request(command)
        };
        match request {
            Ok(request) => {
                let result = self
                    .rtc_adapter
                    .as_mut()
                    .ok_or_else(|| "RTC adapter is disconnected".to_owned())
                    .and_then(|adapter| {
                        pipewireao_gui::rtc::RtcAdapter::submit(
                            adapter,
                            RtcAdapterRequest::Command(request.clone()),
                            artifact,
                        )
                    });
                if let Err(detail) = result {
                    if let Some(view) =
                        view_id.and_then(|id| self.views.iter_mut().find(|view| view.id() == id))
                    {
                        view.set_dm_control_error(detail.clone());
                    }
                    self.apply_rtc_event(RtcEvent::NotSent {
                        generation: request.generation,
                        id: request.id,
                        detail,
                    });
                } else if let Some(view) =
                    view_id.and_then(|id| self.views.iter_mut().find(|view| view.id() == id))
                {
                    view.set_dm_control_request(request);
                }
            }
            Err(error) => {
                if let Some(view) =
                    view_id.and_then(|id| self.views.iter_mut().find(|view| view.id() == id))
                {
                    view.set_dm_control_error(error.clone());
                }
                self.rtc_panel.set_error(error.clone());
                self.rtc_graph_controls_panel.set_error(error);
            }
        }
        self.update_rtc_panels();
    }
}

// Native owner evidence uses the same host CLOCK_MONOTONIC epoch. No wall-clock
// conversion or browser approximation can authorize recovery controls.
fn recovery_clock_ns() -> Option<u64> {
    use nix::time::{ClockId, clock_gettime};
    let now = clock_gettime(ClockId::CLOCK_MONOTONIC).ok()?;
    u64::try_from(now.tv_sec())
        .ok()?
        .checked_mul(1_000_000_000)?
        .checked_add(u64::try_from(now.tv_nsec()).ok()?)
}

#[cfg(test)]
#[path = "rtc_session/tests.rs"]
mod tests;
