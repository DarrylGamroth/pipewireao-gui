//! Platform shell for host-advertised sessions and explicitly selected view files.
use super::{PipeWireAoApp, sessions::SessionClient, workspace};
use eframe::egui;
use pipewireao_gui::{
    browser_adapter::BrowserAdapter,
    client::{AdapterEvent, ClientAdapter, ConnectionGeneration, ConnectionStatus},
    session_bridge::{Action, Choice, Event, Selected},
    workstation_menu::{self, Menu, Settings},
};

pub(super) struct PendingAttachment {
    selection: Selected,
    adapter: BrowserAdapter,
    deadline: f64,
}

impl PipeWireAoApp {
    pub(super) fn poll_sessions(&mut self, context: &egui::Context) {
        let discover =
            (self.rtc_full_profile && self.configuration_ready && self.adapter.is_some())
                || (self.choosing_replacement && self.connection_dialog);
        if discover && self.session_client.is_none() && !self.sessions_attempted {
            self.sessions_attempted = true;
            let origin = web_sys::window()
                .and_then(|window| window.location().origin().ok())
                .unwrap_or_default();
            let repaint = context.clone();
            match SessionClient::connect(&origin, &self.token, move || repaint.request_repaint()) {
                Ok(client) => self.session_client = Some(client),
                Err(error) => self.diagnostic = Some(error),
            }
        }
        if let Some((responses, failure)) = self.session_client.as_mut().map(SessionClient::poll) {
            for response in responses {
                match response.event {
                    Event::Ready if failure.is_none() => {
                        self.session_action(Action::Refresh);
                    }
                    Event::Selected { selection } => {
                        if self.selection_request != Some(response.id) {
                            self.release_candidate(selection);
                            continue;
                        }
                        self.selection_request = None;
                        if let Some(candidate) = self.pending_view_config.take() {
                            if failure.is_none() {
                                self.configuration_label = Some(candidate.label);
                                self.session_releases
                                    .push_back(selection.attachment.clone());
                                self.session_action(Action::Configure {
                                    attachment: selection.attachment,
                                    text: candidate.source,
                                    catalogs: candidate.catalogs,
                                });
                            }
                        } else {
                            self.switch_attachment(selection, context);
                        }
                    }
                    Event::Error { detail } => {
                        if self.selection_request == Some(response.id) {
                            self.selection_request = None;
                        }
                        self.pending_view_config = None;
                        self.diagnostic = Some(detail);
                    }
                    _ => {}
                }
            }
            if let Some(error) = failure {
                self.session_client = None;
                self.selection_request = None;
                self.pending_view_config = None;
                self.diagnostic = Some(error);
            }
        }
        if let Some(result) = self.view_config.poll() {
            match result {
                Ok(candidate) => {
                    if let Some(attachment) = self.attachment.clone() {
                        self.configuration_label = Some(candidate.label);
                        self.session_action(Action::Configure {
                            attachment,
                            text: candidate.source,
                            catalogs: candidate.catalogs,
                        });
                    } else {
                        let current = self
                            .rtc_selected
                            .as_ref()
                            .map(|selected| selected.record.session_id.as_str());
                        let choice = self.session_client.as_ref().and_then(|client| {
                            client.choices().iter().find_map(|choice| match choice {
                                Choice::Session { id, hint, .. }
                                    if Some(hint.session_id.as_str()) == current =>
                                {
                                    Some(*id)
                                }
                                Choice::Standalone { id, .. } if self.session_binding.is_none() => {
                                    Some(*id)
                                }
                                _ => None,
                            })
                        });
                        self.pending_view_config = Some(candidate);
                        if let Some(choice_id) = choice {
                            self.session_action(Action::Select {
                                choice_id,
                                current_attachment: None,
                            });
                        } else {
                            self.diagnostic = Some(
                                "Select a session or Standalone to load these operator views"
                                    .into(),
                            );
                        }
                    }
                }
                Err(error) => self.diagnostic = Some(error),
            }
        }
        if self
            .session_client
            .as_ref()
            .is_some_and(|client| !client.busy())
            && let Some(attachment) = self.session_releases.pop_front()
        {
            self.session_action(Action::Release { attachment });
        }
    }

