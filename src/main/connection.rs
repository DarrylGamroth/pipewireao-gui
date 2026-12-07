//! GUI attachment to existing local sessions and read-only PipeWire observation.

use super::{PipeWireAoApp, egui};
use pipewireao_gui::{
    client::ConnectionStatus,
    rtc::RtcSessionRecord,
    view_panel::{RtcPanelAction, RtcSessionPickerAction},
    workstation_menu,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ConnectionDialog {
    Session,
    PipeWire,
}

enum ReconnectTarget<'a> {
    Rtc(&'a RtcSessionRecord),
    PipeWire,
}

impl PipeWireAoApp {
    pub(super) fn open_connection_dialog(&mut self, dialog: ConnectionDialog) {
        self.rtc_auto_select = false;
        self.connection_dialog = Some(dialog);
        self.connection_remote.clone_from(&self.remote);
        if dialog == ConnectionDialog::Session && self.rtc_session_entries.is_empty() {
            self.refresh_rtc_sessions();
        }
    }

    pub(super) fn can_reconnect(&self) -> bool {
        self.reconnect_target().is_some()
    }

    fn reconnect_target(&self) -> Option<ReconnectTarget<'_>> {
        if self.rtc_attach_pending {
            return None;
        }
        if !self.rtc_model.snapshot_ref().connected
            && let Some(record) = self.last_rtc_session.as_ref()
        {
            Some(ReconnectTarget::Rtc(record))
        } else if self.adapter.is_some()
            && self.client_model.snapshot().connection_status == ConnectionStatus::Disconnected
        {
            Some(ReconnectTarget::PipeWire)
        } else {
            None
        }
    }

    pub(super) fn show_connection_dialog(&mut self, ui: &mut egui::Ui) {
        let Some(mut dialog) = self.connection_dialog else {
            return;
        };
        let mut actions = Vec::new();
        let mut session_action = None;
        let mut observe = false;
        let mut disconnect = false;
        let mut reconnect = false;
        let keep_open = workstation_menu::connection_dialog(ui.ctx(), |ui| {
            ui.horizontal(|ui| {
                ui.add_enabled_ui(!self.rtc_attach_pending, |ui| {
                    ui.selectable_value(&mut dialog, ConnectionDialog::Session, "RTC session");
                    ui.selectable_value(&mut dialog, ConnectionDialog::PipeWire, "PipeWire only");
                });
            });
            match dialog {
                ConnectionDialog::Session => {
                    let snapshot = self.rtc_model.snapshot();
                    let fresh_state = snapshot.fresh_status.then_some(snapshot.state).flatten();
                    ui.add_enabled_ui(!self.rtc_attach_pending, |ui| {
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
                    });
                    if self.rtc_attach_pending && self.rtc_selection_pending.is_none() {
                        ui.label("Checking session…");
                    }
                    ui.add_enabled_ui(!self.rtc_attach_pending, |ui| {
                        ui.collapsing("Advanced", |ui| {
                            self.rtc_panel.show_connection(ui, &snapshot, &mut actions);
                        });
                    });
                }
                ConnectionDialog::PipeWire => {
                    ui.label("PipeWire remote");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.connection_remote)
                            .hint_text("Remote name")
                            .desired_width(ui.available_width()),
                    );
                    observe = ui
                        .add_enabled(
                            !self.connection_remote.trim().is_empty(),
                            egui::Button::new("Connect PipeWire"),
                        )
                        .clicked();
                }
            }
            ui.horizontal(|ui| {
                if self.can_reconnect() {
                    reconnect = ui.button("Reconnect").clicked();
                }
                if self.adapter.is_some()
                    || self.rtc_model.snapshot_ref().connected
                    || self.panel_preview
                {
                    let label = if self.panel_preview {
                        "Leave renderer study"
                    } else {
                        "Disconnect"
                    };
                    disconnect = ui
                        .button(label)
                        .on_hover_text("Detach the GUI without stopping the RTC.")
                        .clicked();
                }
            });
        })
        .is_some();
        if !keep_open {
            self.rtc_session.cancel_selection();
            self.rtc_attach_pending = false;
            self.rtc_selection_pending = None;
            self.connection_dialog = None;
        } else if disconnect {
            self.disconnect();
            self.connection_dialog = None;
        } else if reconnect {
            match self.reconnect_target() {
                Some(ReconnectTarget::Rtc(record)) => self.select_rtc_session(record.clone()),
                Some(ReconnectTarget::PipeWire) => {
                    let graph_remote = self.rtc_graph_remote.take();
                    self.connect(ui.ctx());
                    self.rtc_graph_remote = graph_remote;
                    self.connection_dialog = None;
                }
                None => {}
            }
        } else if observe {
            self.disconnect_rtc();
            self.last_rtc_session = None;
            self.remote.clone_from(&self.connection_remote);
            self.connect(ui.ctx());
            self.connection_dialog = None;
        } else if let Some(action) = session_action {
            match action {
                RtcSessionPickerAction::Refresh => self.refresh_rtc_sessions(),
                RtcSessionPickerAction::VerifyAndSelect(record) => self.select_rtc_session(record),
            }
        } else if !actions.is_empty() {
            for action in actions {
                if let RtcPanelAction::Connect(path) = action {
                    self.connect_session(path);
                } else {
                    self.process_rtc_actions(vec![action]);
                }
            }
        } else {
            self.connection_dialog = Some(dialog);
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
        self.direct_engineering_access = false;
        self.process_rtc_actions(vec![RtcPanelAction::Connect(path.trim().to_owned())]);
    }

    pub(super) fn show_connection_status(&self, ui: &mut egui::Ui) {
        pipewireao_gui::view_panel::show_connection_status(
            ui,
            &self.rtc_model.snapshot(),
            self.rtc_selected_session.as_ref(),
            self.client_model.snapshot(),
            self.rtc_attach_pending,
        );
    }
}

#[cfg(test)]
#[path = "connection/tests.rs"]
mod tests;
