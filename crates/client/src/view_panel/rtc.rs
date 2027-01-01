//! Local RTC controls; rendering consumes only client-owned observations.

mod loop_controls;
mod observations;
pub use observations::show_connection_status;
mod remote;
#[cfg(test)]
mod tests;

use super::layout::{PanelArea, PanelContent, show_panel_content, show_settings_grid};
use crate::operator_view::CorrectionLoopBinding;
#[cfg(test)]
use crate::rtc::RtcScalar;
use crate::rtc::{
    CorrectionLoops, RtcCommand, RtcSnapshot, SessionControl, background_read, observed_loop,
};
use crate::settings_search::Section;

#[derive(Clone)]
pub enum RtcPanelAction {
    /// Deliberate selection of a host-authored loop choice, fenced at dispatch.
    RemoteLoop {
        loop_id: String,
        choice: crate::rtc_bridge::LoopChoice,
        generation: u64,
        session_id: String,
    },
    Connect(String),
    Disconnect,
    ViewGraph,
    Command(RtcCommand),
    SetCorrectionLoop {
        guard: Option<Box<crate::rtc::RecoveryClose>>,
        binding: CorrectionLoopBinding,
        closed: bool,
        generation: u64,
        session_id: String,
    },
    ReconcileRecovery {
        binding: CorrectionLoopBinding,
        generation: u64,
        session_id: String,
        owner_instance: i64,
        request_token: i64,
        native_generation: u64,
        recovery_generation: u64,
        loop_generation: u64,
    },
    RestoreReference {
        binding: CorrectionLoopBinding,
        generation: u64,
        session_id: String,
        owner_instance: i64,
        request_token: i64,
    },
    AllowCorrectionClose {
        binding: CorrectionLoopBinding,
        generation: u64,
        session_id: String,
        owner_instance: i64,
        request_token: i64,
    },
    ChooseArtifact(crate::artifact::ParameterBinding),
    ReadArtifact(usize),
    SubmitUpdates {
        properties: Option<RtcCommand>,
        artifacts: Vec<crate::artifact::CatalogSelection>,
    },
    RefreshCatalog(Option<u64>),
    LoadCatalogArtifact(String, crate::artifact::ParameterBinding),
    ClearArtifact,
    ApplyDmOffset {
        source: crate::client::NodeIdentity,
        view_id: String,
        binding: crate::artifact::ParameterBinding,
        values: Vec<f32>,
        generation: u64,
        session_id: String,
    },
}

#[derive(Clone, Default)]
pub struct RtcPanel {
    socket_path: String,
    group: String,
    pub(crate) loops: CorrectionLoops,
    error: Option<String>,
    pending_refresh: Option<(u64, Option<String>)>,
    pub(crate) pending_action: Option<(u64, Option<String>, RtcPanelAction)>,
    remote_loops: Option<Vec<crate::rtc_bridge::LoopControl>>,
}

impl RtcPanel {
    /// Restrict hosts that expose settings updates without RTC lifecycle control.
    pub fn set_lifecycle_controls(&mut self, enabled: bool) {
        self.loops.lifecycle_controls_disabled = !enabled;
    }
    /// Show the session control contract without emitting an action.
    pub fn show_help(&self, ui: &mut egui::Ui, snapshot: &RtcSnapshot, preview: bool) {
        if preview || !snapshot.connected {
            ui.label(if preview {
                "Preview of the Session panel. Connect to a running RTC to see its operating state."
            } else {
                "Open Connection and select an RTC session to inspect its state."
            });
            return;
        }
        let mut rows = Vec::new();
        if self.controls_available(snapshot)
            && snapshot.fresh_status
            && snapshot.session_id.is_some()
            && !self.loops.lifecycle_controls_disabled
        {
            rows.extend([("Start / Stop", "Acquisition"), ("Reset", "RTC state")]);
        }
        if !self.loops.bindings().is_empty() {
            rows.push((
                "Loop controls",
                "Open holds correction and Close resumes it when the owner offers these actions. Acquisition continues.",
            ));
        }
        rows.extend([
            ("Refresh", "Read status"),
            ("Disconnect", "Leave RTC running"),
            ("Unknown outcome", "Unresolved · no automatic retry"),
            ("Lost response", "Refresh cannot resolve"),
        ]);
        super::help::show_controls(ui, &rows);
    }

