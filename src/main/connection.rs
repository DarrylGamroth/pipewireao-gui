//! GUI attachment to existing local sessions and read-only PipeWire observation.

use super::{PanelTab, PipeWireAoApp, egui};
use pipewireao_gui::view_panel::{RtcPanelAction, RtcSessionPickerAction};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ConnectionDialog {
    Session,
    PipeWire,
}

impl PipeWireAoApp {
    pub(super) fn open_connection_dialog(&mut self, dialog: ConnectionDialog) {
        self.rtc_auto_select = false;
        self.connection_dialog = Some(dialog);
        // Keep the workspace available if this was opened from the startup prompt.
        self.workspace_open = true;
    }

    pub(super) fn show_connection_dialog(&mut self, ui: &mut egui::Ui) {
        let Some(dialog) = self.connection_dialog else {
            return;
        };
        let mut actions = Vec::new();
        let mut session_action = None;
        let mut observe = false;
        let mut cancel = false;
        let response = egui::Modal::new(egui::Id::unique("workspace-connection")).show(ui, |ui| {
            ui.set_max_width(480.0);
            match dialog {
                ConnectionDialog::Session => {
                    ui.heading("Connect to session");
                    ui.label("Choose a session to see its controls and graph.").on_hover_text("Attachment verifies native status and opens read-only PipeWire observation. It does not start acquisition or enable updates.");
                    if self.panel_preview {
                        ui.colored_label(ui.visuals().warn_fg_color,
                            "Connecting will leave the renderer study.");
                    }
                    let snapshot = self.rtc_model.snapshot();
                    let fresh_state = snapshot.fresh_status.then_some(snapshot.state).flatten();
                    session_action = self.rtc_session_picker.show(
                        ui,
                        super::RtcSessionPickerView {
                            entries: &self.rtc_session_entries,
                            refreshing: self.rtc_discovery.is_some(),
                            selecting_session: self.rtc_selection_pending.as_deref(),
                            selected: self.rtc_selected_session.as_ref(),
                            fresh_status: self.rtc_selected_status_fresh,
                            fresh_state,
                            error: self.rtc_discovery_error.as_deref(),
                        },
                    );
                    ui.collapsing("Advanced", |ui| {
                        self.rtc_panel.show_connection(ui, &snapshot, &mut actions);
                    });
                }
                ConnectionDialog::PipeWire => {
                    ui.heading("Observe PipeWire");
                    ui.label("Read-only graph inspection.").on_hover_text("A standalone PipeWire connection does not attach RTC controls or start acquisition.");
                    if self.panel_preview {
                        ui.colored_label(ui.visuals().warn_fg_color,
                            "Connecting will leave the renderer study.");
                    }
                    ui.label("PipeWire remote");
                    ui.add(egui::TextEdit::singleline(&mut self.remote)
                        .hint_text("Remote name")
                        .desired_width(ui.available_width()));
                    observe = ui.add_enabled(!self.remote.trim().is_empty(),
                        egui::Button::new("Connect PipeWire")).clicked();
                }
            }
            ui.separator();
            cancel = ui.button("Cancel").clicked();
        });
        // A dismissed dialog cannot cause an attachment, even if a button response
        // and dismissal occur in the same pass.
        if cancel || response.should_close() {
            self.connection_dialog = None;
        } else if observe {
            self.rtc_auto_select = false;
            self.rtc_graph_pending = None;
            // A completed startup selection must not overwrite this explicit
            // standalone remote on a later frame.
            if self.rtc_attach_pending {
                self.disconnect_rtc();
            }
            self.connect(ui.ctx());
            self.connection_dialog = None;
        } else if let Some(action) = session_action {
            match action {
                RtcSessionPickerAction::Refresh => self.refresh_rtc_sessions(),
                RtcSessionPickerAction::VerifyAndSelect(record) => {
                    self.select_rtc_session(record);
                    self.connection_dialog = None;
                }
            }
        } else if !actions.is_empty() {
            for action in actions {
                if let RtcPanelAction::Connect(path) = action {
                    self.connect_session(path);
                } else {
                    self.process_rtc_actions(vec![action]);
                }
            }
            self.connection_dialog = None;
        }
    }

    fn connect_session(&mut self, path: String) {
        if path.trim().is_empty() {
            self.rtc_panel
                .set_error("Supervisor locator must not be empty".into());
            return;
        }
        // This is the explicit operator transition out of preview. Ordinary panel
        // actions remain blocked by process_rtc_actions while preview is enabled.
        self.set_panel_preview(false);
        self.workspace_open = true;
        self.direct_engineering_access = false;
        self.reveal_panel(PanelTab::RtcSession);
        self.navigation.select(PanelTab::RtcSession);
        self.process_rtc_actions(vec![RtcPanelAction::Connect(path.trim().to_owned())]);
    }

    pub(super) fn show_connection_status(&self, ui: &mut egui::Ui) {
        pipewireao_gui::view_panel::show_connection_status(
            ui,
            &self.rtc_model.snapshot(),
            self.rtc_selected_session.as_ref(),
            self.client_model.snapshot(),
        );
    }
}

#[cfg(test)]
#[path = "connection/tests.rs"]
mod tests;
