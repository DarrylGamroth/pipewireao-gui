//! Display data for local RTC request history.

use super::{RtcCommand, RtcLastOutcome, RtcOutcome, RtcRequest, RtcSnapshot};

/// Whether the request belongs to the currently selected connection.
pub fn current(request: &RtcRequest, snapshot: &RtcSnapshot) -> bool {
    snapshot.connected
        && request.generation == snapshot.generation
        && request.session_id.as_ref().map_or_else(
            // The first Status read establishes the model's observed session ID.
            || !request.command.is_mutation(),
            |issued| snapshot.session_id.as_ref() == Some(issued),
        )
}

/// Display label for the requested operation.
pub fn operation_label(command: &RtcCommand) -> &'static str {
    match command {
        RtcCommand::Status => "Status",
        RtcCommand::Groups => "Execution groups",
        RtcCommand::Properties { .. } => "Properties",
        RtcCommand::PropertyGeneration { .. } => "Property generation",
        RtcCommand::ParameterGeneration { .. } => "Parameter generation",
        RtcCommand::SessionStart => "Start",
        RtcCommand::SessionStop => "Stop",
        RtcCommand::Reset => "Reset",
        RtcCommand::StartGroup { .. } => "Start group",
        RtcCommand::StopGroup { .. } => "Stop group",
        RtcCommand::PropertiesSet { .. } => "Property update",
        RtcCommand::Parameter { .. } => "Parameter update",
    }
}

/// Graph, parameter, group, or session targeted by a request.
pub fn command_target(command: &RtcCommand) -> String {
    match command {
        RtcCommand::Properties { graph } | RtcCommand::PropertiesSet { graph, .. } => graph.clone(),
        RtcCommand::PropertyGeneration { graph, node }
        | RtcCommand::ParameterGeneration { graph, node } => format!("{graph} / {node}"),
        RtcCommand::Parameter {
            graph, parameter, ..
        } => format!("{graph} / {parameter}"),
        RtcCommand::StartGroup { group } | RtcCommand::StopGroup { group } => group.clone(),
        RtcCommand::Groups
        | RtcCommand::Status
        | RtcCommand::SessionStart
        | RtcCommand::SessionStop
        | RtcCommand::Reset => "Session".into(),
    }
}

/// Identity of a request across reconnects.
pub type RequestIdentity = (u64, Option<String>, String);

/// Identify a request using its issued generation, session, and ID.
pub fn request_identity(request: &RtcRequest) -> RequestIdentity {
    (
        request.generation,
        request.session_id.clone(),
        request.id.clone(),
    )
}

/// The request associated with an outcome.
pub fn request(outcome: &RtcLastOutcome) -> &RtcRequest {
    match outcome {
        RtcLastOutcome::Accepted { request, .. }
        | RtcLastOutcome::Rejected { request, .. }
        | RtcLastOutcome::Unknown { request, .. } => request,
    }
}

/// The observed outcome, keeping rejection and uncertainty distinct.
pub fn outcome_label(outcome: &RtcLastOutcome) -> &'static str {
    match outcome {
        RtcLastOutcome::Accepted { outcome, .. } => match outcome {
            RtcOutcome::Observed => "observed",
            RtcOutcome::Requested => "requested",
            RtcOutcome::Completed => "completed",
            RtcOutcome::Submitted => "submitted",
            RtcOutcome::Active => "active",
        },
        RtcLastOutcome::Rejected { rejection, .. }
            if matches!(
                rejection.field.as_str(),
                "control.before_send" | "bridge.before_send"
            ) =>
        {
            "Not submitted"
        }
        RtcLastOutcome::Rejected { accepted: true, .. } => "Accepted operation failed",
        RtcLastOutcome::Rejected { .. } => "Rejected by owner",
        RtcLastOutcome::Unknown { .. } => "Unknown outcome · not retried",
    }
}

/// Diagnostics from the same request as the outcome label.
pub fn issue_detail(outcome: &RtcLastOutcome) -> Option<std::borrow::Cow<'_, str>> {
    match outcome {
        RtcLastOutcome::Accepted { .. } => None,
        RtcLastOutcome::Rejected { rejection, .. } => {
            Some(format!("{}: {}", rejection.field, rejection.message).into())
        }
        RtcLastOutcome::Unknown { detail, .. } => Some(detail.as_str().into()),
    }
}

/// Session identity and connection generation at the time of submission.
pub fn request_context(request: &RtcRequest) -> String {
    format!(
        "Issued session: {} · generation {}",
        request.session_id.as_deref().unwrap_or("not observed"),
        request.generation
    )
}

/// Target and submitted values for the selected request.
pub fn request_values(command: &RtcCommand) -> Vec<String> {
    match command {
        RtcCommand::PropertiesSet { graph, values } => std::iter::once(graph.clone())
            .chain(values.iter().map(|(property, value)| {
                format!("{property}: {} ({})", value.value_text(), value.type_name())
            }))
            .collect(),
        RtcCommand::Parameter {
            graph,
            parameter,
            dimensions,
            schema,
            path,
            ..
        } => vec![
            format!("{graph} / {parameter}"),
            format!("F32_LE {dimensions:?} · {schema}"),
            path.clone(),
        ],
        command => vec![command_target(command)],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_status_read_is_current_until_the_connection_is_retired() {
        let mut request = RtcRequest {
            id: "gui-1-1".into(),
            generation: 1,
            session_id: None,
            command: RtcCommand::Status,
        };
        let mut snapshot = RtcSnapshot {
            connected: true,
            generation: 1,
            session_id: Some("observed-owner".into()),
            ..RtcSnapshot::default()
        };
        assert!(current(&request, &snapshot));
        snapshot.connected = false;
        assert!(!current(&request, &snapshot));
        snapshot.connected = true;
        request.session_id = Some("other-owner".into());
        assert!(!current(&request, &snapshot));
        request.session_id = snapshot.session_id.clone();
        assert!(current(&request, &snapshot));
        snapshot.generation += 1;
        assert!(!current(&request, &snapshot));
    }
}
