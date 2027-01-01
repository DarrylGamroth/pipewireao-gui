//! Bounded bridge envelopes and structural validation of portable SPA PODs.
//!
//! The envelope and POD representation are little-endian. POD layouts and type
//! IDs follow PipeWire's `spa/utils/type.h` and `spa/pod/pod.h`. Validation never
//! changes sample bytes or interprets owner-defined object/property meanings.

/// Number of bytes preceding the payload.
pub const HEADER_LEN: usize = 32;
/// Supported bridge protocol version.
pub const VERSION: u16 = 5;

/// Read-only bridge message kinds.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u16)]
pub enum Kind {
    Hello = 1,
    Registry = 2,
    Parameters = 3,
    Subscribe = 4,
    Unsubscribe = 5,
    Ack = 6,
    Sample = 7,
    Error = 8,
    /// Explicit full-profile generic engineering requests and stages.
    Engineering = 9,
    /// Full-profile observer cadence only; never RTC processing rate.
    UpdateRate = 10,
    /// Optional raw telemetry preceding a credited live sample.
    History = 11,
    Profile = 12,
}

impl TryFrom<u16> for Kind {
    type Error = String;

    fn try_from(value: u16) -> Result<Self, String> {
        match value {
            1 => Ok(Self::Hello),
            2 => Ok(Self::Registry),
            3 => Ok(Self::Parameters),
            4 => Ok(Self::Subscribe),
            5 => Ok(Self::Unsubscribe),
            6 => Ok(Self::Ack),
            7 => Ok(Self::Sample),
            8 => Ok(Self::Error),
            9 => Ok(Self::Engineering),
            10 => Ok(Self::UpdateRate),
            11 => Ok(Self::History),
            12 => Ok(Self::Profile),
            _ => Err("unknown bridge message kind".into()),
        }
    }
}

/// Envelope identity, with integer IDs preserved at their full width.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Header {
    pub kind: Kind,
    pub request_id: u64,
    pub generation: u64,
}

/// Decoded envelope borrowing its payload from the input frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Message<'a> {
    pub header: Header,
    pub payload: &'a [u8],
}

/// Encode one envelope, enforcing the caller's payload bound.
///
/// Payload validation belongs to the message consumer; use [`validate_pod`]
/// before passing POD bytes to a native deserializer.
pub fn encode(header: Header, payload: &[u8], max_payload: usize) -> Result<Vec<u8>, String> {
    let header = encode_header(header, payload.len(), max_payload)?;
    let frame_len = HEADER_LEN
        .checked_add(payload.len())
        .ok_or("bridge frame is too large")?;
    let mut bytes = Vec::with_capacity(frame_len);
    bytes.extend_from_slice(&header);
    bytes.extend_from_slice(payload);
    Ok(bytes)
}

/// Encode the envelope prefix for a payload written directly to its final buffer.
pub fn encode_header(
    header: Header,
    payload_len: usize,
    max_payload: usize,
) -> Result<[u8; HEADER_LEN], String> {
    if payload_len > max_payload {
        return Err("bridge payload exceeds limit".into());
    }
    let payload_len = u32::try_from(payload_len).map_err(|_| "bridge payload is too large")?;
    let mut bytes = [0; HEADER_LEN];
    bytes[..4].copy_from_slice(b"PWAO");
    bytes[4..6].copy_from_slice(&VERSION.to_le_bytes());
    bytes[6..8].copy_from_slice(&(header.kind as u16).to_le_bytes());
    bytes[8..16].copy_from_slice(&header.request_id.to_le_bytes());
    bytes[16..20].copy_from_slice(&payload_len.to_le_bytes());
    bytes[24..32].copy_from_slice(&header.generation.to_le_bytes());
    Ok(bytes)
}

/// Decode exactly one frame without allocating or copying its payload.
pub fn decode(bytes: &[u8], max_payload: usize) -> Result<Message<'_>, String> {
    if bytes.len() < HEADER_LEN {
        return Err("truncated bridge header".into());
    }
    if &bytes[..4] != b"PWAO" {
        return Err("invalid bridge magic".into());
    }
    if u16::from_le_bytes([bytes[4], bytes[5]]) != VERSION {
        return Err("unsupported bridge version".into());
    }
    let kind = Kind::try_from(u16::from_le_bytes([bytes[6], bytes[7]]))?;
    let payload_len = read_u32(bytes, 16)? as usize;
    if payload_len > max_payload {
        return Err("bridge payload exceeds limit".into());
    }
    if read_u32(bytes, 20)? != 0 {
        return Err("unsupported bridge flags".into());
    }
    if bytes.len() - HEADER_LEN != payload_len {
        return Err("bridge payload length mismatch".into());
    }
    Ok(Message {
        header: Header {
            kind,
            request_id: read_u64(bytes, 8)?,
            generation: read_u64(bytes, 24)?,
        },
        payload: &bytes[HEADER_LEN..],
    })
}

fn read_u32(bytes: &[u8], offset: usize) -> Result<u32, String> {
    let word = bytes
        .get(offset..offset + 4)
        .ok_or("truncated POD or bridge header")?;
    Ok(u32::from_le_bytes([word[0], word[1], word[2], word[3]]))
}

