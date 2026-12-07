//! Bounded GUI-owned file transfer and read-only FITS inspection transport.
//!
//! Each binary message is one SPA POD Struct containing a JSON metadata String
//! and a Bytes payload. Only Chunk and Values carry payloads. Values are packed
//! little-endian f64 bits, including NaN and infinities, never JSON numbers.

use crate::{
    bridge_pod::{self, Value},
    fits_inspection::InspectionDataset,
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

pub const PROTOCOL: &str = "pipewireao-files.v1";
/// Matches the native artifact reader's ordinary-file limit.
pub const MAX_FILE_BYTES: u64 = 512 * 1024 * 1024;
/// Per connection; aggregate reserved disk bytes also have MAX_FILE_BYTES limit.
pub const MAX_FILES: usize = 8;
pub const MAX_CHUNK_BYTES: usize = 256 * 1024;
pub const MAX_VALUE_COUNT: usize = MAX_CHUNK_BYTES / size_of::<f64>();
pub const MAX_REQUEST_METADATA_BYTES: usize = 64 * 1024;
/// Covers 1024 native-supported HDUs, rank eight, with JSON-escaped fixed-size
/// FITS header strings and their provenance copies in InspectionDataset.
pub const MAX_RESPONSE_METADATA_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_REQUEST_BYTES: usize = MAX_REQUEST_METADATA_BYTES + MAX_CHUNK_BYTES + 64;
pub const MAX_RESPONSE_BYTES: usize = MAX_RESPONSE_METADATA_BYTES + MAX_CHUNK_BYTES + 64;
pub const MAX_DISPLAY_NAME_BYTES: usize = 255;
/// An opaque identity scoped to one live file-service connection.
pub type FileId = u64;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", deny_unknown_fields)]
pub enum FileRequest {
    Begin {
        display_name: String,
        bytes: u64,
    },
    Chunk {
        file_id: FileId,
        offset: u64,
        #[serde(skip)]
        payload: Vec<u8>,
    },
    Finish {
        file_id: FileId,
    },
    Inspect {
        file_id: FileId,
    },
    ReadDataset {
        file_id: FileId,
        dataset: usize,
    },
    /// Read the next contiguous range of f64 elements, starting at offset zero.
    /// The final range releases the decoded dataset and retains the upload.
    ReadValues {
        file_id: FileId,
        offset: u64,
        count: usize,
    },
    /// Release a decoded array while keeping its completed upload available.
    ReleaseDataset {
        file_id: FileId,
    },
    /// Release an identity on this connection. Already released files are harmless.
    Close {
        file_id: FileId,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", deny_unknown_fields)]
pub enum FileResponse {
    Begun {
        file_id: FileId,
    },
    Uploaded {
        file_id: FileId,
        bytes: u64,
    },
    Finished {
        file_id: FileId,
    },
    Inspected {
        file_id: FileId,
        display_name: String,
        datasets: Vec<InspectionDataset>,
    },
    Dataset {
        file_id: FileId,
        dataset: InspectionDataset,
        count: u64,
    },
    Values {
        file_id: FileId,
        offset: u64,
        #[serde(skip)]
        payload: Vec<u8>,
    },
    ReleasedDataset {
        file_id: FileId,
        file_available: bool,
    },
    Closed {
        file_id: FileId,
    },
}

/// Reject path-bearing names; display names never select native paths.
pub fn validate_display_name(name: &str) -> Result<(), String> {
    if name.is_empty()
        || name.len() > MAX_DISPLAY_NAME_BYTES
        || name == "."
        || name == ".."
        || name
            .chars()
            .any(|c| c.is_control() || c == '/' || c == '\\')
    {
        return Err("File display name must be a bounded ordinary filename".into());
    }
    Ok(())
}

/// Shared admission checks also apply when the native service is called directly.
pub fn validate_request(request: &FileRequest) -> Result<(), String> {
    match request {
        FileRequest::Begin {
            display_name,
            bytes,
        } => {
            validate_display_name(display_name)?;
            if *bytes == 0 || *bytes > MAX_FILE_BYTES {
                return Err("File size must be between 1 byte and 512 MiB".into());
            }
        }
        FileRequest::Chunk { payload, .. }
            if payload.is_empty() || payload.len() > MAX_CHUNK_BYTES =>
        {
            return Err("File chunk must contain between 1 byte and 256 KiB".into());
        }
        FileRequest::ReadValues { count, .. } if *count == 0 || *count > MAX_VALUE_COUNT => {
            return Err("Value chunk must contain between 1 and 32768 samples".into());
        }
        _ => {}
    }
    Ok(())
}

fn encode<T: Serialize>(
    metadata: &T,
    payload: &[u8],
    max_metadata: usize,
) -> Result<Vec<u8>, String> {
    if payload.len() > MAX_CHUNK_BYTES {
        return Err("File payload limit exceeded".into());
    }
    let text =
        serde_json::to_string(metadata).map_err(|e| format!("Cannot encode file metadata: {e}"))?;
    if text.len() > max_metadata {
        return Err("File metadata limit exceeded".into());
    }
    bridge_pod::encode(&Value::Struct(vec![
        Value::String(text),
        Value::Bytes(payload.to_vec()),
    ]))
}

fn decode<T: DeserializeOwned>(
    bytes: &[u8],
    max_metadata: usize,
    max_message: usize,
) -> Result<(T, Vec<u8>), String> {
    if bytes.len() > max_message {
        return Err("File message limit exceeded".into());
    }
    let Value::Struct(mut fields) = bridge_pod::decode(bytes)? else {
        return Err("Expected file message Struct".into());
    };
    if fields.len() != 2 {
        return Err("Expected file metadata and payload".into());
    }
    let Some(Value::Bytes(payload)) = fields.pop() else {
        return Err("Expected file payload Bytes".into());
    };
    let Some(Value::String(text)) = fields.pop() else {
        return Err("Expected file metadata String".into());
    };
    // bridge_pod uses native C-string semantics. Reject embedded NULs rather
    // than accepting an ignored metadata suffix from a noncanonical sender.
    let metadata_size = u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize;
    if text.len() + 1 != metadata_size
        || text.len() > max_metadata
        || payload.len() > MAX_CHUNK_BYTES
    {
        return Err("Invalid bounded file metadata or payload".into());
    }
    let metadata =
        serde_json::from_str(&text).map_err(|e| format!("Invalid file metadata: {e}"))?;
    Ok((metadata, payload))
}

pub fn encode_request(request: &FileRequest) -> Result<Vec<u8>, String> {
    validate_request(request)?;
    encode(
        request,
        match request {
            FileRequest::Chunk { payload, .. } => payload,
            _ => &[],
        },
        MAX_REQUEST_METADATA_BYTES,
    )
}

pub fn decode_request(bytes: &[u8]) -> Result<FileRequest, String> {
    let (mut request, payload) = decode(bytes, MAX_REQUEST_METADATA_BYTES, MAX_REQUEST_BYTES)?;
    match &mut request {
        FileRequest::Chunk {
            payload: target, ..
        } => *target = payload,
        _ if !payload.is_empty() => return Err("Unexpected file request payload".into()),
        _ => {}
    }
    validate_request(&request)?;
    Ok(request)
}

pub fn encode_response(response: &FileResponse) -> Result<Vec<u8>, String> {
    if let FileResponse::Values { payload, .. } = response
        && (payload.is_empty() || payload.len() % 8 != 0)
    {
        return Err("Invalid f64 value payload".into());
    }
    encode(
        response,
        match response {
            FileResponse::Values { payload, .. } => payload,
            _ => &[],
        },
        MAX_RESPONSE_METADATA_BYTES,
    )
}

pub fn decode_response(bytes: &[u8]) -> Result<FileResponse, String> {
    let (mut response, payload) = decode(bytes, MAX_RESPONSE_METADATA_BYTES, MAX_RESPONSE_BYTES)?;
    match &mut response {
        FileResponse::Values {
            payload: target, ..
        } => {
            if payload.is_empty() || payload.len() % 8 != 0 {
                return Err("Invalid f64 value payload".into());
            }
            *target = payload;
        }
        _ if !payload.is_empty() => return Err("Unexpected file response payload".into()),
        _ => {}
    }
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn binary_chunks_roundtrip_without_json_array_expansion() {
        let request = FileRequest::Chunk {
            file_id: u64::MAX,
            offset: u64::MAX,
            payload: vec![0xff; MAX_CHUNK_BYTES],
        };
        let encoded = encode_request(&request).unwrap();
        assert!(encoded.len() < MAX_CHUNK_BYTES + 256);
        assert_eq!(decode_request(&encoded).unwrap(), request);
        let bits = [
            0x7ff8_0000_0000_0042u64,
            f64::INFINITY.to_bits(),
            f64::NEG_INFINITY.to_bits(),
            (-0.0f64).to_bits(),
        ];
        let payload = bits.iter().flat_map(|b| b.to_le_bytes()).collect();
        let response = FileResponse::Values {
            file_id: 4,
            offset: 5,
            payload,
        };
        assert_eq!(
            decode_response(&encode_response(&response).unwrap()).unwrap(),
            response
        );
    }

    #[test]
    fn rejects_unbounded_and_inappropriate_payloads() {
        assert!(
            encode_request(&FileRequest::Chunk {
                file_id: 1,
                offset: 0,
                payload: vec![0; MAX_CHUNK_BYTES + 1]
            })
            .is_err()
        );
        for name in ["../x.fits", "x\\y.fits", "x\0.fits", "", "."] {
            assert!(
                encode_request(&FileRequest::Begin {
                    display_name: name.into(),
                    bytes: 1
                })
                .is_err()
            );
        }
        let invalid = encode(
            &FileRequest::Finish { file_id: 1 },
            &[1],
            MAX_REQUEST_METADATA_BYTES,
        )
        .unwrap();
        assert!(decode_request(&invalid).is_err());
        let invalid = encode(
            &FileResponse::Values {
                file_id: 1,
                offset: 0,
                payload: Vec::new(),
            },
            &[1],
            MAX_RESPONSE_METADATA_BYTES,
        )
        .unwrap();
        assert!(decode_response(&invalid).is_err());
        assert!(decode_request(&vec![0; MAX_REQUEST_BYTES + 1]).is_err());
    }

    #[test]
    fn metadata_and_all_request_variants_roundtrip() {
        for request in [
            FileRequest::Begin {
                display_name: "α.fits".into(),
                bytes: MAX_FILE_BYTES,
            },
            FileRequest::Finish { file_id: 5 },
            FileRequest::Inspect { file_id: 5 },
            FileRequest::ReadDataset {
                file_id: 5,
                dataset: 1023,
            },
            FileRequest::ReadValues {
                file_id: 5,
                offset: 9,
                count: MAX_VALUE_COUNT,
            },
            FileRequest::ReleaseDataset { file_id: 5 },
            FileRequest::Close { file_id: 5 },
        ] {
            assert_eq!(
                decode_request(&encode_request(&request).unwrap()).unwrap(),
                request
            );
        }
        let dataset = InspectionDataset {
            index: 2,
            name: "Image".into(),
            shape: vec![2, 3],
            units: Some("adu".into()),
            source_type: "F64".into(),
            attributes: Default::default(),
            header: Vec::new(),
        };
        for response in [
            FileResponse::Inspected {
                file_id: 5,
                display_name: "α.fits".into(),
                datasets: vec![dataset],
            },
            FileResponse::ReleasedDataset {
                file_id: 5,
                file_available: true,
            },
        ] {
            assert_eq!(
                decode_response(&encode_response(&response).unwrap()).unwrap(),
                response
            );
        }
    }

    #[test]
    fn native_size_hdu_catalog_uses_response_bound_without_expanding_request_bound() {
        let text = "\"".repeat(70);
        let mut attributes = std::collections::BTreeMap::new();
        for axis in 1..=8 {
            for prefix in ["CTYPE", "CUNIT"] {
                attributes.insert(format!("{prefix}{axis}"), text.clone());
            }
        }
        let datasets = (0..1024)
            .map(|index| InspectionDataset {
                index,
                name: text.clone(),
                shape: vec![1; 8],
                units: Some(text.clone()),
                source_type: "F64".into(),
                attributes: attributes.clone(),
                header: Vec::new(),
            })
            .collect();
        let response = FileResponse::Inspected {
            file_id: 9,
            display_name: "catalog.fits".into(),
            datasets,
        };
        let encoded = encode_response(&response).unwrap();
        assert!(encoded.len() > 512 * 1024);
        assert!(encoded.len() < MAX_RESPONSE_BYTES);
        assert_eq!(decode_response(&encoded).unwrap(), response);
        assert!(decode_request(&encoded).is_err());
    }
}
