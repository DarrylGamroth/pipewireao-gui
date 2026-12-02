//! Platform shell for host-advertised sessions and explicitly selected view files.
use super::{PipeWireAoApp, sessions::SessionClient};
use eframe::egui;
use pipewireao_gui::{
    client::ConnectionGeneration,
    session_bridge::{Action, Choice, Event, Selected},
};

impl PipeWireAoApp {
    pub(super) fn poll_sessions(&mut self, context: &egui::Context) {
        if self.rtc_full_profile
            && self.configuration_ready
            && self.adapter.is_some()
            && self.session_client.is_none()
            && !self.sessions_attempted
        {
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
                    Event::Ready if failure.is_none() => self.session_action(Action::Refresh),
                    Event::Selected { selection } => {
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
                        self.pending_view_config = None;
                        self.diagnostic = Some(detail);
                    }
                    _ => {}
                }
            }
            if let Some(error) = failure {
                self.session_client = None;
                self.pending_view_config = None;
                self.diagnostic = Some(error);
            }
        }
        if let Some(result) = self.view_config.poll(super::config_limits()) {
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

    pub(super) fn session_action(&mut self, mut action: Action) {
        if let Action::Select {
            current_attachment, ..
        } = &mut action
        {
            *current_attachment = self.attachment.clone();
        }
        if matches!(action, Action::Select { .. } | Action::Configure { .. }) {
            self.disconnect_management();
            self.disconnect_rtc();
            self.engineering_requested = false;
            self.direct_engineering_access = false;
            if let Some(adapter) = self.adapter.as_mut() {
                let _ = adapter.set_engineering_access(false);
            }
        }
        let result = self
            .session_client
            .as_mut()
            .ok_or_else(|| "Session discovery is disconnected".to_owned())
            .and_then(|client| client.submit(action));
        if let Err(error) = result {
            self.pending_view_config = None;
            self.diagnostic = Some(error);
        }
    }

    pub(super) fn switch_attachment(&mut self, selected: Selected, context: &egui::Context) {
        self.disconnect_connections();
        if let Some(old) = self.attachment.replace(selected.attachment) {
            self.session_releases.push_back(old);
        }
        self.generation += 1;
        self.rtc_auto_attach = selected.session.is_some();
        self.client_model = Default::default();
        self.graph_panel = Default::default();
        let repaint = context.clone();
        let origin = web_sys::window()
            .and_then(|window| window.location().origin().ok())
            .unwrap_or_default();
        match pipewireao_gui::browser_adapter::BrowserAdapter::connect_selected(
            &origin,
            &self.token,
            ConnectionGeneration(self.generation),
            self.display_period,
            true,
            self.attachment.as_deref(),
            move || repaint.request_repaint(),
        ) {
            Ok(adapter) => self.adapter = Some(adapter),
            Err(error) => {
                self.diagnostic = Some(error);
                return;
            }
        }
        self.start_configuration_load(context);
    }
}