    fn session_action(&mut self, mut action: Action) {
        let selects_attachment = matches!(action, Action::Select { .. } | Action::Configure { .. });
        if let Action::Select {
            current_attachment, ..
        } = &mut action
        {
            *current_attachment = self.attachment.clone();
        }
        let result = self
            .session_client
            .as_mut()
            .ok_or_else(|| "Session discovery is disconnected".to_owned())
            .and_then(|client| client.submit(action));
        match result {
            Ok(id) => {
                if selects_attachment {
                    self.selection_request = Some(id);
                }
            }
            Err(error) => {
                self.pending_view_config = None;
                self.diagnostic = Some(error);
            }
        }
    }

    pub(super) fn switch_attachment(&mut self, selection: Selected, context: &egui::Context) {
        if let Some(pending) = self.pending_attachment.take() {
            self.release_candidate(pending.selection);
        }
        let origin = web_sys::window()
            .and_then(|window| window.location().origin().ok())
            .unwrap_or_default();
        let repaint = context.clone();
        match BrowserAdapter::connect_selected(
            &origin,
            &self.token,
            ConnectionGeneration(self.generation + 1),
            self.display_period,
            true,
            Some(&selection.attachment),
            move || repaint.request_repaint(),
        ) {
            Ok(adapter) => {
                self.diagnostic = None;
                self.pending_attachment = Some(PendingAttachment {
                    selection,
                    adapter,
                    deadline: eframe::web::now_sec() + 15.0,
                });
            }
            Err(error) => self.attachment_failed(selection, error),
        }
    }

    fn attachment_failed(&mut self, selection: Selected, error: String) {
        if self.bridge_lost && self.attachment.as_ref() == Some(&selection.attachment) {
            // A restarted bridge has a new catalogue and cannot resolve the old attachment.
            // Read fresh choices without attaching to the bridge's default RTC.
            self.disconnect();
            self.bridge_lost = true;
            self.connection_failed = true;
            self.choosing_replacement = true;
            self.connection_dialog = true;
        } else {
            self.release_candidate(selection);
        }
        self.diagnostic = Some(error);
    }

    fn release_candidate(&mut self, selection: Selected) {
        if self.attachment.as_deref() != Some(selection.attachment.as_str()) {
            self.session_releases.push_back(selection.attachment);
        }
    }

    pub(super) fn cancel_pending_connection(&mut self) {
        self.selection_request = None;
        self.pending_view_config = None;
        if let Some(pending) = self.pending_attachment.take() {
            self.release_candidate(pending.selection);
        }
    }

    fn reconnect_bridge(&mut self, context: &egui::Context) {
        if self.choosing_replacement {
            self.connection_dialog = true;
            self.sessions_attempted = false;
        } else if let Some(selected) = self.selected_attachment.clone() {
            self.switch_attachment(selected, context);
        } else {
            self.connect(context);
            self.connection_dialog = false;
        }
    }

    pub(super) fn show_connection_status(&mut self, ui: &mut egui::Ui) {
        if self.bridge_lost {
            if !self.connection_dialog {
                let reconnecting = self.pending_attachment.is_some()
                    || (self.adapter.is_some() && !self.connection_failed);
                ui.horizontal_wrapped(|ui| {
                    if reconnecting {
                        ui.spinner();
                        ui.label("Reconnecting to the bridge…");
                    } else {
                        ui.strong("Lost connection to the bridge");
                        if ui.button("Reconnect").clicked() {
                            self.reconnect_bridge(ui.ctx());
                        }
                    }
                    ui.label("RTC state unknown");
                    if ui.button("Show Event log").clicked() {
                        self.reveal_panel(workspace::PanelTab::EventLog);
                        self.navigation.select(workspace::PanelTab::EventLog);
                    }
                });
            }
            return;
        }
        let observation = self.client_model.snapshot();
        let rtc = self.rtc_model.snapshot_ref();
        workstation_menu::show_status_bar(ui, |ui| {
            pipewireao_gui::view_panel::show_connection_status(
                ui,
                rtc,
                self.rtc_selected.as_ref(),
                observation,
                self.rtc_adapter.is_some() && !rtc.connected,
            );
            if self.direct_engineering_access {
                ui.colored_label(ui.visuals().warn_fg_color, "Direct PipeWire controls");
            }
        });
    }

