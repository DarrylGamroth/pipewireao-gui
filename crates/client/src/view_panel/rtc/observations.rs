use crate::{
    client::{ClientSnapshot, ConnectionStatus},
    rtc::{
        RtcCommand, RtcLastOutcome, RtcOutcome, RtcRequest, RtcResult, RtcSelectedSession,
        RtcSnapshot, RtcState,
    },
};

/// Render the same owner and observation status in either frontend.
pub fn show_connection_status(
    ui: &mut egui::Ui,
    rtc: &RtcSnapshot,
    selected: Option<&RtcSelectedSession>,
    observation: &ClientSnapshot,
    verifying: bool,
) {
    let status = if verifying {
        "Verifying…"
    } else if !rtc.connected {
        "Disconnected"
    } else if rtc.fresh_status {
        rtc.state.map_or("State unknown", state_label)
    } else if rtc
        .pending
        .as_ref()
        .is_some_and(|request| request.command == RtcCommand::Status)
    {
        "Querying status…"
    } else {
        "Status unavailable"
    };
    ui.weak("RTC");
    let status = egui::RichText::new(status);
    let status =
        if !verifying && rtc.connected && rtc.fresh_status && rtc.state == Some(RtcState::Fault) {
            status.color(ui.visuals().error_fg_color)
        } else {
            status
        };
    ui.add(egui::Label::new(status).truncate())
        .on_hover_text(format!(
            "Last observed RTC session: {}\nConnection generation: {}",
            rtc.session_id.as_deref().unwrap_or("unknown"),
            rtc.generation,
        ));
    if let Some(selected) = selected {
        ui.add(egui::Label::new(egui::RichText::new(&selected.record.label).weak()).truncate())
            .on_hover_text(format!(
                "{}\n{}",
                selected.record.label, selected.record.session_id
            ));
    }
    ui.separator();
    ui.weak("PipeWire");
    let status = match observation.connection_status {
        ConnectionStatus::Disconnected => "Disconnected".to_owned(),
        ConnectionStatus::Connecting => "Connecting…".to_owned(),
        ConnectionStatus::Connected => {
            let count = observation.nodes.len();
            format!("{count} {}", if count == 1 { "node" } else { "nodes" })
        }
    };
    ui.add(egui::Label::new(status).truncate())
        .on_hover_text("PipeWire observation is independent of RTC lifecycle.");
}

pub(super) fn show_summary(ui: &mut egui::Ui, snapshot: &RtcSnapshot) {
    ui.horizontal_wrapped(|ui| {
        if snapshot.connected && snapshot.fresh_status {
            ui.strong(snapshot.state.map(state_label).unwrap_or("State unknown"))
                .on_hover_text("Lifecycle reported by the RTC owner. PipeWire node and link state do not establish RTC lifecycle.");
            ui.label("Connected");
        } else if snapshot.connected {
            ui.colored_label(ui.visuals().warn_fg_color, "Status stale · Refresh required")
                .on_hover_text("Retained observations do not establish the current RTC lifecycle. Controls are disabled.");
        } else {
            ui.strong("Disconnected").on_hover_text("No RTC control endpoint selected. The RTC may still be running.");
        }
    });
}

pub(super) fn show_activity(
    ui: &mut egui::Ui,
    snapshot: &RtcSnapshot,
    include: impl Fn(&RtcRequest) -> bool,
) {
    if let Some(request) = &snapshot.pending
        && request.command.is_mutation()
        && include(request)
    {
        ui.label(format!("{} · in flight", command_label(&request.command)))
            .on_hover_text(format!("Request {}", request.id));
    }
    if let Some(last) = snapshot.history.iter().rev().find(|last| match last {
        RtcLastOutcome::Accepted { request, .. }
        | RtcLastOutcome::Rejected { request, .. }
        | RtcLastOutcome::Unknown { request, .. } => request.command.is_mutation(),
    }) {
        let request = match last {
            RtcLastOutcome::Accepted { request, .. }
            | RtcLastOutcome::Rejected { request, .. }
            | RtcLastOutcome::Unknown { request, .. } => request,
        };
        // Filter after selecting the latest mutation: never resurrect an older error.
        if include(request)
            && !matches!(last, RtcLastOutcome::Accepted { request, .. }
                if matches!(request.command, RtcCommand::PropertiesSet { .. } | RtcCommand::Parameter { .. }))
        {
            show_outcome(ui, snapshot, last);
        }
    }
    if let Some(last @ (RtcLastOutcome::Rejected { .. } | RtcLastOutcome::Unknown { .. })) =
        &snapshot.last
    {
        let request = match last {
            RtcLastOutcome::Rejected { request, .. } | RtcLastOutcome::Unknown { request, .. } => {
                request
            }
            _ => unreachable!(),
        };
        if !request.command.is_mutation() {
            show_outcome(ui, snapshot, last);
        }
    }
}

pub(super) fn show(ui: &mut egui::Ui, snapshot: &RtcSnapshot) {
    let mut rows = vec![(
        "Session",
        snapshot
            .session_id
            .as_deref()
            .unwrap_or("Not observed")
            .to_owned(),
    )];
    if let Some(RtcResult::Status {
        owned_nodes,
        owned_links,
        discarded_buffers,
        ..
    }) = &snapshot.status
    {
        rows.extend([
            ("Owned nodes", owned_nodes.to_string()),
            ("Owned links", owned_links.to_string()),
            ("Discarded buffers", discarded_buffers.to_string()),
        ]);
    }
    let height = 28.0 * (rows.len() + 1) as f32 + 14.0;
    let width = ui.available_width();
    ui.allocate_ui(egui::vec2(width, height), |ui| {
        egui_table::Table::new()
            .id_salt("rtc-session-status")
            .num_rows(rows.len() as u64)
            .columns(vec![
                egui_table::Column::new(width * 0.3).range(150.0..=500.0),
                egui_table::Column::new(width * 0.7).range(180.0..=2000.0),
            ])
            .headers([egui_table::HeaderRow::new(28.0)])
            .auto_size_mode(egui_table::AutoSizeMode::Always)
            .show(ui, &mut StatusTable { rows });
    });
}

