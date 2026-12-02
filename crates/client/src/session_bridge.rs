//! Bounded, path-free browser choices for host-advertised session candidates.
//! Choosing a candidate confers no native authority; retained RTC attachment
//! separately verifies its exact owner and fresh status.

use crate::bridge_pod::{self, Value};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

pub const PROTOCOL: &str = "pipewireao-sessions.v1";
/// The native discovery contract admits 128 hints, plus the configured remote.
pub const MAX_CHOICES: usize = 129;
pub const MAX_RESOURCE_BYTES: usize = 1024 * 1024;
pub const MAX_CATALOGS: usize = 16;
pub const MAX_REQUEST: usize = 18 * 1024 * 1024;
pub const MAX_RESPONSE: usize = 1024 * 1024;
pub type ChoiceId = u64;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionHint {
    pub label: String,
    pub session_id: String,
    pub owner_pid: u32,
    pub incarnation: i64,
    pub node_name: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", deny_unknown_fields)]
pub enum Choice {
    Standalone {
        id: ChoiceId,
        label: String,
    },
    Session {
        id: ChoiceId,
        hint: SessionHint,
        detail: String,
    },
    Malformed {
        detail: String,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Selected {
    pub choice_id: ChoiceId,
    pub attachment: String,
    pub session: Option<SessionHint>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "operation", deny_unknown_fields)]
pub enum Action {
    Refresh,
    Select {
        choice_id: ChoiceId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        current_attachment: Option<String>,
    },
    Release {
        attachment: String,
    },
    Configure {
        attachment: String,
        #[serde(skip)]
        text: String,
        #[serde(skip)]
        catalogs: Vec<String>,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Request {
    pub generation: u64,
    pub id: u64,
    pub action: Action,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", deny_unknown_fields)]
pub enum Event {
    Ready,
    Choices {
        choices: Vec<Choice>,
        error: Option<String>,
    },
    Selected {
        selection: Selected,
    },
    Released {
        attachment: String,
    },
    Error {
        detail: String,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Response {
    pub generation: u64,
    pub id: u64,
    pub event: Event,
}

pub fn validate_attachment(id: &str) -> Result<(), String> {
    if id.len() != 48
        || !id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err("Invalid session attachment identity".into());
    }
    Ok(())
}

/// Add only an opaque host-issued identity to a browser endpoint URL.
pub fn endpoint(path: &str, attachment: Option<&str>) -> Result<String, String> {
    if path.contains('?') || path.contains('#') {
        return Err("Endpoint already contains a query or fragment".into());
    }
    match attachment {
        Some(id) => {
            validate_attachment(id)?;
            Ok(format!("{path}?attachment={id}"))
        }
        None => Ok(path.into()),
    }
}

/// Parse exactly one supported opaque selector; never interpret a remote path.
pub fn split_endpoint(path: &str) -> Result<(&str, Option<&str>), String> {
    match path.split_once('?') {
        None => Ok((path, None)),
        Some((path, query)) => {
            let id = query
                .strip_prefix("attachment=")
                .ok_or("Unsupported endpoint selector")?;
            validate_attachment(id)?;
            Ok((path, Some(id)))
        }
    }
}

fn encode<T: Serialize>(
    generation: u64,
    id: u64,
    value: &T,
    payload: Value,
    limit: usize,
) -> Result<Vec<u8>, String> {
    let text = serde_json::to_string(value).map_err(|e| e.to_string())?;
    if text.len() > MAX_RESPONSE - 64 {
        return Err("Session message limit exceeded".into());
    }
    let bytes = bridge_pod::encode(&Value::Struct(vec![
        Value::Long(generation as i64),
        Value::Long(id as i64),
        Value::String(text),
        payload,
    ]))?;
    if bytes.len() > limit {
        return Err("Session message limit exceeded".into());
    }
    Ok(bytes)
}

fn decode<T: DeserializeOwned>(bytes: &[u8], limit: usize) -> Result<(u64, u64, T, Value), String> {
    if bytes.len() > limit {
        return Err("Session message limit exceeded".into());
    }
    let Value::Struct(mut fields) = bridge_pod::decode(bytes)? else {
        return Err("Expected session Struct".into());
    };
    canonical_strings(bytes)?;
    if fields.len() != 4 {
        return Err("Invalid session envelope extent".into());
    }
    let payload = fields.pop().unwrap();
    let Some(Value::String(text)) = fields.pop() else {
        return Err("Expected session metadata".into());
    };
    let Some(Value::Long(id)) = fields.pop() else {
        return Err("Expected session correlation".into());
    };
    let Some(Value::Long(generation)) = fields.pop() else {
        return Err("Expected session generation".into());
    };
    // The fixed Long fields occupy 16 bytes each after the root header.
    if u32::from_le_bytes(bytes[40..44].try_into().unwrap()) as usize != text.len() + 1 {
        return Err("Session metadata contains an embedded NUL".into());
    }
    Ok((
        generation as u64,
        id as u64,
        serde_json::from_str(&text).map_err(|e| format!("Invalid session metadata: {e}"))?,
        payload,
    ))
}

// Called only after structural POD validation. Native fixed strings may contain
// NUL padding, but this portable transport never accepts ignored text suffixes.
fn canonical_strings(bytes: &[u8]) -> Result<(), String> {
    let size = u32::from_le_bytes(bytes[..4].try_into().unwrap()) as usize;
    let kind = u32::from_le_bytes(bytes[4..8].try_into().unwrap());
    let body = &bytes[8..8 + size];
    if kind == 8 && body[..body.len() - 1].contains(&0) {
        return Err("Session text contains an embedded NUL".into());
    }
    if kind == 14 {
        let mut remaining = body;
        while !remaining.is_empty() {
            canonical_strings(remaining)?;
            let size = u32::from_le_bytes(remaining[..4].try_into().unwrap()) as usize;
            remaining = &remaining[(8 + size + 7) & !7..];
        }
    }
    Ok(())
}

pub fn validate_configuration(text: &str, catalogs: &[String]) -> Result<(), String> {
    if text.is_empty()
        || text.len() > MAX_RESOURCE_BYTES
        || catalogs.len() > MAX_CATALOGS
        || catalogs
            .iter()
            .any(|catalog| catalog.len() > MAX_RESOURCE_BYTES)
    {
        return Err(
            "Configuration requires at most 1 MiB YAML and sixteen 1 MiB palette catalogs".into(),
        );
    }
    Ok(())
}

pub fn encode_request(request: &Request) -> Result<Vec<u8>, String> {
    if let Action::Select {
        current_attachment: Some(attachment),
        ..
    } = &request.action
    {
        validate_attachment(attachment)?;
    }
    let payload = match &request.action {
        Action::Release { attachment } => {
            validate_attachment(attachment)?;
            Value::None
        }
        Action::Configure {
            attachment,
            text,
            catalogs,
        } => {
            validate_attachment(attachment)?;
            validate_configuration(text, catalogs)?;
            Value::Struct(vec![
                Value::String(text.clone()),
                Value::Struct(catalogs.iter().cloned().map(Value::String).collect()),
            ])
        }
        _ => Value::None,
    };
    encode(
        request.generation,
        request.id,
        &request.action,
        payload,
        MAX_REQUEST,
    )
}
pub fn decode_request(bytes: &[u8]) -> Result<Request, String> {
    let (generation, id, mut action, payload) = decode(bytes, MAX_REQUEST)?;
    if let Action::Select {
        current_attachment: Some(attachment),
        ..
    } = &action
    {
        validate_attachment(attachment)?;
    }
    match &mut action {
        Action::Release { attachment } => {
            validate_attachment(attachment)?;
            if payload != Value::None {
                return Err("Unexpected session payload".into());
            }
        }
        Action::Configure {
            attachment,
            text,
            catalogs,
        } => {
            validate_attachment(attachment)?;
            let Value::Struct(mut fields) = payload else {
                return Err("Missing configuration resources".into());
            };
            if fields.len() != 2 {
                return Err("Invalid configuration resource extent".into());
            }
            let Some(Value::Struct(values)) = fields.pop() else {
                return Err("Missing palette catalogs".into());
            };
            let Some(Value::String(source)) = fields.pop() else {
                return Err("Missing configuration YAML".into());
            };
            *catalogs = values
                .into_iter()
                .map(|value| match value {
                    Value::String(text) => Ok(text),
                    _ => Err("Expected palette catalog text".to_owned()),
                })
                .collect::<Result<_, _>>()?;
            *text = source;
            validate_configuration(text, catalogs)?;
        }
        _ if payload != Value::None => return Err("Unexpected session payload".into()),
        _ => {}
    }
    Ok(Request {
        generation,
        id,
        action,
    })
}
pub fn encode_response(response: &Response) -> Result<Vec<u8>, String> {
    validate_event(&response.event)?;
    encode(
        response.generation,
        response.id,
        &response.event,
        Value::None,
        MAX_RESPONSE,
    )
}
pub fn decode_response(bytes: &[u8]) -> Result<Response, String> {
    let (generation, id, event, payload) = decode(bytes, MAX_RESPONSE)?;
    if payload != Value::None {
        return Err("Unexpected session response payload".into());
    }
    validate_event(&event)?;
    Ok(Response {
        generation,
        id,
        event,
    })
}

fn validate_event(event: &Event) -> Result<(), String> {
    match event {
        Event::Choices { choices, .. } if choices.len() > MAX_CHOICES => {
            Err("Session choice limit exceeded".into())
        }
        Event::Selected { selection } => validate_attachment(&selection.attachment),
        Event::Released { attachment } => validate_attachment(attachment),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preserves_full_width_fences_and_rejects_host_paths() {
        let request = Request {
            generation: u64::MAX,
            id: u64::MAX,
            action: Action::Select {
                choice_id: u64::MAX,
                current_attachment: None,
            },
        };
        assert_eq!(
            decode_request(&encode_request(&request).unwrap()).unwrap(),
            request
        );
        let id = "abcdef0123456789".repeat(3);
        let path = endpoint("/rtc", Some(&id)).unwrap();
        assert_eq!(split_endpoint(&path).unwrap(), ("/rtc", Some(id.as_str())));
        for path in [
            "/rtc?remote=/tmp/native",
            "/rtc?attachment=../../tmp/native",
            "/rtc?attachment=0",
            "/rtc?attachment=000000000000000000000000000000000000000000000000&extra=1",
        ] {
            assert!(split_endpoint(path).is_err());
        }
    }
    #[test]
    fn bounds_choice_catalog_and_excludes_native_remote_fields() {
        let choice = Choice::Session {
            id: 1,
            hint: SessionHint {
                label: "RTC".into(),
                session_id: "12345678-1234-1234-1234-123456789abc".into(),
                owner_pid: 1,
                incarnation: 2,
                node_name: "supervisor".into(),
            },
            detail: "Unverified".into(),
        };
        let response = Response {
            generation: 1,
            id: 3,
            event: Event::Choices {
                choices: vec![choice.clone(); MAX_CHOICES],
                error: None,
            },
        };
        let encoded = encode_response(&response).unwrap();
        assert_eq!(decode_response(&encoded).unwrap(), response);
        assert!(!String::from_utf8_lossy(&encoded).contains("remote"));
        let oversized = Response {
            event: Event::Choices {
                choices: vec![choice; MAX_CHOICES + 1],
                error: None,
            },
            ..response
        };
        assert!(encode_response(&oversized).is_err());
    }

    #[test]
    fn configuration_resources_use_raw_strings_at_native_resource_limits() {
        let text = "#".repeat(MAX_RESOURCE_BYTES);
        let request = Request {
            generation: 2,
            id: 4,
            action: Action::Configure {
                attachment: "abcdef0123456789".repeat(3),
                text: text.clone(),
                catalogs: vec![text; MAX_CATALOGS],
            },
        };
        let encoded = encode_request(&request).unwrap();
        assert!(encoded.len() < (MAX_CATALOGS + 1) * MAX_RESOURCE_BYTES + 2048);
        assert_eq!(decode_request(&encoded).unwrap(), request);
        assert!(
            validate_configuration("view: []", &vec![String::new(); MAX_CATALOGS + 1]).is_err()
        );
    }

    #[test]
    fn select_preserves_optional_current_attachment_and_decodes_legacy_requests() {
        let legacy: Action =
            serde_json::from_str(r#"{"operation":"Select","choice_id":7}"#).unwrap();
        assert_eq!(
            legacy,
            Action::Select {
                choice_id: 7,
                current_attachment: None
            }
        );
        let request = Request {
            generation: 2,
            id: 3,
            action: Action::Select {
                choice_id: 7,
                current_attachment: Some("abcdef0123456789".repeat(3)),
            },
        };
        assert_eq!(
            decode_request(&encode_request(&request).unwrap()).unwrap(),
            request
        );
        let invalid = Request {
            action: Action::Select {
                choice_id: 7,
                current_attachment: Some("/tmp/native".into()),
            },
            ..request
        };
        assert!(encode_request(&invalid).is_err());
    }
}
