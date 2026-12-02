//! Explicitly enabled generic engineering operations on the metadata-owning
//! events connection. Revisions belong to that connection alone.
use crate::{
    bridge_pod::{self, Value},
    client::{LocalRequestId, PropertyKey, PropertyValue, RequestStage, SourceCommand},
};
pub const FULL_PROTOCOL: &str = "pipewireao-bridge.full.v5";
pub const MAX_MESSAGE: usize = 16 * 1024;
#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    Enable(bool),
    SetProperty {
        request: LocalRequestId,
        node: u32,
        serial: u64,
        info_revision: u64,
        props_revision: u64,
        key: PropertyKey,
        value: PropertyValue,
    },
    SourceCommand {
        request: LocalRequestId,
        node: u32,
        serial: u64,
        command: SourceCommand,
    },
}
impl Request {
    pub fn request_id(&self) -> Option<LocalRequestId> {
        match self {
            Self::Enable(_) => None,
            Self::SetProperty { request, .. } | Self::SourceCommand { request, .. } => {
                Some(*request)
            }
        }
    }
}
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Enabled(bool),
    Stage {
        request: LocalRequestId,
        stage: RequestStage,
    },
    Rejected {
        request: Option<LocalRequestId>,
        reason: String,
    },
}
fn long(value: u64) -> Value {
    Value::Long(value as i64)
}
fn validate_text(value: &str) -> Result<(), String> {
    if value.len() > 4096 || value.contains('\0') {
        return Err("Engineering text exceeds limit or contains NUL".into());
    }
    Ok(())
}
fn string(value: &str) -> Result<Value, String> {
    validate_text(value)?;
    Ok(Value::String(value.into()))
}
/// Validate typed payload bounds without serializing or admitting native work.
/// Identity, permissions, revisions and operation state remain backend checks.
/// The POD codec additionally checks its complete encoded message budget.
pub fn validate_request(request: &Request) -> Result<(), String> {
    if let Request::SetProperty { key, value, .. } = request {
        if let PropertyKey::Name(name) = key {
            validate_text(name)?;
        }
        match value {
            PropertyValue::String(value) => validate_text(value)?,
            PropertyValue::Float(value) if !value.is_finite() => {
                return Err("Engineering numeric value must be finite".into());
            }
            _ => {}
        }
    }
    Ok(())
}