    pub(super) fn poll_pending_attachment(
        &mut self,
        context: &egui::Context,
        now: f64,
    ) -> Vec<AdapterEvent> {
        let Some(candidate) = self.pending_attachment.as_mut() else {
            return Vec::new();
        };
        let events = candidate.adapter.poll();
        let failure = events
            .iter()
            .find_map(|event| {
                if let AdapterEvent::Disconnected { diagnostic, .. } = event {
                    Some(
                        diagnostic
                            .as_deref()
                            .unwrap_or("The new connection closed."),
                    )
                } else {
                    None
                }
            })
            .or_else(|| (now >= candidate.deadline).then_some("The new connection timed out."));

        if let Some(error) = failure {
            let candidate = self
                .pending_attachment
                .take()
                .expect("candidate is pending");
            self.attachment_failed(candidate.selection, error.to_owned());
        } else if events.iter().any(|event| {
            matches!(event, AdapterEvent::Graph { snapshot, .. }
            if snapshot.connection_status == ConnectionStatus::Connected)
        }) {
            let candidate = self
                .pending_attachment
                .take()
                .expect("candidate is pending");
            self.disconnect_connections();
            if let Some(old) = self
                .attachment
                .replace(candidate.selection.attachment.clone())
                && old != candidate.selection.attachment
            {
                self.session_releases.push_back(old);
            }
            self.generation += 1;
            self.connection_failed = false;
            self.choosing_replacement = false;
            self.sessions_attempted = self.session_client.is_some();
            self.rtc_auto_attach = candidate.selection.session.is_some();
            self.selected_attachment = Some(candidate.selection);
            self.client_model = Default::default();
            self.graph_panel = Default::default();
            self.adapter = Some(candidate.adapter);
            self.connection_dialog = false;
            self.start_configuration_load(context);
            return events;
        }
        Vec::new()
    }

    pub(super) fn show_workstation_menu(&mut self, ui: &mut egui::Ui) {
        let previous_period = self.display_period;
        let action = workstation_menu::show(
            ui,
            Menu {
                connection: workstation_menu::connection_label(
                    self.adapter.is_some(),
                    self.connection_failed,
                ),
                fits: self.management_state.fits_available(),
                view_configuration: if self.client_model.snapshot().connection_status
                    == ConnectionStatus::Connected
                    && self
                        .session_client
                        .as_ref()
                        .is_some_and(|client| !client.busy())
                    && !self.view_config.busy()
                    && self.pending_attachment.is_none()
                {
                    Ok(())
                } else {
                    Err("Connect to the bridge before loading a view configuration.")
                },
                can_quit: false,
            },
            Settings {
                show_source_control_tooltips: &mut self.show_source_control_tooltips,
                display_period: &mut self.display_period,
                can_change_rate: self.rtc_full_profile || self.adapter.is_none(),
            },
        );
        if previous_period != self.display_period
            && let Some(adapter) = self.adapter.as_mut()
            && let Err(error) = adapter.set_update_rate(self.display_period)
        {
            self.display_period = previous_period;
            self.diagnostic = Some(error);
        }
        match action {
            Some(workstation_menu::Action::OpenFits) => {
                self.reveal_panel(workspace::PanelTab::FitsInspection);
                self.navigation.select(workspace::PanelTab::FitsInspection);
                self.inspection_actions
                    .push(pipewireao_gui::fits_inspection::InspectionAction::OpenFile);
                self.poll_management(ui.ctx(), eframe::web::now_sec());
            }
            Some(workstation_menu::Action::OpenViewConfiguration) => {
                if let Err(error) = self.view_config.open(ui.ctx()) {
                    self.diagnostic = Some(error);
                }
            }
            Some(workstation_menu::Action::Connection) => {
                self.connection_dialog = true;
                if self.session_client.is_none() {
                    self.sessions_attempted = false;
                }
            }
            Some(workstation_menu::Action::Quit) | None => {}
        }
    }

