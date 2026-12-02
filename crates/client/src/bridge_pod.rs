//! Portable little-endian SPA POD projection for the browser bridge.
//!
//! Layouts and numeric type IDs are defined by the public SPA `pod/pod.h`
//! and `utils/type.h` headers. Raw snapshots remain the authority for forwarding:
//! decoding strings follows C-string semantics and encoding canonicalizes padding.

use crate::bridge_protocol::validate_pod;

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    None,
    Bool(bool),
    Id(u32),
    Int(i32),
    Long(i64),
    Float(f32),
    Double(f64),
    String(String),
    Bytes(Vec<u8>),
    Struct(Vec<Value>),
    Object {
        type_: u32,
        id: u32,
        properties: Vec<Property>,
    },
    Array {
        child_type: u32,
        child_size: u32,
        values: Vec<u8>,
    },
    Choice {
        kind: u32,
        flags: u32,
        child_type: u32,
        child_size: u32,
        values: Vec<u8>,
    },
    Opaque {
        kind: u32,
        body: Vec<u8>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Property {
    pub key: u32,
    pub flags: u32,
    pub value: Value,
}

/// Decode one bounded, structurally validated, aligned POD.
pub fn decode(bytes: &[u8]) -> Result<Value, String> {
    validate_pod(bytes)?;
    Ok(decode_record(bytes).0)
}

fn word(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}

// All ranges and recursion have already been checked by validate_pod.
fn decode_record(bytes: &[u8]) -> (Value, usize) {
    let size = word(bytes, 0) as usize;
    let kind = word(bytes, 4);
    let body = &bytes[8..8 + size];
    let value = match kind {
        1 => Value::None,
        2 => Value::Bool(word(body, 0) != 0),
        3 => Value::Id(word(body, 0)),
        4 => Value::Int(i32::from_le_bytes(body.try_into().unwrap())),
        5 => Value::Long(i64::from_le_bytes(body.try_into().unwrap())),
        6 => Value::Float(f32::from_le_bytes(body.try_into().unwrap())),
        7 => Value::Double(f64::from_le_bytes(body.try_into().unwrap())),
        8 => {
            let end = body.iter().position(|byte| *byte == 0).unwrap();
            Value::String(std::str::from_utf8(&body[..end]).unwrap().to_owned())
        }
        9 => Value::Bytes(body.to_vec()),
        13 => Value::Array {
            child_size: word(body, 0),
            child_type: word(body, 4),
            values: body[8..].to_vec(),
        },
        14 => {
            let mut fields = Vec::new();
            let mut remaining = body;
            while !remaining.is_empty() {
                let (value, consumed) = decode_record(remaining);
                fields.push(value);
                remaining = &remaining[consumed..];
            }
            Value::Struct(fields)
        }
        15 => {
            let mut properties = Vec::new();
            let mut remaining = &body[8..];
            while !remaining.is_empty() {
                let (value, consumed) = decode_record(&remaining[8..]);
                properties.push(Property {
                    key: word(remaining, 0),
                    flags: word(remaining, 4),
                    value,
                });
                remaining = &remaining[8 + consumed..];
            }
            Value::Object {
                type_: word(body, 0),
                id: word(body, 4),
                properties,
            }
        }
        19 => Value::Choice {
            kind: word(body, 0),
            flags: word(body, 4),
            child_size: word(body, 8),
            child_type: word(body, 12),
            values: body[16..].to_vec(),
        },
        // Rectangle, Fraction and Sequence remain uninterpreted portable data.
        _ => Value::Opaque {
            kind,
            body: body.to_vec(),
        },
    };
    (value, (8 + size + 7) & !7)
}

/// Encode one POD, rejecting unsupported types and structural limits.
pub fn encode(value: &Value) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    encode_record(value, &mut bytes, 1, &mut 0)?;
    validate_pod(&bytes)?;
    Ok(bytes)
}

fn encode_record(
    value: &Value,
    bytes: &mut Vec<u8>,
    depth: usize,
    records: &mut usize,
) -> Result<(), String> {
    if depth > 16 {
        return Err("POD nesting limit exceeded".into());
    }
    *records += 1;
    if *records > crate::bridge_protocol::MAX_POD_RECORDS {
        return Err("POD record limit exceeded".into());
    }
    let start = bytes.len();
    bytes.extend_from_slice(&[0; 8]);
    let kind = match value {
        Value::None => 1,
        Value::Bool(value) => {
            bytes.extend_from_slice(&u32::from(*value).to_le_bytes());
            2
        }
        Value::Id(value) => {
            bytes.extend_from_slice(&value.to_le_bytes());
            3
        }
        Value::Int(value) => {
            bytes.extend_from_slice(&value.to_le_bytes());
            4
        }
        Value::Long(value) => {
            bytes.extend_from_slice(&value.to_le_bytes());
            5
        }
        Value::Float(value) => {
            bytes.extend_from_slice(&value.to_le_bytes());
            6
        }
        Value::Double(value) => {
            bytes.extend_from_slice(&value.to_le_bytes());
            7
        }
        Value::String(value) => {
            if value.contains('\0') {
                return Err("POD text contains an embedded NUL".into());
            }
            bytes.extend_from_slice(value.as_bytes());
            bytes.push(0);
            8
        }
        Value::Bytes(value) => {
            bytes.extend_from_slice(value);
            9
        }
        Value::Struct(fields) => {
            for field in fields {
                encode_record(field, bytes, depth + 1, records)?;
            }
            14
        }
        Value::Object {
            type_,
            id,
            properties,
        } => {
            bytes.extend_from_slice(&type_.to_le_bytes());
            bytes.extend_from_slice(&id.to_le_bytes());
            for property in properties {
                bytes.extend_from_slice(&property.key.to_le_bytes());
                bytes.extend_from_slice(&property.flags.to_le_bytes());
                encode_record(&property.value, bytes, depth + 1, records)?;
            }
            15
        }
        Value::Array {
            child_type,
            child_size,
            values,
        } => {
            bytes.extend_from_slice(&child_size.to_le_bytes());
            bytes.extend_from_slice(&child_type.to_le_bytes());
            bytes.extend_from_slice(values);
            13
        }
        Value::Choice {
            kind,
            flags,
            child_type,
            child_size,
            values,
        } => {
            bytes.extend_from_slice(&kind.to_le_bytes());
            bytes.extend_from_slice(&flags.to_le_bytes());
            bytes.extend_from_slice(&child_size.to_le_bytes());
            bytes.extend_from_slice(&child_type.to_le_bytes());
            bytes.extend_from_slice(values);
            19
        }
        Value::Opaque { kind, body } => {
            if !matches!(kind, 10 | 11 | 16) {
                return Err("unsupported opaque POD type".into());
            }
            bytes.extend_from_slice(body);
            *kind
        }
    };
    let size = u32::try_from(bytes.len() - start - 8).map_err(|_| "POD size overflow")?;
    bytes[start..start + 4].copy_from_slice(&size.to_le_bytes());
    bytes[start + 4..start + 8].copy_from_slice(&kind.to_le_bytes());
    bytes.resize((bytes.len() + 7) & !7, 0);
    Ok(())
}

#[cfg(test)]
#[path = "bridge_pod_tests.rs"]
mod tests;