fn encode(value: Value) -> Result<Vec<u8>, String> {
    let bytes = bridge_pod::encode(&value)?;
    if bytes.len() > MAX_MESSAGE {
        return Err("Engineering message exceeds limit".into());
    }
    Ok(bytes)
}
fn fields(bytes: &[u8]) -> Result<Vec<Value>, String> {
    if bytes.len() > MAX_MESSAGE {
        return Err("Engineering message exceeds limit".into());
    }
    let Value::Struct(fields) = bridge_pod::decode(bytes)? else {
        return Err("Expected engineering Struct".into());
    };
    Ok(fields)
}
fn key(value: &PropertyKey) -> Result<Value, String> {
    match value {
        PropertyKey::Id(value) => Ok(Value::Id(*value)),
        PropertyKey::Name(value) => string(value),
    }
}
fn value(value: &PropertyValue) -> Result<Value, String> {
    Ok(match value {
        PropertyValue::Boolean(value) => Value::Bool(*value),
        PropertyValue::Integer(value) => Value::Long(*value),
        PropertyValue::Float(value) if value.is_finite() => Value::Double(*value),
        PropertyValue::Enumeration(value) => Value::Int(*value),
        PropertyValue::String(value) => string(value)?,
        _ => return Err("Engineering numeric value must be finite".into()),
    })
}
pub fn encode_request(request: &Request) -> Result<Vec<u8>, String> {
    validate_request(request)?;
    encode(Value::Struct(match request {
        Request::Enable(enabled) => vec![Value::Id(1), Value::Bool(*enabled)],
        Request::SetProperty {
            request,
            node,
            serial,
            info_revision,
            props_revision,
            key: property,
            value: proposed,
        } => vec![
            Value::Id(2),
            long(request.0),
            Value::Id(*node),
            long(*serial),
            long(*info_revision),
            long(*props_revision),
            key(property)?,
            value(proposed)?,
        ],
        Request::SourceCommand {
            request,
            node,
            serial,
            command,
        } => vec![
            Value::Id(3),
            long(request.0),
            Value::Id(*node),
            long(*serial),
            Value::Id(match command {
                SourceCommand::StartAcquisition => 1,
                SourceCommand::PauseAcquisition => 2,
            }),
        ],
    }))
}
pub fn decode_request(bytes: &[u8]) -> Result<Request, String> {
    let values = fields(bytes)?;
    let request = match values.as_slice() {
        [Value::Id(1), Value::Bool(enabled)] => Request::Enable(*enabled),
        [
            Value::Id(2),
            Value::Long(request),
            Value::Id(node),
            Value::Long(serial),
            Value::Long(info_revision),
            Value::Long(props_revision),
            property,
            proposed,
        ] => Request::SetProperty {
            request: LocalRequestId(*request as u64),
            node: *node,
            serial: *serial as u64,
            info_revision: *info_revision as u64,
            props_revision: *props_revision as u64,
            key: match property {
                Value::Id(id) => PropertyKey::Id(*id),
                Value::String(name) => PropertyKey::Name(name.clone()),
                _ => return Err("Invalid property key".into()),
            },
            value: match proposed {
                Value::Bool(value) => PropertyValue::Boolean(*value),
                Value::Long(value) => PropertyValue::Integer(*value),
                Value::Double(value) if value.is_finite() => PropertyValue::Float(*value),
                Value::Int(value) => PropertyValue::Enumeration(*value),
                Value::String(value) => PropertyValue::String(value.clone()),
                _ => return Err("Invalid property value".into()),
            },
        },
        [
            Value::Id(3),
            Value::Long(request),
            Value::Id(node),
            Value::Long(serial),
            Value::Id(command),
        ] => Request::SourceCommand {
            request: LocalRequestId(*request as u64),
            node: *node,
            serial: *serial as u64,
            command: match command {
                1 => SourceCommand::StartAcquisition,
                2 => SourceCommand::PauseAcquisition,
                _ => return Err("Unsupported source command".into()),
            },
        },
        _ => return Err("Malformed engineering request".into()),
    };
    encode_request(&request)?;
    Ok(request)
}
pub fn encode_event(event: &Event) -> Result<Vec<u8>, String> {
    encode(Value::Struct(match event {
        Event::Enabled(value) => vec![Value::Id(1), Value::Bool(*value)],
        Event::Stage { request, stage } => {
            if let RequestStage::ObservedAfterSubmission { matches_requested } = stage {
                return encode(Value::Struct(vec![
                    Value::Id(2),
                    long(request.0),
                    Value::Id(4),
                    Value::Bool(*matches_requested),
                ]));
            }
            let (tag, detail) = match stage {
                RequestStage::Submitted => (1, None),
                RequestStage::Rejected { reason } => (2, Some(reason)),
                RequestStage::Indeterminate { reason } => (3, Some(reason)),
                _ => return Err("Unsupported native request stage".into()),
            };
            vec![
                Value::Id(2),
                long(request.0),
                Value::Id(tag),
                detail.map_or(Ok(Value::None), |value| string(value))?,
            ]
        }
        Event::Rejected { request, reason } => vec![
            Value::Id(3),
            request.map_or(Value::None, |request| long(request.0)),
            string(reason)?,
        ],
    }))
}
pub fn decode_event(bytes: &[u8]) -> Result<Event, String> {
    let values = fields(bytes)?;
    let event = match values.as_slice() {
        [Value::Id(1), Value::Bool(value)] => Event::Enabled(*value),
        [Value::Id(2), Value::Long(request), Value::Id(tag), detail] => Event::Stage {
            request: LocalRequestId(*request as u64),
            stage: match (tag, detail) {
                (1, Value::None) => RequestStage::Submitted,
                (4, Value::Bool(matches_requested)) => RequestStage::ObservedAfterSubmission {
                    matches_requested: *matches_requested,
                },
                (2, Value::String(reason)) => RequestStage::Rejected {
                    reason: reason.clone(),
                },
                (3, Value::String(reason)) => RequestStage::Indeterminate {
                    reason: reason.clone(),
                },
                _ => return Err("Invalid engineering stage".into()),
            },
        },
        [Value::Id(3), request, Value::String(reason)] => Event::Rejected {
            request: match request {
                Value::None => None,
                Value::Long(value) => Some(LocalRequestId(*value as u64)),
                _ => return Err("Invalid engineering request identity".into()),
            },
            reason: reason.clone(),
        },
        _ => return Err("Malformed engineering event".into()),
    };
    encode_event(&event)?;
    Ok(event)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn typed_engineering_values_and_full_width_identities_roundtrip() {
        for value in [
            PropertyValue::Boolean(true),
            PropertyValue::Integer(i64::MIN),
            PropertyValue::Float(0.25),
            PropertyValue::Enumeration(-1),
            PropertyValue::String("owner value".into()),
        ] {
            let request = Request::SetProperty {
                request: LocalRequestId(u64::MAX),
                node: 7,
                serial: u64::MAX,
                info_revision: 99,
                props_revision: 31,
                key: PropertyKey::Name("gain".into()),
                value,
            };
            assert_eq!(
                decode_request(&encode_request(&request).unwrap()).unwrap(),
                request
            );
        }
        for command in [
            SourceCommand::StartAcquisition,
            SourceCommand::PauseAcquisition,
        ] {
            let request = Request::SourceCommand {
                request: LocalRequestId(1),
                node: 7,
                serial: 8,
                command,
            };
            assert_eq!(
                decode_request(&encode_request(&request).unwrap()).unwrap(),
                request
            );
        }
        for stage in [
            RequestStage::Submitted,
            RequestStage::ObservedAfterSubmission {
                matches_requested: false,
            },
            RequestStage::Rejected {
                reason: "before send".into(),
            },
            RequestStage::Indeterminate {
                reason: "connection lost".into(),
            },
        ] {
            let event = Event::Stage {
                request: LocalRequestId(1),
                stage,
            };
            assert_eq!(decode_event(&encode_event(&event).unwrap()).unwrap(), event);
        }
    }
    #[test]
    fn engineering_codec_rejects_nonfinite_unbounded_and_unknown_operations() {
        let request = Request::SetProperty {
            request: LocalRequestId(1),
            node: 7,
            serial: 8,
            info_revision: 1,
            props_revision: 2,
            key: PropertyKey::Id(3),
            value: PropertyValue::Float(f64::NAN),
        };
        assert!(encode_request(&request).is_err());
        assert!(
            decode_request(&bridge_pod::encode(&Value::Struct(vec![Value::Id(99)])).unwrap())
                .is_err()
        );
        assert!(decode_request(&vec![0; MAX_MESSAGE + 1]).is_err());
    }
}
