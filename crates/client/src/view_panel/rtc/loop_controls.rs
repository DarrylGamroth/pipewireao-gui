//! Presentation of declared correction-loop bindings.

use super::{CorrectionLoopBinding, RtcPanel, RtcPanelAction, RtcSnapshot, observed_loop};
use crate::rtc::{RtcLastOutcome, RtcRequest, request_matches};

impl RtcPanel {
    pub(crate) fn show_correction_loops(
        &mut self,
        ui: &mut egui::Ui,
        snapshot: &RtcSnapshot,
        actions: &mut Vec<RtcPanelAction>,
    ) {
        if self.loops.bindings().is_empty() {
            return;
        }
        ui.separator();
        ui.strong("Loop controls");
        let width = ui.available_width();
        // Reserve the actual button text, padding, inter-button gap and cell margins.
        // Sizes stay independent of the observed state and recovery detail.
        let button_width = |label| {
            egui::WidgetText::from(label)
                .into_galley(
                    ui,
                    Some(egui::TextWrapMode::Extend),
                    f32::INFINITY,
                    egui::TextStyle::Body,
                )
                .size()
                .x
                + 2.0 * ui.spacing().button_padding.x
        };
        let reset_width = button_width("Reset loops");
        let primary_width = ["Open", "Close", "Release hold", "Reconcile"]
            .into_iter()
            .map(button_width)
            .fold(0.0_f32, f32::max)
            .ceil();
        let actions_width =
            (primary_width + reset_width + ui.spacing().item_spacing.x + 8.0).ceil();
        let flexible = width - actions_width;
        let loop_width = (flexible * 0.3).max(80.0);
        let widths = [
            loop_width,
            (flexible - loop_width).max(100.0),
            actions_width,
        ];
        let row_height = (ui.text_style_height(&egui::TextStyle::Body)
            + 2.0 * ui.spacing().button_padding.y)
            .max(ui.spacing().interact_size.y)
            .ceil()
            .max(24.0)
            + 8.0;
        let height = row_height * (self.loops.bindings().len() + 1) as f32 + 14.0;
        // Table::id_salt scopes table state, but its internal ScrollArea needs a UI scope.
        ui.push_id("rtc-loop-controls", |ui| {
            ui.allocate_ui(egui::vec2(width, height), |ui| {
                egui_table::Table::new()
                    .id_salt("rtc-loop-controls")
                    .num_rows(self.loops.bindings().len() as u64)
                    .columns(
                        widths.map(|width| egui_table::Column::new(width).range(width..=width)),
                    )
                    .headers([egui_table::HeaderRow::new(row_height)])
                    .show(
                        ui,
                        &mut LoopTable {
                            panel: self,
                            snapshot,
                            actions,
                            primary_width,
                            row_height,
                        },
                    );
            });
        });
    }

    pub(super) fn loop_request_matches(
        &self,
        snapshot: &RtcSnapshot,
        request: &RtcRequest,
    ) -> bool {
        self.loops.session_matches
            && self
                .loops
                .bindings()
                .iter()
                .any(|binding| request_matches(binding, snapshot, request))
    }
}

struct LoopTable<'a> {
    panel: &'a mut RtcPanel,
    snapshot: &'a RtcSnapshot,
    actions: &'a mut Vec<RtcPanelAction>,
    primary_width: f32,
    row_height: f32,
}