fn read_u64(bytes: &[u8], offset: usize) -> Result<u64, String> {
    let word = bytes
        .get(offset..offset + 8)
        .ok_or("truncated bridge header")?;
    Ok(u64::from_le_bytes([
        word[0], word[1], word[2], word[3], word[4], word[5], word[6], word[7],
    ]))
}

const MAX_DEPTH: usize = 16;
/// Maximum recursively visited POD records, including container descriptors.
/// Registry replies also have separate object and byte limits.
pub const MAX_POD_RECORDS: usize = 32_768;

/// Validate exactly one aligned SPA POD, including its trailing padding.
///
/// Admits portable primitive values, fixed primitive arrays/choices, structs,
/// objects and sequences. Pointer, file-descriptor and unknown types are
/// rejected at every nesting level. Padding bytes have no semantic meaning.
/// The root counts as depth one; at most 32,768 POD records/child descriptors are
/// visited. Packed primitive array elements do not require recursive visits.
/// String bodies contain UTF-8 and end in NUL. Earlier NUL bytes are valid
/// for native fixed-capacity `SPA_POD_Stringn` values and remain unchanged.
/// Native `Pod::as_bytes` omits outer padding; its caller must append alignment
/// padding before validating or sending those snapshots.
pub fn validate_pod(bytes: &[u8]) -> Result<(), String> {
    let consumed = validate_record(bytes, 1, &mut 0)?;
    if consumed != bytes.len() {
        return Err("trailing POD bytes".into());
    }
    Ok(())
}

fn count_record(records: &mut usize) -> Result<(), String> {
    *records += 1;
    if *records > MAX_POD_RECORDS {
        return Err("POD record limit exceeded".into());
    }
    Ok(())
}

fn fixed_size(kind: u32) -> Option<usize> {
    match kind {
        1 => Some(0),               // None
        2 | 3 | 4 | 6 => Some(4),   // Bool, Id, Int, Float
        5 | 7 | 10 | 11 => Some(8), // Long, Double, Rectangle, Fraction
        _ => None,
    }
}

fn validate_record(bytes: &[u8], depth: usize, records: &mut usize) -> Result<usize, String> {
    if depth > MAX_DEPTH {
        return Err("POD nesting limit exceeded".into());
    }
    count_record(records)?;
    let size = read_u32(bytes, 0)? as usize;
    let kind = read_u32(bytes, 4)?;
    let end = 8usize.checked_add(size).ok_or("POD size overflow")?;
    let aligned = end.checked_add(7).ok_or("POD size overflow")? & !7;
    if aligned > bytes.len() {
        return Err("truncated POD body or padding".into());
    }
    let body = &bytes[8..end];
    if let Some(expected) = fixed_size(kind) {
        if body.len() != expected {
            return Err("invalid POD primitive size".into());
        }
    } else {
        match kind {
            8 => {
                if body.last() != Some(&0) {
                    return Err("unterminated POD string".into());
                }
                let text = &body[..body.len() - 1];
                if std::str::from_utf8(text).is_err() {
                    return Err("invalid POD string".into());
                }
            }
            9 => {}                                            // Bytes
            13 => validate_values(body, false, records)?,      // Array
            14 => validate_children(body, 0, depth, records)?, // Struct
            15 | 16 => {
                // Object type/id or sequence unit/padding, then records with
                // property key/flags or control offset/type preceding each POD.
                if body.len() < 8 {
                    return Err("truncated POD container header".into());
                }
                validate_children(&body[8..], 8, depth, records)?;
            }
            19 => validate_values(body, true, records)?, // Choice
            _ => return Err("unsupported or process-local POD type".into()),
        }
    }
    Ok(aligned)
}

fn validate_children(
    mut bytes: &[u8],
    prefix: usize,
    depth: usize,
    records: &mut usize,
) -> Result<(), String> {
    while !bytes.is_empty() {
        let value = bytes.get(prefix..).ok_or("truncated POD entry")?;
        let consumed = validate_record(value, depth + 1, records)?;
        bytes = &bytes[prefix + consumed..];
    }
    Ok(())
}

fn validate_values(body: &[u8], choice: bool, records: &mut usize) -> Result<(), String> {
    let offset = if choice { 8 } else { 0 };
    let child_size = read_u32(body, offset)? as usize;
    let child_type = read_u32(body, offset + 4)?;
    count_record(records)?;
    let expected = fixed_size(child_type).ok_or("unsupported POD element type")?;
    if child_size != expected {
        return Err("invalid POD element size".into());
    }
    let values = &body[offset + 8..];
    if child_size == 0 {
        if choice || !values.is_empty() {
            return Err("invalid zero-size POD elements".into());
        }
        return Ok(());
    }
    if !values.len().is_multiple_of(child_size) {
        return Err("partial POD element".into());
    }
    if choice {
        let minimum = match read_u32(body, 0)? {
            0 | 3 | 4 => 1, // None, Enum, Flags
            1 => 3,         // Range
            2 => 4,         // Step
            _ => return Err("unknown POD choice kind".into()),
        };
        if values.len() / child_size < minimum {
            return Err("missing POD choice values".into());
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "bridge_protocol_tests.rs"]
mod tests;
