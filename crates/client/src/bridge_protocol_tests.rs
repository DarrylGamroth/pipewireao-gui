use super::*;

// Test fixtures only: production payloads use the owner's SPA serializer.
fn pod(kind: u32, body: &[u8]) -> Vec<u8> {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&(body.len() as u32).to_le_bytes());
    bytes.extend_from_slice(&kind.to_le_bytes());
    bytes.extend_from_slice(body);
    bytes.resize((bytes.len() + 7) & !7, 0);
    bytes
}

fn values(kind: u32, size: u32, bytes: &[u8]) -> Vec<u8> {
    let mut body = size.to_le_bytes().to_vec();
    body.extend_from_slice(&kind.to_le_bytes());
    body.extend_from_slice(bytes);
    body
}

fn header() -> Header {
    Header {
        kind: Kind::Sample,
        request_id: (1 << 53) + 17,
        generation: u64::MAX - 2,
    }
}

#[test]
fn envelope_roundtrip_preserves_ids_and_exact_payload() {
    let payload = [0, 255, 128, 2, 3];
    let bytes = encode(header(), &payload, payload.len()).unwrap();
    assert_eq!(&bytes[..8], b"PWAO\x05\0\x07\0");
    assert_eq!(&bytes[8..16], &header().request_id.to_le_bytes());
    let decoded = decode(&bytes, payload.len()).unwrap();
    assert_eq!(decoded.header, header());
    assert_eq!(decoded.payload, payload);
    assert_eq!(decoded.payload.as_ptr(), bytes[HEADER_LEN..].as_ptr());
    for kind in 1..=8 {
        let mut h = header();
        h.kind = Kind::try_from(kind).unwrap();
        assert_eq!(decode(&encode(h, &[], 0).unwrap(), 0).unwrap().header, h);
    }
}

#[test]
fn envelope_rejects_truncation_extra_bytes_and_payload_bounds() {
    let mut bytes = encode(header(), &[1, 2, 3], 3).unwrap();
    for end in 0..bytes.len() {
        assert!(decode(&bytes[..end], 3).is_err(), "prefix {end}");
    }
    assert!(encode(header(), &[1, 2, 3], 2).is_err());
    assert!(decode(&bytes, 2).is_err());
    bytes.push(4);
    assert!(decode(&bytes, 4).is_err());
    bytes[16..20].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(decode(&bytes, usize::MAX).is_err());
}

#[test]
fn envelope_rejects_magic_version_kind_and_reserved_flags() {
    let good = encode(header(), &[], 0).unwrap();
    for (offset, value) in [
        (0, b'X'),
        (4, 1),
        (4, 2),
        (4, 3),
        (6, 0),
        (20, 1),
        (23, 128),
    ] {
        let mut bytes = good.clone();
        bytes[offset] = value;
        assert!(decode(&bytes, 0).is_err(), "offset {offset}");
    }
}

#[test]
fn admits_portable_primitives_and_exact_numeric_bits() {
    for (kind, size) in [
        (1, 0),
        (2, 4),
        (3, 4),
        (4, 4),
        (5, 8),
        (6, 4),
        (7, 8),
        (10, 8),
        (11, 8),
    ] {
        let bytes = pod(kind, &vec![255; size]);
        validate_pod(&bytes).unwrap();
        assert!(validate_pod(&pod(kind, &vec![0; size + 1])).is_err());
    }
    validate_pod(&pod(8, b"name\0")).unwrap();
    validate_pod(&pod(8, b"\0")).unwrap();
    validate_pod(&pod(9, &[0, 255, 128])).unwrap();
    assert!(validate_pod(&pod(8, b"name")).is_err());
    assert!(validate_pod(&pod(8, &[])).is_err());
    validate_pod(&pod(8, b"before\0after\0")).unwrap();
    assert!(validate_pod(&pod(8, &[255, 0])).is_err());
    assert!(validate_pod(&pod(8, b"valid\0\xff\0")).is_err());
    validate_pod(&pod(8, "\u{03bb}\0".as_bytes())).unwrap();

    // Includes a NaN payload and negative zero; validation does not rewrite.
    let bits = [0x7fc0_0011u32, 0x8000_0000u32];
    let raw: Vec<_> = bits.into_iter().flat_map(u32::to_le_bytes).collect();
    let bytes = pod(13, &values(6, 4, &raw));
    validate_pod(&bytes).unwrap();
    let frame = encode(header(), &bytes, bytes.len()).unwrap();
    assert_eq!(decode(&frame, bytes.len()).unwrap().payload, bytes);
}

#[test]
fn validates_array_shapes_without_limiting_sample_element_count() {
    validate_pod(&pod(13, &values(6, 4, &vec![0; 20_000]))).unwrap();
    validate_pod(&pod(13, &values(1, 0, &[]))).unwrap();
    for body in [
        values(6, 8, &[0; 8]),
        values(6, 4, &[0; 3]),
        values(1, 0, &[0]),
    ] {
        assert!(validate_pod(&pod(13, &body)).is_err());
    }
}

#[test]
fn validates_choice_shapes_and_minimum_values() {
    for (kind, count) in [(0u32, 1), (1, 3), (2, 4), (3, 1), (4, 1)] {
        let mut body = kind.to_le_bytes().to_vec();
        body.extend_from_slice(&0u32.to_le_bytes());
        body.extend_from_slice(&values(4, 4, &vec![0; count * 4]));
        validate_pod(&pod(19, &body)).unwrap();
        body.truncate(body.len() - 4);
        assert!(validate_pod(&pod(19, &body)).is_err());
    }
    let mut none = vec![0; 8];
    none.extend_from_slice(&values(1, 0, &[]));
    assert!(validate_pod(&pod(19, &none)).is_err());
    let mut unknown = 5u32.to_le_bytes().to_vec();
    unknown.extend_from_slice(&[0; 4]);
    unknown.extend_from_slice(&values(4, 4, &[0; 4]));
    assert!(validate_pod(&pod(19, &unknown)).is_err());
}

