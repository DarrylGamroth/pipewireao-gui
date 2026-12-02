//! Target-neutral UI for discovering and explicitly verifying local RTC sessions.

use crate::rtc::{
    RtcSelectedSession, RtcSessionEntry, RtcSessionLifecycle, RtcSessionRecord,
    RtcSessionVerification, RtcState,
};
use egui::Ui;
use std::collections::BTreeMap;

/// An operator action emitted by the session picker. Neither action mutates RTC state.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RtcSessionPickerAction {
    Refresh,
    VerifyAndSelect(RtcSessionRecord),
}

/// Borrowed observations and pending work displayed by the picker.
pub struct RtcSessionPickerView<'a> {
    pub entries: &'a [RtcSessionEntry],
    pub refreshing: bool,
    pub selecting_session: Option<&'a str>,
    pub selected: Option<&'a RtcSelectedSession>,
    pub fresh_status: bool,
    pub fresh_state: Option<RtcState>,
    pub error: Option<&'a str>,
}

/// Stateless picker renderer shared by native and browser-compatible UI builds.
#[derive(Default)]
pub struct RtcSessionPicker;

impl RtcSessionPicker {
    /// Render unverified local hints and an explicitly selected fresh observation.
    pub fn show(
        &mut self,
        ui: &mut Ui,
        view: RtcSessionPickerView<'_>,
    ) -> Option<RtcSessionPickerAction> {
        let RtcSessionPickerView {
            entries,
            refreshing,
            selecting_session,
            selected,
            fresh_status,
            fresh_state,
            error,
        } = view;
        let mut action = None;
        ui.heading("Sessions").on_hover_text(
            "Each attachment verifies the exact live session with a read-only status query.",
        );
        if ui
            .add_enabled(!refreshing, egui::Button::new("Refresh"))
            .clicked()
        {
            action = Some(RtcSessionPickerAction::Refresh);
        }
        if refreshing {
            ui.spinner();
        }
        if let Some(error) = error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }

        let mut label_counts = BTreeMap::<&str, usize>::new();
        for entry in entries {
            if let Some(record) = &entry.record {
                *label_counts.entry(&record.label).or_default() += 1;
            }
        }

        egui::ScrollArea::vertical()
            .max_height(300.0)
            .show(ui, |ui| {
                if entries.is_empty() && !refreshing {
                    ui.label("No running sessions found. Start an RTC service, then refresh.");
                }
                for (index, entry) in entries.iter().enumerate() {
                    match &entry.record {
                        Some(record) => {
                            let duplicate_label = label_counts
                                .get(record.label.as_str())
                                .copied()
                                .unwrap_or(0)
                                > 1;
                            ui.push_id(&record.session_id, |ui| {
                                ui.horizontal(|ui| {
                                    ui.vertical(|ui| {
                                        let title = if duplicate_label {
                                            format!("{} · {}", record.label, record.session_id)
                                        } else {
                                            record.label.clone()
                                        };
                                        ui.strong(title).on_hover_text(format!(
                                            "Session {}\nOwner PID {}\n{}",
                                            record.session_id, record.owner_pid, record.remote
                                        ));
                                    });
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            ui.label(verification_label(entry.verification));
                                            if entry.verification
                                                != RtcSessionVerification::Malformed
                                            {
                                                let pending = selecting_session
                                                    == Some(record.session_id.as_str());
                                                let enabled =
                                                    selecting_session.is_none() && action.is_none();
                                                let label =
                                                    if pending { "Checking…" } else { "Connect" };
                                                if ui
                                                    .add_enabled(enabled, egui::Button::new(label))
                                                    .clicked()
                                                {
                                                    action = Some(
                                                        RtcSessionPickerAction::VerifyAndSelect(
                                                            record.clone(),
                                                        ),
                                                    );
                                                }
                                            }
                                        },
                                    );
                                });
                                if !entry.detail.is_empty() {
                                    ui.small(entry.detail.chars().take(240).collect::<String>());
                                }
                            });
                        }
                        None => {
                            ui.push_id(("malformed", index), |ui| {
                                ui.horizontal(|ui| {
                                    let title = match entry.verification {
                                        RtcSessionVerification::Malformed => {
                                            "Malformed session hint"
                                        }
                                        RtcSessionVerification::Inaccessible => {
                                            "Manual locator inaccessible"
                                        }
                                        RtcSessionVerification::Replaced => "Session replaced",
                                        RtcSessionVerification::Unverified => {
                                            "Session record unavailable"
                                        }
                                        RtcSessionVerification::Verified => {
                                            "Verified session record unavailable"
                                        }
                                    };
                                    ui.strong(title);
                                    ui.label(verification_label(entry.verification));
                                });
                                if !entry.detail.is_empty() {
                                    ui.small(entry.detail.chars().take(240).collect::<String>());
                                }
                            });
                        }
                    }
                }
            });

        if let Some(selected) = selected {
            ui.separator();
            ui.strong(format!("Selected · {}", selected.record.label));
            ui.weak(if fresh_status {
                lifecycle_label(selected.lifecycle)
            } else {
                "Status unavailable"
            })
            .on_hover_text(format!(
                "Verified endpoint global ID {} · object serial {} · status token {}",
                selected.global_id, selected.object_serial, selected.query_token
            ));
            if fresh_status && let Some(state) = fresh_state {
                ui.label(state_label(state));
            }
        }
        action
    }
}

fn verification_label(verification: RtcSessionVerification) -> &'static str {
    match verification {
        RtcSessionVerification::Unverified => "Unverified",
        RtcSessionVerification::Verified => "Verified",
        RtcSessionVerification::Inaccessible => "Inaccessible",
        RtcSessionVerification::Replaced => "Replaced",
        RtcSessionVerification::Malformed => "Malformed",
    }
}

fn lifecycle_label(lifecycle: RtcSessionLifecycle) -> &'static str {
    match lifecycle {
        RtcSessionLifecycle::Fault => "fault",
        RtcSessionLifecycle::Offline => "offline",
        RtcSessionLifecycle::Configuring => "configuring",
        RtcSessionLifecycle::SessionReady => "ready",
        RtcSessionLifecycle::Running => "running",
    }
}

fn state_label(state: RtcState) -> &'static str {
    match state {
        RtcState::Offline => "offline",
        RtcState::Configuring => "configuring",
        RtcState::Ready => "ready",
        RtcState::Running => "running",
        RtcState::Fault => "fault",
    }
}

#[cfg(test)]
#[path = "rtc_session_picker/tests.rs"]
mod tests;
