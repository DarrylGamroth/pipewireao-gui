//! Connection-fenced GUI management requests. Files use the existing raw codec;
//! catalog, preparation and simulator metadata never contain native paths.
use crate::{
    artifact::{ArtifactPreview, CatalogSelection, ParameterBinding},
    bridge_pod::{self, Value},
    configuration::{CatalogArtifact, CatalogPage},
    file_transfer::{self, FileId, FileRequest, FileResponse},
    simulator_settings::{self, SessionFence},
};
use serde::{Deserialize, Serialize};

pub const PROTOCOL: &str = "pipewireao-management.v1";
pub const MAX_REQUEST: usize = 1024 * 1024;
/// Includes the existing file metadata/payload bound and outer POD framing.
pub const MAX_RESPONSE: usize = file_transfer::MAX_RESPONSE_BYTES + 128;
pub type PreparedToken = u64;
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub generation: u64,
    pub id: u64,
    pub action: Action,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "operation", deny_unknown_fields)]
pub enum Action {
    /// Prove ownership of the retained full RTC connection on this management socket.
    BindRtc {
        fence: SessionFence,
        capability: String,
    },
    /// Explicitly choose a completed owner replacement receipt; never a host path.
    Reconnect {
        handle: String,
        fence: SessionFence,
    },
    File {
        request: FileRequest,
    },
    Catalog {
        after: Option<u64>,
    },
    Prepare {
        selection: CatalogSelection,
        fence: SessionFence,
    },
    Import {
        file: FileId,
        dataset: usize,
        binding: ParameterBinding,
    },
    Simulator {
        request: simulator_settings::Request,
    },
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, Eq, PartialEq)]
pub enum ErrorKind {
    Rejected,
    Unavailable,
    Unknown,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Response {
    pub generation: u64,
    pub id: u64,
    pub event: Event,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "event", deny_unknown_fields)]
