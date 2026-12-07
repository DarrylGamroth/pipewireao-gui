//! Shared bounded request history for RTC Session and RTC Controls.

pub(super) use crate::rtc::request_history::{current, request};
use crate::rtc::{
    RtcLastOutcome, RtcRequest, RtcSnapshot,
    request_history::{
        RequestIdentity, command_target, issue_detail, operation_label, outcome_label,
        request_context, request_identity, request_values,
    },
};

pub(super) fn show_history(ui: &mut egui::Ui, snapshot: &RtcSnapshot) {
    egui::CollapsingHeader::new("Local request history")
        .default_open(true)
        .show(ui, |ui| {
            if snapshot.retired_outcomes > 0 {
                ui.label(format!(
                    "{} request outcomes not retained in history",
                    snapshot.retired_outcomes
                ));
            }
            let outcomes: Vec<_> = snapshot.history.iter().rev().collect();
            if outcomes.is_empty() {
                ui.weak("No local requests recorded.");
                return;
            }
            let selection_id = ui.make_persistent_id("rtc-history-selection");
            let mut selected = ui.data(|data| data.get_temp::<RequestIdentity>(selection_id));
            if !outcomes
                .iter()
                .any(|outcome| selected.as_ref() == Some(&request_identity(request(outcome))))
            {
                selected = None;
            }
            let mut table = HistoryTable {
                snapshot,
                outcomes,
                selected,
            };
            let width = ui.available_width();
            let height = (28.0 * (table.outcomes.len() + 1) as f32 + 14.0).min(240.0);
            ui.allocate_ui(egui::vec2(width, height), |ui| {
                egui_table::Table::new()
                    .id_salt("rtc-history")
                    .num_rows(table.outcomes.len() as u64)
                    .num_sticky_cols(1)
                    .columns(vec![
                        egui_table::Column::new(width * 0.16).range(100.0..=500.0),
                        egui_table::Column::new(width * 0.22).range(140.0..=800.0),
                        egui_table::Column::new(width * 0.4).range(200.0..=2000.0),
                        egui_table::Column::new(width * 0.22).range(170.0..=800.0),
                    ])
                    .headers(vec![egui_table::HeaderRow::new(28.0)])
                    .auto_size_mode(egui_table::AutoSizeMode::Always)
                    .show(ui, &mut table);
            });
            if let Some(selected) = &table.selected {
                ui.data_mut(|data| data.insert_temp(selection_id, selected.clone()));
            } else {
                ui.data_mut(|data| data.remove::<RequestIdentity>(selection_id));
            }
            if let Some(outcome) = table.outcomes.iter().find(|outcome| {
                table.selected.as_ref() == Some(&request_identity(request(outcome)))
            }) {
                ui.separator();
                ui.strong("Selected request");
                egui::ScrollArea::both()
                    .id_salt("rtc-history-request-details")
                    .max_height(200.0)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        if !current(request(outcome), snapshot) {
                            ui.weak("Earlier session or connection generation");
                        }
                        show_issue_details(ui, outcome);
                        show_request(ui, request(outcome));
                    });
            } else {
                ui.weak("Select a request to inspect its complete values and session identity.");
            }
        });
}

struct HistoryTable<'a> {
    snapshot: &'a RtcSnapshot,
    outcomes: Vec<&'a RtcLastOutcome>,
    selected: Option<RequestIdentity>,
}

impl egui_table::TableDelegate for HistoryTable<'_> {
    fn header_cell_ui(&mut self, ui: &mut egui::Ui, cell: &egui_table::HeaderCellInfo) {
        egui::Frame::new().inner_margin(4).show(ui, |ui| {
            ui.strong(["Request", "Operation", "Target", "Outcome"][cell.group_index]);
        });
    }

    fn row_ui(&mut self, ui: &mut egui::Ui, row_nr: u64) {
        let outcome = self.outcomes[row_nr as usize];
        let selected = self.selected.as_ref() == Some(&request_identity(request(outcome)));
        let fill = if selected {
            ui.visuals().selection.bg_fill
        } else if !row_nr.is_multiple_of(2) {
            ui.visuals().faint_bg_color
        } else {
            egui::Color32::TRANSPARENT
        };
        ui.painter().rect_filled(ui.max_rect(), 0.0, fill);
    }

    fn default_row_height(&self) -> f32 {
        28.0
    }

    fn cell_ui(&mut self, ui: &mut egui::Ui, cell: &egui_table::CellInfo) {
        let outcome = self.outcomes[cell.row_nr as usize];
        let issued = request(outcome);
        egui::Frame::new().inner_margin(4).show(ui, |ui| {
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
            match cell.col_nr {
                0 => {
                    let selected = self.selected.as_ref() == Some(&request_identity(issued));
                    let label = if current(issued, self.snapshot) {
                        issued.id.clone()
                    } else {
                        format!("{} · earlier", issued.id)
                    };
                    if ui
                        .selectable_label(selected, label)
                        .on_hover_text(format!(
                            "{}\nIssued session: {}\nConnection generation: {}{}",
                            issued.id,
                            issued.session_id.as_deref().unwrap_or("not observed"),
                            issued.generation,
                            if current(issued, self.snapshot) {
                                ""
                            } else {
                                "\nEarlier session or connection generation"
                            },
                        ))
                        .clicked()
                    {
                        self.selected = Some(request_identity(issued));
                    }
                }
                1 => {
                    ui.label(operation_label(&issued.command));
                }
                2 => {
                    let target = command_target(&issued.command);
                    ui.label(&target).on_hover_text(target);
                }
                3 => show_outcome(ui, outcome),
                _ => unreachable!("history has four columns"),
            }
        });
    }
}

pub(super) fn show_outcome(ui: &mut egui::Ui, outcome: &RtcLastOutcome) {
    let label = outcome_label(outcome);
    let response = match outcome {
        RtcLastOutcome::Accepted { .. } => ui.label(label),
        RtcLastOutcome::Rejected { .. } => ui.colored_label(ui.visuals().error_fg_color, label),
        RtcLastOutcome::Unknown { .. } => ui.colored_label(ui.visuals().warn_fg_color, label),
    };
    response.on_hover_text(issue_detail(outcome).unwrap_or_else(|| {
        "Outcome reported by the owner. Requested or submitted does not establish active adoption.".into()
    }));
}

pub(super) fn show_issue_details(ui: &mut egui::Ui, outcome: &RtcLastOutcome) {
    if let Some(detail) = issue_detail(outcome) {
        ui.label(detail);
    }
}

pub(super) fn show_request(ui: &mut egui::Ui, request: &RtcRequest) {
    ui.monospace(&request.id);
    ui.label(request_context(request));
    for value in request_values(&request.command) {
        if request.command.is_mutation() {
            ui.monospace(value);
        } else {
            ui.label(value);
        }
    }
}