#[test]
fn validates_object_sequence_and_struct_record_boundaries() {
    let integer = pod(4, &[0; 4]);
    let text = pod(8, b"value\0");
    let structure = pod(14, &[integer.clone(), text.clone()].concat());
    validate_pod(&structure).unwrap();
    for kind in [15, 16] {
        let mut body = vec![0; 8];
        body.extend_from_slice(&[0; 8]);
        body.extend_from_slice(&structure);
        body.extend_from_slice(&[0; 8]);
        body.extend_from_slice(&text);
        validate_pod(&pod(kind, &body)).unwrap();
        body.push(0);
        assert!(validate_pod(&pod(kind, &body)).is_err());
        assert!(validate_pod(&pod(kind, &[0; 7])).is_err());
    }
    let mut missing_padding = integer[..12].to_vec();
    missing_padding.extend_from_slice(&text);
    assert!(validate_pod(&pod(14, &missing_padding)).is_err());
}

#[test]
fn rejects_process_handles_and_unknown_types_at_every_container_boundary() {
    for kind in [0, 12, 17, 18, 20, u32::MAX] {
        let forbidden = pod(kind, &[0; 8]);
        assert!(validate_pod(&forbidden).is_err());
        assert!(validate_pod(&pod(14, &forbidden)).is_err());
        for container in [15, 16] {
            let mut body = vec![0; 16];
            body.extend_from_slice(&forbidden);
            assert!(validate_pod(&pod(container, &body)).is_err());
        }
        assert!(validate_pod(&pod(13, &values(kind, 8, &[0; 8]))).is_err());
        let mut choice = vec![0; 8];
        choice.extend_from_slice(&values(kind, 8, &[0; 8]));
        assert!(validate_pod(&pod(19, &choice)).is_err());
    }
}

#[test]
fn rejects_pod_truncation_trailing_bytes_and_forged_lengths() {
    let bytes = pod(14, &pod(8, b"value\0"));
    for end in 0..bytes.len() {
        assert!(validate_pod(&bytes[..end]).is_err(), "prefix {end}");
    }
    let mut extra = bytes.clone();
    extra.push(0);
    assert!(validate_pod(&extra).is_err());
    let mut oversized = bytes;
    oversized[..4].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(validate_pod(&oversized).is_err());
    // Nonzero padding is valid SPA padding and is left intact.
    let mut padding = pod(4, &[0; 4]);
    padding[12..].fill(255);
    validate_pod(&padding).unwrap();
}

#[test]
fn rejects_depth_and_record_bombs_at_documented_limits() {
    let mut nested = pod(1, &[]);
    for _ in 1..MAX_DEPTH {
        nested = pod(14, &nested);
    }
    validate_pod(&nested).unwrap();
    assert!(validate_pod(&pod(14, &nested)).is_err());

    let child = pod(1, &[]);
    let mut body = child.repeat(MAX_POD_RECORDS - 1);
    validate_pod(&pod(14, &body)).unwrap();
    body.extend_from_slice(&child);
    assert!(validate_pod(&pod(14, &body)).is_err());
}

#[test]
fn validates_owner_serialized_session_fixture() {
    validate_pod(include_bytes!(
        "../../../tests/data/native-session/record.pod"
    ))
    .unwrap();
}

#[test]
fn validates_literal_layouts_from_owner_value_serializer() {
    // Independent byte fixtures derived from libspa/src/pod/serialize.rs:
    // write_pod, StructPodSerializer::end, ObjectPodSerializer::end and
    // serialize_choice. These do not use the test POD fixture builder.
    // Actual native serializer roundtrips belong to native adapter tests.
    const INT_12: &[u8] = &[4, 0, 0, 0, 4, 0, 0, 0, 12, 0, 0, 0, 0, 0, 0, 0];
    const STRUCT: &[u8] = &[
        32, 0, 0, 0, 14, 0, 0, 0, 4, 0, 0, 0, 4, 0, 0, 0, 12, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0, 8,
        0, 0, 0, b'x', 0, 0, 0, 0, 0, 0, 0,
    ];
    const OBJECT: &[u8] = &[
        32, 0, 0, 0, 15, 0, 0, 0, 2, 0, 4, 0, 0, 0, 0, 0, // Props type, object id
        1, 0, 0, 0, 0, 0, 0, 0, // property key, flags
        4, 0, 0, 0, 4, 0, 0, 0, 12, 0, 0, 0, 0, 0, 0, 0,
    ];
    const RANGE: &[u8] = &[
        28, 0, 0, 0, 19, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, // Range, flags
        4, 0, 0, 0, 4, 0, 0, 0, // Int child descriptor
        12, 0, 0, 0, 0, 0, 0, 0, 24, 0, 0, 0, 0, 0, 0, 0,
    ];
    for bytes in [INT_12, STRUCT, OBJECT, RANGE] {
        validate_pod(bytes).unwrap();
    }
}

#[test]
fn accepts_fixed_capacity_spa_strings_without_rewriting_the_body() {
    // SPA_POD_Stringn(buffer, capacity) copies the complete fixed-size buffer
    // and appends a NUL. Native clockDevice/clockInterface Props use this form.
    let bytes = pod(8, b"clock\0\0\0\0");
    validate_pod(&bytes).unwrap();
    let encoded = encode(header(), &bytes, bytes.len()).unwrap();
    assert_eq!(decode(&encoded, bytes.len()).unwrap().payload, bytes);
}
