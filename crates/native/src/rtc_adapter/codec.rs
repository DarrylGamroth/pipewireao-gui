//! Retired JSON/argv grammar fixtures, compiled only for compatibility tests.
//! The selected adapter uses the public owner's typed native client.

use pipewireao_gui::rtc::{
    RtcCommand, RtcGeneration, RtcGroupState, RtcOutcome, RtcRejection, RtcReply, RtcRequest,
    RtcResult, RtcScalar, RtcState,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;

const MAX_REQUEST_BYTES: usize = 16 * 1024;
const MAX_ARGUMENTS: usize = 128;
const MAX_PARAMETER_BYTES: u64 = 512 * 1024 * 1024;

pub(super) fn encode(request: &RtcRequest) -> Result<Vec<u8>, String> {
    if request.id.is_empty() || request.id.len() > 128 {
        return Err("RTC request ID must contain 1 to 128 UTF-8 bytes".into());
    }
    let argv = arguments(&request.command)?;
    if argv.len() > MAX_ARGUMENTS {
        return Err("RTC command exceeds 128 fields".into());
    }
    let mut bytes = serde_json::to_vec(&json!({"version": 1, "id":request.id,"argv":argv}))
        .map_err(|error| format!("RTC request encoding failed: {error}"))?;
    bytes.push(b'\n');
    if bytes.len() > MAX_REQUEST_BYTES {
        return Err("RTC request exceeds 16 KiB".into());
    }
    Ok(bytes)
}

fn arguments(command: &RtcCommand) -> Result<Vec<String>, String> {
    match command {
        RtcCommand::Properties { graph } | RtcCommand::PropertiesSet { graph, .. } => {
            required(graph, "graph")?
        }
        RtcCommand::PropertyGeneration { graph, node }
        | RtcCommand::ParameterGeneration { graph, node } => {
            required(graph, "graph")?;
            required(node, "node")?;
        }
        RtcCommand::Parameter {
            graph,
            parameter,
            schema,
            path,
            ..
        } => {
            required(graph, "graph")?;
            required(parameter, "parameter")?;
            required(schema, "schema")?;
            required(path, "path")?;
            if !std::path::Path::new(path).is_absolute() {
                return Err("RTC parameter file path must be absolute".into());
            }
        }
        RtcCommand::StartGroup { group } | RtcCommand::StopGroup { group } => {
            required(group, "group")?
        }
        _ => {}
    }
    let argv = match command {
        RtcCommand::Status => vec!["status".into()],
        RtcCommand::Groups => vec!["groups".into()],
        RtcCommand::Properties { graph } => vec!["properties".into(), graph.clone()],
        RtcCommand::PropertyGeneration { graph, node } => {
            vec!["property-generation".into(), graph.clone(), node.clone()]
        }
        RtcCommand::ParameterGeneration { graph, node } => {
            vec!["parameter-generation".into(), graph.clone(), node.clone()]
        }
        RtcCommand::SessionStart => vec!["session-start".into()],
        RtcCommand::SessionStop => vec!["session-stop".into()],
        RtcCommand::StartGroup { group } => vec!["start".into(), group.clone()],
        RtcCommand::StopGroup { group } => vec!["stop".into(), group.clone()],
        RtcCommand::Reset => vec!["reset".into()],
        RtcCommand::PropertiesSet { guard: Some(_), .. } => {
            return Err("Guarded Close requires the native session".into());
        }
        RtcCommand::PropertiesSet {
            graph,
            values,
            guard: None,
        } => {
            if values.is_empty() {
                return Err("RTC property transaction is empty".into());
            }
            let mut fields = vec!["properties-set".into(), graph.clone()];
            for (name, value) in values {
                required(name, "property")?;
                if matches!(value, RtcScalar::Float(value) if !value.is_finite())
                    || matches!(value, RtcScalar::Double(value) if !value.is_finite())
                {
                    return Err("RTC scalar value must be finite".into());
                }
                fields.extend([name.clone(), value.type_name().into(), value.value_text()]);
            }
            fields
        }
        RtcCommand::Parameter {
            graph,
            parameter,
            element_type,
            dimensions,
            schema,
            path,
        } => {
            if element_type != "F32_LE" {
                return Err("RTC runtime ndarray parameter requires F32_LE".into());
            }
            if dimensions.is_empty() || dimensions.contains(&0) {
                return Err("RTC parameter dimensions must be nonzero".into());
            }
            let bytes = dimensions
                .iter()
                .try_fold(4_u64, |size, dim| size.checked_mul(u64::from(*dim)))
                .ok_or("RTC parameter dimensions overflow")?;
            if bytes > MAX_PARAMETER_BYTES {
                return Err("RTC parameter exceeds 512 MiB".into());
            }
            vec![
                "parameter".into(),
                graph.clone(),
                parameter.clone(),
                element_type.clone(),
                dimensions
                    .iter()
                    .map(u32::to_string)
                    .collect::<Vec<_>>()
                    .join("x"),
                schema.clone(),
                path.clone(),
            ]
        }
    };
    Ok(argv)
}

fn required(value: &str, field: &str) -> Result<(), String> {
    if value.is_empty() {
        Err(format!("RTC {field} must not be empty"))
    } else {
        Ok(())
    }
}

pub(super) fn decode(request: &RtcRequest, bytes: &[u8]) -> Result<RtcReply, String> {
    let root: Value = serde_json::from_slice(bytes)
        .map_err(|error| format!("malformed RTC reply; outcome unknown: {error}"))?;
    if number(field(&root, "version")?)? != 1 || string(field(&root, "id")?)? != request.id {
        return Err("RTC reply version or request identity mismatch; outcome unknown".into());
    }
    let session_id = match field(&root, "session_id")? {
        Value::Null => None,
        value => Some(string(value)?.to_owned()),
    };
    if session_id.as_ref().is_some_and(String::is_empty) {
        return Err("RTC reply has empty session identity; outcome unknown".into());
    }
    let state = match field(&root, "state")? {
        Value::Null => None,
        value => Some(state(string(value)?)?),
    };
    let ok = field(&root, "ok")?
        .as_bool()
        .ok_or("RTC reply has invalid success flag; outcome unknown")?;
    let response = if ok {
        let result = field(&root, "result")?;
        let outcome = outcome(string(field(result, "outcome")?)?)?;
        let value = parse_result(&request.command, outcome, result)?;
        if !field(&root, "error")?.is_null() {
            return Err("RTC success reply contains an error; outcome unknown".into());
        }
        Ok((outcome, value))
    } else {
        let error = field(&root, "error")?;
        let rejection = RtcRejection {
            field: string(field(error, "field")?)?.into(),
            message: string(field(error, "message")?)?.into(),
        };
        if [
            "control.outcome",
            "service.shutdown",
            "protocol.response",
            "protocol.reply",
        ]
        .contains(&rejection.field.as_str())
        {
            return Err(format!(
                "RTC owner could not establish command outcome: {}",
                rejection.message
            ));
        }
        if !field(&root, "result")?.is_null() {
            return Err(format!(
                "RTC {}: {}; command outcome unknown",
                rejection.field, rejection.message
            ));
        }
        Err(rejection)
    };
    Ok(RtcReply {
        accepted: None,
        id: request.id.clone(),
        session_id,
        state,
        response,
    })
}

fn parse_result(
    command: &RtcCommand,
    outcome: RtcOutcome,
    result: &Value,
) -> Result<RtcResult, String> {
    use RtcCommand as C;
    match command {
        C::Status if outcome == RtcOutcome::Observed => Ok(RtcResult::Status {
            lifecycle_state: state(string(field(result, "lifecycle_state")?)?)?,
            running: field(result, "running")?
                .as_bool()
                .ok_or("invalid RTC running observation")?,
            owned_nodes: number(field(result, "owned_nodes")?)?,
            owned_links: number(field(result, "owned_links")?)?,
            discarded_buffers: number(field(result, "discarded_buffers")?)?,
        }),
        C::Groups if outcome == RtcOutcome::Observed => {
            let groups = object(field(result, "groups")?)?
                .iter()
                .map(|(name, value)| Ok((name.clone(), group_state(string(value)?)?)))
                .collect::<Result<_, String>>()?;
            Ok(RtcResult::Groups(groups))
        }
        C::Properties { graph } if outcome == RtcOutcome::Observed => {
            same(field(result, "graph")?, graph)?;
            let values = object(field(result, "properties")?)?
                .iter()
                .map(|(name, value)| Ok((name.clone(), scalar(value)?)))
                .collect::<Result<_, String>>()?;
            Ok(RtcResult::Properties {
                graph: graph.clone(),
                values,
            })
        }
        C::PropertyGeneration { graph, node } | C::ParameterGeneration { graph, node }
            if outcome == RtcOutcome::Observed =>
        {
            same(field(result, "graph")?, graph)?;
            same(field(result, "node")?, node)?;
            let generation = generation(result)?;
            if matches!(command, C::PropertyGeneration { .. }) {
                Ok(RtcResult::PropertyGeneration {
                    graph: graph.clone(),
                    node: node.clone(),
                    generation,
                })
            } else {
                Ok(RtcResult::ParameterGeneration {
                    graph: graph.clone(),
                    node: node.clone(),
                    generation,
                })
            }
        }
        C::StartGroup { group } | C::StopGroup { group } if outcome == RtcOutcome::Requested => {
            same(field(result, "group")?, group)?;
            let expected = if matches!(command, C::StartGroup { .. }) {
                RtcGroupState::Running
            } else {
                RtcGroupState::Stopped
            };
            let requested = group_state(string(field(result, "requested")?)?)?;
            if requested != expected {
                return Err("RTC group requested state mismatch; outcome unknown".into());
            }
            let observed = match field(result, "observed")? {
                Value::Null => None,
                value => Some(group_state(string(value)?)?),
            };
            Ok(RtcResult::Group {
                group: group.clone(),
                requested,
                observed,
            })
        }
        C::SessionStart | C::SessionStop if outcome == RtcOutcome::Completed => {
            let expected = if matches!(command, C::SessionStart) {
                RtcState::Running
            } else {
                RtcState::Ready
            };
            let observed = state_upper(string(field(result, "session_state")?)?)?;
            if observed != expected {
                return Err("RTC lifecycle completion mismatch; outcome unknown".into());
            }
            Ok(RtcResult::Session { state: observed })
        }
        C::Reset if outcome == RtcOutcome::Completed => {
            let observed = state(string(field(result, "session_state")?)?)?;
            if observed != RtcState::Ready {
                return Err("RTC reset completion mismatch; outcome unknown".into());
            }
            Ok(RtcResult::Session { state: observed })
        }
        C::PropertiesSet { graph, .. }
            if matches!(outcome, RtcOutcome::Submitted | RtcOutcome::Active) =>
        {
            same(field(result, "graph")?, graph)?;
            let active = field(result, "active_adoption_observed")?
                .as_bool()
                .ok_or("invalid RTC adoption observation")?;
            if active != (outcome == RtcOutcome::Active) {
                return Err("RTC property outcome conflicts with adoption observation".into());
            }
            let mut generations = BTreeMap::new();
            for item in array(field(result, "property_generations")?)? {
                let node = string(field(item, "node")?)?.to_owned();
                let requested = field(item, "requested")?;
                let active = field(item, "active")?;
                let generation = if requested.is_null() {
                    if !active.is_null() {
                        return Err("RTC active generation lacks requested generation".into());
                    }
                    None
                } else {
                    Some(RtcGeneration {
                        requested: number(requested)?,
                        active: optional_number(active)?,
                    })
                };
                if generations.insert(node, generation).is_some() {
                    return Err("duplicate RTC property generation".into());
                }
            }
            Ok(RtcResult::PropertiesSet {
                graph: graph.clone(),
                generations,
                active_adoption_observed: active,
            })
        }
        C::Parameter {
            graph, parameter, ..
        } if outcome == RtcOutcome::Submitted => {
            same(field(result, "graph")?, graph)?;
            same(field(result, "parameter")?, parameter)?;
            let active = field(result, "active_adoption_observed")?
                .as_bool()
                .ok_or("invalid RTC adoption observation")?;
            if active {
                return Err("RTC parameter submission claims active adoption".into());
            }
            let generation = match field(result, "parameter_generations")? {
                Value::Null => None,
                value => Some(generation(value)?),
            };
            Ok(RtcResult::Parameter {
                graph: graph.clone(),
                parameter: parameter.clone(),
                generation,
                active_adoption_observed: false,
            })
        }
        _ => Err("RTC result does not match command or owner outcome; outcome unknown".into()),
    }
}

fn field<'a>(object: &'a Value, name: &str) -> Result<&'a Value, String> {
    object
        .get(name)
        .ok_or_else(|| format!("RTC reply omits {name}; outcome unknown"))
}
fn object(value: &Value) -> Result<&serde_json::Map<String, Value>, String> {
    value
        .as_object()
        .ok_or("invalid RTC reply object; outcome unknown".into())
}
fn array(value: &Value) -> Result<&Vec<Value>, String> {
    value
        .as_array()
        .ok_or("invalid RTC reply array; outcome unknown".into())
}
fn string(value: &Value) -> Result<&str, String> {
    value
        .as_str()
        .ok_or("invalid RTC reply string; outcome unknown".into())
}
fn number(value: &Value) -> Result<u64, String> {
    value
        .as_u64()
        .ok_or("invalid RTC reply number; outcome unknown".into())
}
fn optional_number(value: &Value) -> Result<Option<u64>, String> {
    if value.is_null() {
        Ok(None)
    } else {
        number(value).map(Some)
    }
}
fn same(value: &Value, expected: &str) -> Result<(), String> {
    if string(value)? == expected {
        Ok(())
    } else {
        Err("RTC result target identity mismatch; outcome unknown".into())
    }
}
fn state(value: &str) -> Result<RtcState, String> {
    match value {
        "Offline" => Ok(RtcState::Offline),
        "Configuring" => Ok(RtcState::Configuring),
        "Ready" => Ok(RtcState::Ready),
        "Running" => Ok(RtcState::Running),
        "Fault" => Ok(RtcState::Fault),
        _ => Err("unknown RTC lifecycle state; outcome unknown".into()),
    }
}
fn state_upper(value: &str) -> Result<RtcState, String> {
    match value {
        "READY" => Ok(RtcState::Ready),
        "RUNNING" => Ok(RtcState::Running),
        _ => Err("unknown RTC completed lifecycle state; outcome unknown".into()),
    }
}
fn group_state(value: &str) -> Result<RtcGroupState, String> {
    match value {
        "stopped" => Ok(RtcGroupState::Stopped),
        "running" => Ok(RtcGroupState::Running),
        _ => Err("unknown RTC execution group state; outcome unknown".into()),
    }
}
fn outcome(value: &str) -> Result<RtcOutcome, String> {
    match value {
        "observed" => Ok(RtcOutcome::Observed),
        "requested" => Ok(RtcOutcome::Requested),
        "completed" => Ok(RtcOutcome::Completed),
        "submitted" => Ok(RtcOutcome::Submitted),
        "active" => Ok(RtcOutcome::Active),
        _ => Err("unknown RTC owner outcome; outcome unknown".into()),
    }
}
fn generation(value: &Value) -> Result<RtcGeneration, String> {
    Ok(RtcGeneration {
        requested: number(field(value, "requested")?)?,
        active: optional_number(field(value, "active")?)?,
    })
}
fn scalar(value: &Value) -> Result<RtcScalar, String> {
    let value_type = string(field(value, "type")?)?;
    let field_name = if matches!(value_type, "float" | "double") {
        "bits"
    } else {
        "value"
    };
    let payload = field(value, field_name)?;
    match value_type {
        "bool" => payload
            .as_bool()
            .map(RtcScalar::Bool)
            .ok_or("invalid RTC bool".into()),
        "int" => payload
            .as_i64()
            .and_then(|value| i32::try_from(value).ok())
            .map(RtcScalar::Int)
            .ok_or("invalid RTC int".into()),
        "long" => payload
            .as_i64()
            .map(RtcScalar::Long)
            .ok_or("invalid RTC long".into()),
        "float" => number(payload)
            .and_then(|value| u32::try_from(value).map_err(|_| "invalid RTC float bits".into()))
            .map(|bits| RtcScalar::Float(f32::from_bits(bits))),
        "double" => number(payload).map(|bits| RtcScalar::Double(f64::from_bits(bits))),
        "id" => number(payload)
            .and_then(|value| u32::try_from(value).map_err(|_| "invalid RTC id".into()))
            .map(RtcScalar::Id),
        "string" => string(payload).map(|value| RtcScalar::String(value.into())),
        _ => Err("unknown RTC scalar type; outcome unknown".into()),
    }
}

#[cfg(test)]
#[path = "codec_tests.rs"]
mod tests;