impl egui_table::TableDelegate for LoopTable<'_> {
    fn header_cell_ui(&mut self, ui: &mut egui::Ui, cell: &egui_table::HeaderCellInfo) {
        egui::Frame::new().inner_margin(4).show(ui, |ui| {
            ui.strong(["Loop", "State", "Actions"][cell.group_index]);
        });
    }

    fn default_row_height(&self) -> f32 {
        self.row_height
    }

    fn row_ui(&mut self, ui: &mut egui::Ui, row_nr: u64) {
        if !row_nr.is_multiple_of(2) {
            ui.painter()
                .rect_filled(ui.max_rect(), 0.0, ui.visuals().faint_bg_color);
        }
    }

    fn cell_ui(&mut self, ui: &mut egui::Ui, cell: &egui_table::CellInfo) {
        let binding = self.panel.loops.bindings()[cell.row_nr as usize].clone();
        egui::Frame::new().inner_margin(4).show(ui, |ui| {
            ui.push_id(&binding.id, |ui| match cell.col_nr {
                0 => {
                    ui.add(egui::Label::new(&binding.title).truncate())
                        .on_hover_text(format!("{} / {}", binding.graph, binding.property));
                }
                1 => {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        self.state(ui, &binding);
                    });
                }
                2 => self.actions(ui, &binding),
                _ => unreachable!(),
            });
        });
    }
}