    /// Forget operator actions and notices belonging to the previous attachment.
    pub fn reset_access(&mut self) {
        self.error = None;
        self.pending_refresh = None;
        self.pending_action = None;
    }

    pub fn set_error(&mut self, error: String) {
        self.error = Some(error);
    }

    /// Take one explicit status read before automatic observations resume.
    pub fn take_refresh(&mut self, snapshot: &RtcSnapshot) -> Option<RtcCommand> {
        let (generation, session) = self.pending_refresh.as_ref()?;
        if !snapshot.connected
            || *generation != snapshot.generation
            || session != &snapshot.session_id
        {
            self.pending_refresh = None;
            return None;
        }
        if snapshot.pending.is_some() {
            return None;
        }
        self.pending_refresh = None;
        Some(RtcCommand::Status)
    }

    /// Take one explicit action after a background read, before automatic reads resume.
    pub fn take_action(&mut self, snapshot: &RtcSnapshot) -> Option<RtcPanelAction> {
        let (generation, session, action) = self.pending_action.as_ref()?;
        let valid = snapshot.connected
            && *generation == snapshot.generation
            && session == &snapshot.session_id
            && match action {
                RtcPanelAction::RemoteLoop {
                    generation,
                    session_id,
                    ..
                } => {
                    *generation == snapshot.generation
                        && snapshot.session_id.as_deref() == Some(session_id)
                }
                RtcPanelAction::Command(command) => {
                    !command.is_mutation()
                        || (snapshot.fresh_status
                            && !self.loops.lifecycle_controls_disabled
                            && command.lifecycle_available_in(snapshot.state))
                }
                RtcPanelAction::SetCorrectionLoop {
                    binding,
                    closed,
                    guard,
                    ..
                } => {
                    snapshot.state == Some(crate::rtc::RtcState::Running)
                        && !self.loops.updates_pending
                        && observed_loop(binding, snapshot, self.loops.session_matches).is_some()
                        && (!closed
                            || self
                                .loops
                                .validate_correction_close(binding, snapshot, self.loops.now_ns)
                                .as_ref()
                                == Ok(guard))
                }
                RtcPanelAction::ReconcileRecovery { .. }
                | RtcPanelAction::RestoreReference { .. }
                | RtcPanelAction::AllowCorrectionClose { .. } => {
                    self.recovery_intent_current(action, snapshot)
                }
                _ => false,
            };
        if !valid {
            self.pending_action = None;
            self.error =
                Some("Session controls changed; select the action again after refreshing.".into());
            return None;
        }
        if snapshot.pending.is_some() {
            return None;
        }
        self.pending_action.take().map(|(_, _, action)| action)
    }

    fn controls_available(&self, snapshot: &RtcSnapshot) -> bool {
        snapshot.connected
            && self.pending_action.is_none()
            && (snapshot.pending.is_none() || background_read(snapshot))
    }

    fn issue_action(
        &mut self,
        snapshot: &RtcSnapshot,
        action: RtcPanelAction,
        actions: &mut Vec<RtcPanelAction>,
    ) {
        if background_read(snapshot) {
            self.pending_action = Some((snapshot.generation, snapshot.session_id.clone(), action));
        } else {
            actions.push(action);
        }
    }

    /// Retire deferred gestures when verification is lost, even while hidden.
    pub fn update(&mut self, snapshot: &RtcSnapshot) {
        let changed = self.loops.update_session(snapshot);
        if changed || !snapshot.fresh_status {
            self.pending_action = None;
        }
        if changed {
            self.remote_loops = None;
        }
    }

    /// Binding changes retire recovery proof; temporary readiness only gates actions.
    pub fn update_correction_loops(
        &mut self,
        bindings: &[CorrectionLoopBinding],
        session_matches: bool,
        updates_pending: bool,
    ) {
        if self
            .loops
            .configure(bindings, session_matches, updates_pending)
        {
            self.remote_loops = None;
        }
    }