struct StatusTable {
    rows: Vec<(&'static str, String)>,
}

impl egui_table::TableDelegate for StatusTable {
    fn header_cell_ui(&mut self, ui: &mut egui::Ui, cell: &egui_table::HeaderCellInfo) {
        egui::Frame::new().inner_margin(4).show(ui, |ui| {
            ui.strong(["Status", "Value"][cell.group_index]);
        });
    }

    fn default_row_height(&self) -> f32 {
        28.0
    }

    fn row_ui(&mut self, ui: &mut egui::Ui, row_nr: u64) {
        if !row_nr.is_multiple_of(2) {
            ui.painter()
                .rect_filled(ui.max_rect(), 0.0, ui.visuals().faint_bg_color);
        }
    }

    fn cell_ui(&mut self, ui: &mut egui::Ui, cell: &egui_table::CellInfo) {
        let (name, value) = &self.rows[cell.row_nr as usize];
        egui::Frame::new().inner_margin(4).show(ui, |ui| {
            let text = if cell.col_nr == 0 {
                *name
            } else {
                value.as_str()
            };
            ui.add(egui::Label::new(text).truncate())
                .on_hover_text(text);
        });
    }
}

fn show_outcome(ui: &mut egui::Ui, snapshot: &RtcSnapshot, last: &RtcLastOutcome) {
    let issued = match last {
        RtcLastOutcome::Accepted { request, .. }
        | RtcLastOutcome::Rejected { request, .. }
        | RtcLastOutcome::Unknown { request, .. } => request,
    };
    let session_mismatch = match (&issued.session_id, &snapshot.session_id) {
        (Some(issued), Some(current)) => issued != current,
        _ => false,
    };
    if session_mismatch || issued.generation != snapshot.generation {
        ui.weak("Retained from earlier session or connection");
    }
    match last {
        RtcLastOutcome::Accepted {
            request, outcome, ..
        } => {
            let command = match &request.command {
                RtcCommand::PropertiesSet { .. } | RtcCommand::Parameter { .. } => "Update".into(),
                RtcCommand::StartGroup { .. } => "Start group".into(),
                RtcCommand::StopGroup { .. } => "Stop group".into(),
                command => command_label(command),
            };
            ui.label(format!("{} · {}", command, outcome_label(*outcome)))
                .on_hover_text(format!(
                    "{} · {}\nReported by the owner; requested or submitted does not establish active adoption.",
                    command_label(&request.command), outcome_label(*outcome),
                ));
        }
        RtcLastOutcome::Rejected {
            accepted,
            request,
            rejection,
        } => {
            ui.colored_label(
                ui.visuals().error_fg_color,
                format!(
                    "{} · {}",
                    command_label(&request.command),
                    if rejection.field == "control.before_send" {
                        "not submitted"
                    } else if *accepted {
                        "accepted operation failed"
                    } else {
                        "rejected"
                    }
                ),
            )
            .on_hover_text(format!("{}: {}", rejection.field, rejection.message));
        }
        RtcLastOutcome::Unknown { request, detail } => {
            ui.colored_label(
                ui.visuals().warn_fg_color,
                format!(
                    "{} · unknown outcome · not retried",
                    command_label(&request.command)
                ),
            )
            .on_hover_text(detail);
        }
    }
}

fn state_label(state: RtcState) -> &'static str {
    match state {
        RtcState::Offline => "OFFLINE",
        RtcState::Configuring => "CONFIGURING",
        RtcState::Ready => "READY",
        RtcState::Running => "RUNNING",
        RtcState::Fault => "FAULT",
    }
}

fn outcome_label(outcome: RtcOutcome) -> &'static str {
    match outcome {
        RtcOutcome::Observed => "observed",
        RtcOutcome::Requested => "requested",
        RtcOutcome::Completed => "completed",
        RtcOutcome::Submitted => "submitted",
        RtcOutcome::Active => "active",
    }
}

fn command_label(command: &RtcCommand) -> String {
    match command {
        RtcCommand::Status => "Status".into(),
        RtcCommand::Groups => "Execution groups".into(),
        RtcCommand::Properties { graph } => format!("Properties · {graph}"),
        RtcCommand::PropertyGeneration { graph, node } => {
            format!("Property generation · {graph} · {node}")
        }
        RtcCommand::ParameterGeneration { graph, node } => {
            format!("Parameter generation · {graph} · {node}")
        }
        RtcCommand::SessionStart => "Start".into(),
        RtcCommand::SessionStop => "Stop".into(),
        RtcCommand::Reset => "Reset".into(),
        RtcCommand::StartGroup { group } => format!("Start group · {group}"),
        RtcCommand::StopGroup { group } => format!("Stop group · {group}"),
        RtcCommand::PropertiesSet { graph, values } => format!(
            "Property update · {graph} · {}",
            values.keys().cloned().collect::<Vec<_>>().join(", ")
        ),
        RtcCommand::Parameter {
            graph, parameter, ..
        } => format!("Parameter update · {graph} · {parameter}"),
    }
}