impl LoopTable<'_> {
    fn state(&self, ui: &mut egui::Ui, binding: &CorrectionLoopBinding) {
        ui.label(
            match observed_loop(binding, self.snapshot, self.panel.loops.session_matches) {
                Some(true) => "Closed",
                Some(false) => "Open",
                None => "Unknown",
            },
        );
        if let Some(request) = &self.snapshot.pending
            && self.panel.loops.session_matches
            && request_matches(binding, self.snapshot, request)
        {
            ui.label("·");
            ui.add(egui::Label::new("Update in flight").truncate())
                .on_hover_text(format!("Request {}", request.id));
            return;
        }
        let last = self.snapshot.history.iter().rev().find(|last| match last {
            RtcLastOutcome::Accepted { request, .. }
            | RtcLastOutcome::Rejected { request, .. }
            | RtcLastOutcome::Unknown { request, .. } => {
                self.panel.loops.session_matches && request_matches(binding, self.snapshot, request)
            }
        });
        // Only the exact pre-intent outcome retired by explicit reconciliation
        // is superseded. Later loop failures remain current and visible.
        match last.filter(|last| {
            let request = match last {
                RtcLastOutcome::Accepted { request, .. }
                | RtcLastOutcome::Rejected { request, .. }
                | RtcLastOutcome::Unknown { request, .. } => request,
            };
            !self
                .panel
                .loops
                .supersedes_request(&binding.id, &request.id)
        }) {
            Some(RtcLastOutcome::Rejected {
                accepted,
                rejection,
                ..
            }) => {
                let label = if rejection.field == "control.before_send" {
                    "Update not submitted"
                } else if *accepted {
                    "Accepted update failed"
                } else {
                    "Update rejected"
                };
                ui.label("·");
                ui.add(
                    egui::Label::new(egui::RichText::new(label).color(ui.visuals().error_fg_color))
                        .truncate(),
                )
                .on_hover_text(format!("{}: {}", rejection.field, rejection.message));
                return;
            }
            Some(RtcLastOutcome::Unknown { detail, .. }) => {
                ui.label("·");
                ui.add(
                    egui::Label::new(
                        egui::RichText::new("Unknown update outcome")
                            .color(ui.visuals().warn_fg_color),
                    )
                    .truncate(),
                )
                .on_hover_text(format!("{detail}\nNot retried."));
                return;
            }
            _ => {}
        }
        if let Some(controls) = &self.panel.remote_loops {
            if let Some(control) = controls.iter().find(|control| control.id == binding.id)
                && !control.detail.is_empty()
            {
                ui.label("·");
                ui.add(egui::Label::new(&control.detail).truncate());
            }
            return;
        }
        if !self.panel.loops.lifecycle_controls_disabled
            && let Some(now) = self.panel.loops.now_ns
            && self.panel.loops.recovery_advertised(&binding.id)
            && let Some((label, detail)) = self.panel.loops.recovery_label(&binding.id, now)
        {
            ui.label("·");
            ui.add(egui::Label::new(label).truncate())
                .on_hover_text(detail);
        }
    }

    fn actions(&mut self, ui: &mut egui::Ui, binding: &CorrectionLoopBinding) {
        if let Some(controls) = &self.panel.remote_loops {
            let choices = controls
                .iter()
                .find(|control| control.id == binding.id)
                .map_or_else(Vec::new, |control| control.choices.clone());
            ui.horizontal(|ui| {
                for choice in choices {
                    let response = ui.add_enabled(
                        self.panel.controls_available(self.snapshot),
                        egui::Button::new(&choice.label),
                    );
                    if response.clicked()
                        && !response.double_clicked()
                        && !response.triple_clicked()
                        && let Some(session_id) = &self.snapshot.session_id
                    {
                        let action = RtcPanelAction::RemoteLoop {
                            loop_id: binding.id.clone(),
                            choice,
                            generation: self.snapshot.generation,
                            session_id: session_id.clone(),
                        };
                        self.panel.issue_action(self.snapshot, action, self.actions);
                    }
                }
            });
            return;
        }
        let primary_width = self.primary_width;
        let panel = &mut self.panel;
        let snapshot = self.snapshot;
        let observed = observed_loop(binding, snapshot, panel.loops.session_matches);
        ui.horizontal(|ui| {
            let set_loop = |closed| RtcPanelAction::SetCorrectionLoop {
                binding: binding.clone(),
                closed,
                generation: snapshot.generation,
                session_id: snapshot
                    .session_id
                    .clone()
                    .expect("verified loop observation"),
            };
            let release = if observed == Some(false) {
                panel.recovery_action(binding, snapshot, true)
            } else {
                None
            };
            let (label, help, primary) = if observed == Some(true) {
                (
                    "Open",
                    "Hold correction and controller state.",
                    Some(set_loop(false)),
                )
            } else if let Some(action) = release {
                (
                    "Release hold",
                    "Release the reference hold for manual edits; leave the loop open.",
                    Some(action),
                )
            } else if let Some(action) = (observed == Some(false))
                .then(|| panel.reconciliation_action(binding, snapshot))
                .flatten()
            {
                (
                    "Reconcile",
                    "Read and qualify this existing held reference; leave the loop open.",
                    Some(action),
                )
            } else {
                (
                    "Close",
                    "Resume correction after owner readiness checks.",
                    (observed == Some(false)
                        && panel
                            .loops
                            .validate_correction_close(binding, snapshot, panel.loops.now_ns)
                            .is_ok())
                    .then(|| set_loop(true)),
                )
            };
            let response = ui
                .add_enabled(
                    primary.is_some()
                        && snapshot.state == Some(crate::rtc::RtcState::Running)
                        && !panel.loops.updates_pending
                        && panel.controls_available(snapshot),
                    egui::Button::new(label).min_size(egui::vec2(primary_width, 0.0)),
                )
                .on_hover_text(help)
                .on_disabled_hover_text(
                    "Requires a running RTC and fresh owner or recovery evidence.",
                );
            // One multi-click gesture must not activate the next state after adoption.
            if response.clicked()
                && !response.double_clicked()
                && !response.triple_clicked()
                && let Some(action) = primary
            {
                panel.issue_action(snapshot, action, self.actions);
            }
            if !panel.loops.lifecycle_controls_disabled
                && panel.loops.now_ns.is_some()
                && panel
                    .loops
                    .recovery_advertised(&binding.id)
            {
                let Some(label) = panel.loops.recovery_reset_label(binding) else {
                    return;
                };
                let restore = panel.recovery_action(binding, snapshot, false);
                if ui
                    .add_enabled(
                        restore.is_some() && panel.controls_available(snapshot),
                        egui::Button::new(label),
                    )
                    .on_hover_text(if label == "Reset loops" {
                        "Open the coupled loops and clear accumulated correction. Preserve flats and offsets."
                    } else {
                        "Open loop, clear accumulated correction, preserve flats and offsets."
                    })
                    .on_disabled_hover_text("Requires a verified owner with no pending recovery.")
                    .clicked()
                    && let Some(action) = restore
                {
                    panel.issue_action(snapshot, action, self.actions);
                }
            }
        });
    }
}