pub enum Event {
    RtcBound {
        fence: SessionFence,
    },
    SessionSelected {
        selection: crate::session_bridge::Selected,
    },
    Ready {
        catalog_available: bool,
        simulator_available: bool,
    },
    File {
        response: FileResponse,
    },
    Catalog {
        page: CatalogPage,
    },
    Registered {
        artifact: CatalogArtifact,
    },
    Prepared {
        token: PreparedToken,
        selection: CatalogSelection,
        preview: ArtifactPreview,
    },
    SimulatorDescription {
        description: simulator_settings::Description,
    },
    SimulatorJob {
        job: simulator_settings::Job,
    },
    Error {
        kind: ErrorKind,
        detail: String,
    },
}
fn envelope(
    generation: u64,
    id: u64,
    metadata: String,
    payload: Vec<u8>,
    limit: usize,
) -> Result<Vec<u8>, String> {
    let bytes = bridge_pod::encode(&Value::Struct(vec![
        Value::Long(generation as i64),
        Value::Long(id as i64),
        Value::String(metadata),
        Value::Bytes(payload),
    ]))?;
    if bytes.len() > limit {
        return Err("Management message exceeds transport limit".into());
    }
    Ok(bytes)
}
fn parts(bytes: &[u8], limit: usize) -> Result<(u64, u64, String, Vec<u8>), String> {
    if bytes.len() > limit {
        return Err("Management message exceeds transport limit".into());
    }
    let Value::Struct(mut fields) = bridge_pod::decode(bytes)? else {
        return Err("Expected management envelope".into());
    };
    if fields.len() != 4 {
        return Err("Invalid management envelope extent".into());
    }
    let Value::Bytes(payload) = fields.pop().unwrap() else {
        return Err("Expected management bytes".into());
    };
    let Value::String(metadata) = fields.pop().unwrap() else {
        return Err("Expected management metadata".into());
    };
    let Value::Long(id) = fields.pop().unwrap() else {
        return Err("Expected management correlation".into());
    };
    let Value::Long(generation) = fields.pop().unwrap() else {
        return Err("Expected management generation".into());
    };
    Ok((generation as u64, id as u64, metadata, payload))
}
pub fn encode_request(request: &Request) -> Result<Vec<u8>, String> {
    match &request.action {
        Action::File { request: file } => envelope(
            request.generation,
            request.id,
            String::new(),
            file_transfer::encode_request(file)?,
            MAX_REQUEST,
        ),
        _ => envelope(
            request.generation,
            request.id,
            serde_json::to_string(&request.action).map_err(|e| e.to_string())?,
            Vec::new(),
            MAX_REQUEST,
        ),
    }
}
pub fn decode_request(bytes: &[u8]) -> Result<Request, String> {
    let (generation, id, metadata, payload) = parts(bytes, MAX_REQUEST)?;
    let action = if metadata.is_empty() {
        Action::File {
            request: file_transfer::decode_request(&payload)?,
        }
    } else {
        if !payload.is_empty() {
            return Err("Unexpected management payload".into());
        }
        let action = serde_json::from_str(&metadata)
            .map_err(|e| format!("Invalid management request: {e}"))?;
        if matches!(action, Action::File { .. }) {
            return Err("Files require the raw file codec".into());
        }
        action
    };
    Ok(Request {
        generation,
        id,
        action,
    })
}
pub fn encode_response(response: &Response) -> Result<Vec<u8>, String> {
    match &response.event {
        Event::File { response: file } => envelope(
            response.generation,
            response.id,
            String::new(),
            file_transfer::encode_response(file)?,
            MAX_RESPONSE,
        ),
        _ => envelope(
            response.generation,
            response.id,
            serde_json::to_string(&response.event).map_err(|e| e.to_string())?,
            Vec::new(),
            MAX_RESPONSE,
        ),
    }
}
pub fn decode_response(bytes: &[u8]) -> Result<Response, String> {
    let (generation, id, metadata, payload) = parts(bytes, MAX_RESPONSE)?;
    let event = if metadata.is_empty() {
        Event::File {
            response: file_transfer::decode_response(&payload)?,
        }
    } else {
        if !payload.is_empty() {
            return Err("Unexpected management payload".into());
        }
        let event = serde_json::from_str(&metadata)
            .map_err(|e| format!("Invalid management response: {e}"))?;
        if matches!(event, Event::File { .. }) {
            return Err("Files require the raw file codec".into());
        }
        event
    };
    Ok(Response {
        generation,
        id,
        event,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn raw_file_payloads_and_correlations_survive_management_envelope() {
        let payload = vec![0, 255, 0, 1, 17];
        let request = Request {
            generation: u64::MAX,
            id: 19,
            action: Action::File {
                request: FileRequest::Chunk {
                    file_id: 7,
                    offset: 0,
                    payload: payload.clone(),
                },
            },
        };
        let decoded = decode_request(&encode_request(&request).unwrap()).unwrap();
        assert_eq!(decoded.generation, u64::MAX);
        assert_eq!(decoded.id, 19);
        assert!(
            matches!(decoded.action,Action::File {request:FileRequest::Chunk {payload:actual,..}} if actual==payload)
        );
        let response = Response {
            generation: 7,
            id: 19,
            event: Event::File {
                response: FileResponse::Values {
                    file_id: 7,
                    offset: 0,
                    payload: f64::NAN.to_le_bytes().to_vec(),
                },
            },
        };
        assert!(
            matches!(decode_response(&encode_response(&response).unwrap()).unwrap().event,Event::File {response:FileResponse::Values {payload,..}} if payload==f64::NAN.to_le_bytes())
        );
    }
    #[test]
    fn rejects_path_or_unknown_operations_and_oversized_envelopes() {
        let malicious = r#"{"operation":"get","path":"/host/file"}"#;
        let bytes = envelope(7, 1, malicious.into(), Vec::new(), MAX_REQUEST).unwrap();
        assert!(decode_request(&bytes).is_err());
        assert!(decode_request(&vec![0; MAX_REQUEST + 1]).is_err());
        let request = Request {
            generation: 7,
            id: 2,
            action: Action::Simulator {
                request: simulator_settings::Request::Job("receipt".into()),
            },
        };
        assert!(
            matches!(decode_request(&encode_request(&request).unwrap()).unwrap().action,Action::Simulator {request:simulator_settings::Request::Job(id)} if id=="receipt")
        );
    }
}
