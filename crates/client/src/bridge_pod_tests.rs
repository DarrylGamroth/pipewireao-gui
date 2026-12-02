use super::*;

#[test]
fn preserves_full_width_integers_and_float_bits() {
    for value in [i64::MIN, -1, (1_i64 << 53) + 17, i64::MAX] {
        let bytes = encode(&Value::Long(value)).unwrap();
        assert_eq!(&bytes[8..16], &value.to_le_bytes());
        assert_eq!(decode(&bytes).unwrap(), Value::Long(value));
    }
    for bits in [0x7fc0_0011_u32, 0x8000_0000, 0x7f80_0000, 1] {
        let bytes = encode(&Value::Float(f32::from_bits(bits))).unwrap();
        let Value::Float(value) = decode(&bytes).unwrap() else {
            panic!()
        };
        assert_eq!(value.to_bits(), bits);
        assert_eq!(encode(&Value::Float(value)).unwrap(), bytes);
    }
    for bits in [0x7ff8_0000_0000_0011_u64, 0x8000_0000_0000_0000, 1] {
        let bytes = encode(&Value::Double(f64::from_bits(bits))).unwrap();
        let Value::Double(value) = decode(&bytes).unwrap() else {
            panic!()
        };
        assert_eq!(value.to_bits(), bits);
    }
}

#[test]
fn roundtrips_nested_portable_values_and_raw_packed_elements() {
    let value = Value::Object {
        type_: 0x40002,
        id: 2,
        properties: vec![Property {
            key: 0x80001,
            flags: 0x15,
            value: Value::Struct(vec![
                Value::None,
                Value::Bool(true),
                Value::Id(u32::MAX),
                Value::Int(-3),
                Value::String("λ".into()),
                Value::Bytes(vec![0, 255, 128]),
                Value::Array {
                    child_type: 5,
                    child_size: 8,
                    values: u64::MAX.to_le_bytes().to_vec(),
                },
                Value::Choice {
                    kind: 1,
                    flags: 7,
                    child_type: 4,
                    child_size: 4,
                    values: [3_i32, -10, 20]
                        .into_iter()
                        .flat_map(i32::to_le_bytes)
                        .collect(),
                },
                Value::Opaque {
                    kind: 10,
                    body: vec![255; 8],
                },
                Value::Opaque {
                    kind: 11,
                    body: vec![1; 8],
                },
                Value::Opaque {
                    kind: 16,
                    body: vec![0; 8],
                },
            ]),
        }],
    };
    assert_eq!(decode(&encode(&value).unwrap()).unwrap(), value);
}

#[test]
fn rejects_malformed_truncated_process_local_and_excessive_nesting() {
    let bytes = encode(&Value::String("abc".into())).unwrap();
    for end in 0..bytes.len() {
        assert!(decode(&bytes[..end]).is_err());
    }
    let mut bytes = bytes;
    bytes[4..8].copy_from_slice(&17_u32.to_le_bytes());
    assert!(decode(&bytes).is_err());
    assert!(
        encode(&Value::Opaque {
            kind: 17,
            body: vec![0; 16]
        })
        .is_err()
    );
    assert!(
        encode(&Value::Array {
            child_type: 5,
            child_size: 4,
            values: vec![0; 8]
        })
        .is_err()
    );
    assert!(
        encode(&Value::Choice {
            kind: 1,
            flags: 0,
            child_type: 4,
            child_size: 4,
            values: vec![0; 8]
        })
        .is_err()
    );
    let mut nested = Value::None;
    for _ in 0..16 {
        nested = Value::Struct(vec![nested]);
    }
    assert!(encode(&nested).is_err());
    assert!(
        encode(&Value::Struct(vec![
            Value::None;
            crate::bridge_protocol::MAX_POD_RECORDS
        ]))
        .is_err()
    );
}

#[test]
fn fixed_capacity_strings_decode_to_first_nul() {
    let mut bytes = 10_u32.to_le_bytes().to_vec();
    bytes.extend_from_slice(&8_u32.to_le_bytes());
    bytes.extend_from_slice(b"name\0tail\0");
    bytes.resize(24, 0);
    assert_eq!(decode(&bytes).unwrap(), Value::String("name".into()));
    assert!(encode(&Value::String("name\0tail".into())).is_err());
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn matches_owner_serializer_for_scalar_object_and_choice() {
    use pipewire::spa::pod::{
        ChoiceValue, Object, Property as NativeProperty, Value as NativeValue,
        serialize::PodSerializer,
    };
    use pipewire::spa::utils::{Choice, ChoiceEnum, ChoiceFlags};
    let native = NativeValue::Object(Object {
        type_: pipewire::spa::sys::SPA_TYPE_OBJECT_Props,
        id: pipewire::spa::sys::SPA_PARAM_Props,
        properties: vec![NativeProperty::new(
            pipewire::spa::sys::SPA_PROP_params,
            NativeValue::Struct(vec![
                NativeValue::String("full-width".into()),
                NativeValue::Long(-1),
                NativeValue::Choice(ChoiceValue::Int(Choice(
                    ChoiceFlags::empty(),
                    ChoiceEnum::Step {
                        default: 4,
                        min: 0,
                        max: 16,
                        step: 2,
                    },
                ))),
            ]),
        )],
    });
    let bytes = PodSerializer::serialize(std::io::Cursor::new(Vec::new()), &native)
        .unwrap()
        .0
        .into_inner();
    let value = decode(&bytes).unwrap();
    assert_eq!(encode(&value).unwrap(), bytes);
    let Value::Object {
        type_,
        id,
        properties,
    } = value
    else {
        panic!()
    };
    assert_eq!((type_, id), (0x40002, 2));
    let Value::Struct(fields) = &properties[0].value else {
        panic!()
    };
    assert_eq!(fields[1], Value::Long(-1));
    assert_eq!(
        fields[2],
        Value::Choice {
            kind: 2,
            flags: 0,
            child_type: 4,
            child_size: 4,
            values: [4_i32, 0, 16, 2]
                .into_iter()
                .flat_map(i32::to_le_bytes)
                .collect()
        }
    );
}