    pub(super) fn show_connection_dialog(&mut self, context: &egui::Context) {
        if !self.connection_dialog {
            return;
        }
        let mut connect = false;
        let mut disconnect = false;
        let mut action = None;
        let keep_open = workstation_menu::connection_dialog(context, |ui| {
            if self.pending_attachment.is_some() || self.selection_request.is_some() {
                ui.spinner();
                ui.label("Checking connection…");
            } else if !self.choosing_replacement
                && (self.adapter.is_none() || self.connection_failed)
            {
                if self.bridge_lost {
                    ui.strong("Lost connection to the bridge");
                    ui.label("RTC state unknown");
                } else if let Some(error) =
                    self.diagnostic
                        .as_ref()
                        .or(self.client_model.snapshot().diagnostic.as_ref())
                {
                    ui.colored_label(ui.visuals().error_fg_color, error);
                }
                let label = if self.connection_failed {
                    "Reconnect"
                } else {
                    "Connect"
                };
                let selection = ui.visuals().selection;
                connect = ui
                    .add(
                        egui::Button::new(egui::RichText::new(label).color(selection.stroke.color))
                            .fill(selection.bg_fill),
                    )
                    .clicked();
                if self.connection_failed {
                    // A rejected WebSocket handshake can surface as an opaque close.
                    // Keep the original diagnostic and make the retry field visible.
                    ui.label(
                        "If the bridge requires a token, enter all 64 hexadecimal characters.",
                    );
                    token_input(ui, &mut self.token);
                } else {
                    bridge_token(ui, &mut self.token);
                }
            } else if let Some(client) = self.session_client.as_mut() {
                if self.choosing_replacement {
                    ui.label("Select a session to reconnect.");
                }
                if !self.choosing_replacement && !self.rtc_controls_available {
                    ui.weak("RTC controls are disabled on this bridge.");
                }
                if let Some(error) = self
                    .diagnostic
                    .as_ref()
                    .filter(|_| client.error().is_none())
                {
                    ui.colored_label(ui.visuals().error_fg_color, error);
                }
                let snapshot = self.rtc_model.snapshot_ref();
                action = client.show_picker(
                    ui,
                    self.rtc_selected.as_ref(),
                    snapshot.fresh_status,
                    snapshot.state,
                );
            } else if self.choosing_replacement
                || (self.rtc_full_profile && self.configuration_ready)
            {
                ui.label("Session discovery is unavailable.");
                if self.choosing_replacement {
                    if let Some(error) = &self.diagnostic {
                        ui.colored_label(ui.visuals().error_fg_color, error);
                    }
                    bridge_token(ui, &mut self.token);
                }
                if ui.button("Refresh").clicked() {
                    self.sessions_attempted = false;
                }
            } else {
                ui.label("Connecting to the bridge…");
            }
            if self.adapter.is_some() || self.choosing_replacement {
                disconnect = ui
                    .button("Disconnect")
                    .on_hover_text("Detach the GUI without stopping the RTC.")
                    .clicked();
            }
        })
        .is_some();
        if !keep_open {
            self.connection_dialog = false;
            self.cancel_pending_connection();
        } else if disconnect {
            self.disconnect();
            self.connection_dialog = false;
        } else if connect {
            if self.token.trim().len() != self.token.len() {
                self.token = self.token.trim().to_owned();
            }
            self.reconnect_bridge(context);
        } else if let Some(action) = action {
            self.session_action(action);
        }
    }
}

fn bridge_token(ui: &mut egui::Ui, token: &mut String) {
    ui.collapsing("Bridge token (if required)", |ui| {
        token_input(ui, token);
    });
}

fn token_input(ui: &mut egui::Ui, token: &mut String) {
    ui.add(
        egui::TextEdit::singleline(token)
            .password(true)
            .hint_text("Bridge token"),
    )
    .accessible_name("Bridge token");
    if !token.is_empty() {
        ui.horizontal(|ui| {
            ui.label("Token set");
            if ui.button("Clear token").clicked() {
                token.clear();
            }
        });
    }
}
