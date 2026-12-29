use super::super::rtc_history::{current, request, show_issue_details, show_outcome, show_request};
use crate::rtc::{RtcCommand, RtcLastOutcome, RtcSnapshot};

pub(super) fn show_summary(ui: &mut egui::Ui, snapshot: &RtcSnapshot) {
    ui.horizontal_wrapped(|ui| {
        ui.strong(if snapshot.connected {
            "Connected"
        } else {
            "Disconnected"
        });
        if snapshot.connected && !snapshot.fresh_status {
            ui.colored_label(
                ui.visuals().warn_fg_color,
                "Status stale · Refresh required",
            )
            .on_hover_text("Fresh session status is required before Review or submission.");
        }
    });
}

pub(super) fn show_activity(ui: &mut egui::Ui, snapshot: &RtcSnapshot) {
    // Routine observations must not move editable rows on every refresh.
    if let Some(request) = &snapshot.pending
        && request.command.is_mutation()
    {
        ui.label("Request in flight")
            .on_hover_text(format!("Request {}", request.id));
    }
    if let Some(outcome) = snapshot.history.iter().rev().find(|outcome| {
        matches!(
            request(outcome).command,
            RtcCommand::PropertiesSet { .. } | RtcCommand::Parameter { .. }
        )
    }) {
        if !current(request(outcome), snapshot) {
            ui.weak("Retained from earlier session or connection");
        }
        if let RtcLastOutcome::Rejected { rejection, .. } = outcome {
            ui.horizontal_wrapped(|ui| {
                show_outcome(ui, outcome);
                ui.label(&rejection.message);
            });
        } else {
            show_outcome(ui, outcome);
        }
    }
    if let Some(outcome @ (RtcLastOutcome::Rejected { .. } | RtcLastOutcome::Unknown { .. })) =
        &snapshot.last
        && !request(outcome).command.is_mutation()
    {
        show_outcome(ui, outcome);
    }
}

pub(super) fn show_generations(ui: &mut egui::Ui, snapshot: &RtcSnapshot) {
    if snapshot.property_generations.is_empty() && snapshot.parameter_generations.is_empty() {
        return;
    }
    egui::CollapsingHeader::new("Update status")
        .default_open(false)
        .show(ui, |ui| {
            ui.weak("Requested is the update accepted by the RTC; Active is the update currently in use. Reading back a scalar value alone does not confirm that it is active.");
            if !snapshot.connected || !snapshot.fresh_status {
                ui.weak("Retained observations · session status unavailable");
            }
            for (kind, generations) in [
                ("Properties", &snapshot.property_generations),
                ("Parameter", &snapshot.parameter_generations),
            ] {
                for ((graph, node), generation) in generations {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(format!("{graph} / {node} · {kind}"));
                        ui.label(format!("Requested {}", generation.requested));
                        ui.label(generation.active.map_or_else(
                            || "Active unavailable".into(),
                            |active| format!("Active {active}"),
                        ));
                        if snapshot.connected && snapshot.fresh_status {
                            ui.weak(if generation.active == Some(generation.requested) {
                                "Adoption observed"
                            } else {
                                "Awaiting active adoption"
                            });
                        }
                    });
                }
            }
        });
}

pub(super) fn matches_target(
    command: &RtcCommand,
    graph: &str,
    member: &str,
    parameter: bool,
) -> bool {
    match command {
        RtcCommand::PropertiesSet {
            graph: target,
            values,
            ..
        } if !parameter => target == graph.trim() && values.contains_key(member.trim()),
        RtcCommand::Parameter {
            graph: target,
            parameter: name,
            ..
        } if parameter => target == graph.trim() && name == member.trim(),
        _ => false,
    }
}

pub(super) fn target_outcome<'a>(
    snapshot: &'a RtcSnapshot,
    graph: &str,
    member: &str,
    parameter: bool,
) -> Option<&'a RtcLastOutcome> {
    snapshot.history.iter().rev().find(|outcome| {
        let request = request(outcome);
        matches_target(&request.command, graph, member, parameter)
    })
}

pub(crate) fn show_target_request(
    ui: &mut egui::Ui,
    snapshot: &RtcSnapshot,
    graph: &str,
    member: &str,
    parameter: bool,
) {
    if let Some(request) = &snapshot.pending
        && current(request, snapshot)
        && matches_target(&request.command, graph, member, parameter)
    {
        ui.label("Update in flight")
            .on_hover_text(format!("Request {}", request.id));
    } else if let Some(outcome) = target_outcome(snapshot, graph, member, parameter) {
        if !current(request(outcome), snapshot) {
            ui.weak("Retained from earlier session or connection");
        }
        show_outcome(ui, outcome);
        egui::CollapsingHeader::new("Request details")
            .id_salt(("rtc-target-request", graph, member, parameter))
            .show(ui, |ui| {
                show_issue_details(ui, outcome);
                show_request(ui, request(outcome));
            });
    }
}

#[cfg(test)]
mod tests;