    /// Observe native recovery proof using the host monotonic clock.
    pub fn update_recovery(&mut self, snapshot: &RtcSnapshot, now_ns: Option<u64>) {
        self.loops.update_recovery(snapshot, now_ns);
    }

    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        snapshot: &RtcSnapshot,
        actions: &mut Vec<RtcPanelAction>,
    ) {
        self.show_content(ui, snapshot, PanelContent::Combined, actions);
    }

    pub fn show_content(
        &mut self,
        ui: &mut egui::Ui,
        snapshot: &RtcSnapshot,
        content: PanelContent,
        actions: &mut Vec<RtcPanelAction>,
    ) {
        self.show_inner(ui, snapshot, content, None, actions);
    }

    /// Present session observations with their shared RTC settings in one panel.
    pub fn show_content_with_controls(
        &mut self,
        ui: &mut egui::Ui,
        snapshot: &RtcSnapshot,
        content: PanelContent,
        controls: &mut super::RtcGraphControlsPanel,
        actions: &mut Vec<RtcPanelAction>,
    ) {
        self.show_inner(ui, snapshot, content, Some(controls), actions);
    }

    fn show_inner(
        &mut self,
        ui: &mut egui::Ui,
        snapshot: &RtcSnapshot,
        content: PanelContent,
        mut controls: Option<&mut super::RtcGraphControlsPanel>,
        actions: &mut Vec<RtcPanelAction>,
    ) {
        self.update(snapshot);
        show_panel_content(
            ui,
            egui::vec2(900.0, 600.0),
            content,
            egui::Id::unique("rtc-session-content"),
            |area, ui| {
                egui::ScrollArea::vertical()
                    .id_salt(("rtc-session", area as u8))
                    .show(ui, |ui| match area {
                        PanelArea::Display => {
                            observations::show_summary(ui, snapshot);
                            self.show_controls(ui, snapshot, actions);
                            self.show_correction_loops(ui, snapshot, actions);
                            observations::show_activity(ui, snapshot, |request| {
                                !self.loop_request_matches(snapshot, request)
                            });
                            if let Some(error) = &self.error {
                                ui.colored_label(ui.visuals().error_fg_color, error);
                            }
                            observations::show(ui, snapshot);
                            self.show_diagnostics(ui, snapshot, controls.as_deref(), actions);
                        }
                        PanelArea::Settings => {
                            if let Some(controls) = controls.as_deref_mut() {
                                controls.show_content(
                                    ui,
                                    snapshot,
                                    PanelContent::Settings,
                                    actions,
                                );
                            }
                        }
                    });
            },
        );
    }

    fn show_diagnostics(
        &mut self,
        ui: &mut egui::Ui,
        snapshot: &RtcSnapshot,
        controls: Option<&super::RtcGraphControlsPanel>,
        actions: &mut Vec<RtcPanelAction>,
    ) {
        Section::new("Diagnostics")
            .id_salt("rtc-session-diagnostics")
            .show(ui, |ui| {
                show_settings_grid(ui, "rtc-session-diagnostics", |ui| {
                    ui.label("Connection generation");
                    ui.label(snapshot.generation.to_string()).on_hover_text(
                        "GUI connection identity used to distinguish retained observations and requests after reconnecting. This is not an algorithm generation.",
                    );
                    ui.end_row();
                });
                if let Some(controls) = controls {
                    controls.show_diagnostics(ui, snapshot);
                }
                self.show_groups(ui, snapshot, actions);
            });
    }

    pub(crate) fn show_controls(
        &mut self,
        ui: &mut egui::Ui,
        snapshot: &RtcSnapshot,
        actions: &mut Vec<RtcPanelAction>,
    ) {
        let idle = snapshot.connected && snapshot.pending.is_none();
        let verified = self.controls_available(snapshot)
            && snapshot.fresh_status
            && snapshot.session_id.is_some()
            && !self.loops.lifecycle_controls_disabled;
        ui.horizontal_wrapped(|ui| {
            ui.add_enabled_ui(verified, |ui| {
                for control in [
                    SessionControl::Start,
                    SessionControl::Stop,
                    SessionControl::Reset,
                ] {
                    let response = ui.add_enabled(
                        control.available_in(snapshot.state),
                        egui::Button::new(control.label()),
                    );
                    let response = if control == SessionControl::Reset {
                        response.on_hover_text("Stop the RTC before resetting.")
                    } else {
                        response
                    };
                    if response.clicked() {
                        self.issue_action(
                            snapshot,
                            RtcPanelAction::Command(control.command()),
                            actions,
                        );
                    }
                }
            });
            let observing = snapshot.pending_observation
                && snapshot
                    .pending
                    .as_ref()
                    .is_some_and(|request| !request.command.is_mutation());
            if ui
                .add_enabled(
                    snapshot.connected && (idle || observing),
                    egui::Button::new(SessionControl::Refresh.label()),
                )
                .clicked()
            {
                if idle {
                    self.pending_refresh = None;
                    actions.push(RtcPanelAction::Command(RtcCommand::Status));
                } else {
                    // Coalesce repeated clicks; this is a read tied to this connection.
                    self.pending_refresh = Some((snapshot.generation, snapshot.session_id.clone()));
                }
            }
        });
    }

    fn show_groups(
        &mut self,
        ui: &mut egui::Ui,
        snapshot: &RtcSnapshot,
        actions: &mut Vec<RtcPanelAction>,
    ) {
        let idle = snapshot.connected && snapshot.pending.is_none();
        Section::new("Execution groups")
            .keywords("Refresh groups Select group Observed state Start group Stop group")
            .show(ui, |ui| {
            ui.add_enabled_ui(idle, |ui| {
                command_button(ui, "Refresh groups", RtcCommand::Groups, actions);
            });
            let Some(groups) = &snapshot.groups else {
                ui.weak("Load the RTC's declared groups to pause a processing path independently of the session.");
                return;
            };
            if groups.is_empty() {
                ui.weak("This RTC declares no execution groups.");
                return;
            }
            ui.weak("RTC-defined sets of nodes. Stopping a group preserves the session and its state.");
            show_settings_grid(ui, "rtc-execution-groups", |ui| {
                ui.label("Group");
                egui::ComboBox::from_id_salt("rtc-execution-group")
                    .selected_text(if groups.contains_key(&self.group) { &self.group } else { "Select group" })
                    .truncate()
                    .width(ui.available_width())
                    .show_ui(ui, |ui| {
                        for name in groups.keys() { ui.selectable_value(&mut self.group, name.clone(), name); }
                    });
                ui.end_row();
                if let Some(state) = groups.get(&self.group) {
                    ui.label("Observed state");
                    ui.label(match state { crate::rtc::RtcGroupState::Running => "Running", crate::rtc::RtcGroupState::Stopped => "Stopped" });
                    ui.end_row();
                }
            });
            ui.add_enabled_ui(!self.loops.lifecycle_controls_disabled && idle && snapshot.fresh_status && snapshot.session_id.is_some() && groups.contains_key(&self.group), |ui| {
                ui.horizontal_wrapped(|ui| {
                    command_button(ui, "Start group", RtcCommand::StartGroup { group: self.group.clone() }, actions);
                    command_button(ui, "Stop group", RtcCommand::StopGroup { group: self.group.clone() }, actions);
                });
            });
        });
    }

    /// Advanced locator editor used only by the workstation connection dialog.
    /// Rendering emits only an explicit connect/disconnect intent, never a command.
    pub fn show_connection(
        &mut self,
        ui: &mut egui::Ui,
        snapshot: &RtcSnapshot,
        actions: &mut Vec<RtcPanelAction>,
    ) {
        ui.label("Native session locator");
        ui.add(egui::TextEdit::singleline(&mut self.socket_path)
            .hint_text("/run/user/…/control.json")
            .desired_width(ui.available_width())).on_hover_text(
                "Explicit local locator file. The GUI verifies the named session and reads fresh status before enabling controls.",
            );
        if snapshot.connected {
            if ui
                .button("Disconnect RTC")
                .on_hover_text("Detach GUI controls without stopping the RTC.")
                .clicked()
            {
                actions.push(RtcPanelAction::Disconnect);
            }
        } else if ui
            .add_enabled(
                !self.socket_path.trim().is_empty(),
                egui::Button::new("Connect to session"),
            )
            .clicked()
        {
            self.error = None;
            actions.push(RtcPanelAction::Connect(self.socket_path.trim().to_owned()));
        }
        if let Some(error) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
    }
}

fn command_button(
    ui: &mut egui::Ui,
    label: &str,
    command: RtcCommand,
    actions: &mut Vec<RtcPanelAction>,
) {
    if ui.button(label).clicked() {
        actions.push(RtcPanelAction::Command(command));
    }
}
