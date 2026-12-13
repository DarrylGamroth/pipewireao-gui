use super::*;
use crate::bridge_pod::encode;
use crate::client::{FloatConstraint, IntegerConstraint, PropertyRole, PropertyVisibility};

fn property(key: u32, value: Value) -> Property {
    Property {
        key,
        flags: 0,
        value,
    }
}

fn object_bytes(type_: u32, id: u32, properties: Vec<Property>) -> Vec<u8> {
    encode(&Value::Object {
        type_,
        id,
        properties,
    })
    .unwrap()
}

fn info(type_: Value, mut metadata: Vec<Property>) -> PropInfoSnapshot {
    metadata.push(property(SPA_PROP_INFO_type, type_));
    parse_prop_info(&object_bytes(
        SPA_TYPE_OBJECT_PropInfo,
        SPA_PARAM_PropInfo,
        metadata,
    ))
    .unwrap()
}

fn named(name: &str) -> Vec<Property> {
    vec![
        property(SPA_PROP_INFO_name, Value::String(name.into())),
        property(SPA_PROP_INFO_params, Value::Bool(true)),
    ]
}

#[test]
fn owner_readonly_flags_and_disabled_named_params_are_preserved() {
    for (flags, params, writable) in [(0, true, true), (1, true, false), (0, false, false)] {
        let bytes = object_bytes(
            SPA_TYPE_OBJECT_PropInfo,
            SPA_PARAM_PropInfo,
            vec![
                property(SPA_PROP_INFO_name, Value::String("gain".into())),
                property(SPA_PROP_INFO_params, Value::Bool(params)),
                Property {
                    key: SPA_PROP_INFO_type,
                    flags,
                    value: Value::Float(1.0),
                },
            ],
        );
        assert_eq!(parse_prop_info(&bytes).unwrap().writable, writable);
    }
}

fn props(fields: Vec<Value>) -> Vec<u8> {
    object_bytes(
        SPA_TYPE_OBJECT_Props,
        SPA_PARAM_Props,
        vec![property(SPA_PROP_params, Value::Struct(fields))],
    )
}

#[test]
fn channel_transport_reserved_metadata_has_a_separate_utf8_byte_limit() {
    use crate::client::{MAX_NDARRAY_CHANNELS_BYTES, NDARRAY_CHANNELS_PROPERTY};
    for (name, text, available) in [
        ("ordinary", "é".repeat(2048), true),
        ("ordinary", "é".repeat(2048) + "x", false),
        (NDARRAY_CHANNELS_PROPERTY, "é".repeat(8192), true),
        (NDARRAY_CHANNELS_PROPERTY, "é".repeat(8192) + "x", false),
        ("pipewireao.ndarray.channels.extra", "x".repeat(4097), false),
    ] {
        let values = parse_props_params(&[(
            0,
            props(vec![
                Value::String(name.into()),
                Value::String(text.clone()),
            ]),
        )])
        .unwrap();
        assert_eq!(
            values[name],
            if available {
                ObservedPropertyValue::Value(PropertyValue::String(text))
            } else {
                ObservedPropertyValue::Unavailable
            }
        );
    }
    assert_eq!(MAX_NDARRAY_CHANNELS_BYTES, 16384);
}

#[test]
fn projects_observed_scalars_and_marks_unsupported_or_duplicates_unavailable() {
    let bytes = props(vec![
        Value::String("full-width".into()),
        Value::Long(i64::MIN),
        Value::String("float".into()),
        Value::Float(0.25),
        Value::String("boolean".into()),
        Value::Bool(true),
        Value::String("text".into()),
        Value::String("λ".into()),
        Value::String("bad-float".into()),
        Value::Double(f64::NAN),
        Value::String("array".into()),
        Value::Array {
            child_type: 4,
            child_size: 4,
            values: vec![0; 4],
        },
        Value::String("duplicate".into()),
        Value::Int(1),
        Value::String("duplicate".into()),
        Value::Int(2),
    ]);
    let values = parse_props_params(&[(0, bytes)]).unwrap();
    assert_eq!(
        values["full-width"],
        ObservedPropertyValue::Value(PropertyValue::Integer(i64::MIN))
    );
    assert_eq!(
        values["float"],
        ObservedPropertyValue::Value(PropertyValue::Float(0.25))
    );
    assert_eq!(
        values["boolean"],
        ObservedPropertyValue::Value(PropertyValue::Boolean(true))
    );
    assert_eq!(
        values["text"],
        ObservedPropertyValue::Value(PropertyValue::String("λ".into()))
    );
    for name in ["bad-float", "array", "duplicate"] {
        assert_eq!(values[name], ObservedPropertyValue::Unavailable);
    }
}

#[test]
fn rejects_observation_limits_and_malformed_name_value_pairs() {
    let good = props(vec![Value::String("n".into()), Value::Int(1)]);
    assert!(parse_props_params(&[(0, good.clone()), (0, good.clone())]).is_err());
    assert!(parse_props_params(&vec![(0, good); MAX_PROPS_RECORDS + 1]).is_err());
    assert!(parse_props_params(&[(0, vec![0; MAX_PROPS_BYTES + 1])]).is_err());
    for fields in [
        vec![Value::String("n".into())],
        vec![Value::Int(1), Value::Int(2)],
        vec![Value::String("\n".into()), Value::Int(2)],
    ] {
        assert!(parse_props_params(&[(0, props(fields))]).is_err());
    }
    assert!(
        parse_props_params(&[(
            0,
            props(
                (0..MAX_PROPS_PARAMS + 1)
                    .flat_map(|n| [Value::String(format!("n{n}")), Value::Int(1)])
                    .collect()
            )
        )])
        .is_err()
    );
}

#[test]
fn preserves_presentation_enumeration_and_owner_writability() {
    let mut metadata = named("genicam.TriggerMode");
    metadata.extend([
        property(
            SPA_PROP_INFO_description,
            Value::String("Trigger mode".into()),
        ),
        property(
            SPA_PROP_INFO_group,
            Value::String("/Acquisition//Trigger/".into()),
        ),
        property(SPA_PROP_INFO_visibility, Value::String("eXpErT".into())),
        property(
            SPA_PROP_INFO_labels,
            Value::Struct(vec![
                Value::Int(0),
                Value::String("Off".into()),
                Value::Int(1),
                Value::String("On".into()),
            ]),
        ),
    ]);
    let info = info(
        Value::Choice {
            kind: 3,
            flags: 0,
            child_type: 4,
            child_size: 4,
            values: [0_i32, 0, 1]
                .into_iter()
                .flat_map(i32::to_le_bytes)
                .collect(),
        },
        metadata,
    );
    assert_eq!(info.key, PropertyKey::Name("genicam.TriggerMode".into()));
    assert_eq!(info.name, "genicam.TriggerMode");
    assert_eq!(info.display_name.as_deref(), Some("TriggerMode"));
    assert_eq!(
        info.group,
        Some(vec!["Acquisition".into(), "Trigger".into()])
    );
    assert_eq!(info.visibility, Some(PropertyVisibility::Expert));
    assert!(info.writable);
    assert_eq!(
        info.shape,
        PropertyShape::Enumeration {
            default: 0,
            choices: vec![
                EnumerationChoice {
                    value: 0,
                    label: "Off".into()
                },
                EnumerationChoice {
                    value: 1,
                    label: "On".into()
                }
            ]
        }
    );
    let values = parse_props(
        &props(vec![Value::String(info.name.clone()), Value::Int(1)]),
        std::slice::from_ref(&info),
    )
    .unwrap();
    assert_eq!(values[&info.key], PropertyValue::Enumeration(1));
    let command = info_from_command();
    assert_eq!(command.role, PropertyRole::MomentaryCommand);
    assert!(command.writable);
}

fn info_from_command() -> PropInfoSnapshot {
    info(Value::Bool(false), named("genicam-command.Reset"))
}

#[test]
fn preserves_integer_and_float_storage_and_constraints() {
    let integer = info(
        Value::Choice {
            kind: 2,
            flags: 0,
            child_type: 5,
            child_size: 8,
            values: [9_007_199_254_740_993_i64, i64::MIN, i64::MAX, 1]
                .into_iter()
                .flat_map(i64::to_le_bytes)
                .collect(),
        },
        vec![property(SPA_PROP_INFO_id, Value::Id(0x1000001))],
    );
    assert_eq!(integer.name, "0x01000001");
    assert_eq!(
        integer.shape,
        PropertyShape::Integer {
            storage: IntegerStorage::Long,
            constraint: IntegerConstraint {
                default: 9_007_199_254_740_993,
                minimum: Some(i64::MIN),
                maximum: Some(i64::MAX),
                step: Some(1)
            }
        }
    );
    let float = info(
        Value::Choice {
            kind: 1,
            flags: 0,
            child_type: 6,
            child_size: 4,
            values: [0.5_f32, -1.0, 1.0]
                .into_iter()
                .flat_map(f32::to_le_bytes)
                .collect(),
        },
        named("gain"),
    );
    assert_eq!(
        float.shape,
        PropertyShape::Float {
            storage: FloatStorage::Float,
            constraint: FloatConstraint {
                default: 0.5,
                minimum: Some(-1.0),
                maximum: Some(1.0),
                step: None
            }
        }
    );
    let bytes = object_bytes(
        SPA_TYPE_OBJECT_Props,
        SPA_PARAM_Props,
        vec![property(0x1000001, Value::Long(i64::MAX))],
    );
    assert_eq!(
        parse_props(&bytes, std::slice::from_ref(&integer)).unwrap()[&integer.key],
        PropertyValue::Integer(i64::MAX)
    );
    assert!(
        parse_props(
            &props(vec![
                Value::String("gain".into()),
                Value::String("wrong type".into())
            ]),
            &[float]
        )
        .is_err()
    );
}

#[test]
fn rejects_unsupported_property_types_without_inventing_a_shape() {
    for value in [
        Value::Bytes(vec![]),
        Value::Double(f64::NAN),
        Value::Choice {
            kind: 1,
            flags: 0,
            child_type: 2,
            child_size: 4,
            values: vec![0; 12],
        },
    ] {
        let mut metadata = named("unsupported");
        metadata.push(property(SPA_PROP_INFO_type, value));
        assert!(
            parse_prop_info(&object_bytes(
                SPA_TYPE_OBJECT_PropInfo,
                SPA_PARAM_PropInfo,
                metadata
            ))
            .is_err()
        );
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn spa_abi_ids_match_native_owner_bindings() {
    use pipewire::spa::sys;
    for (portable, native) in [
        (SPA_TYPE_OBJECT_PropInfo, sys::SPA_TYPE_OBJECT_PropInfo),
        (SPA_TYPE_OBJECT_Props, sys::SPA_TYPE_OBJECT_Props),
        (SPA_PARAM_PropInfo, sys::SPA_PARAM_PropInfo),
        (SPA_PARAM_Props, sys::SPA_PARAM_Props),
        (SPA_PROP_params, sys::SPA_PROP_params),
        (SPA_PROP_INFO_id, sys::SPA_PROP_INFO_id),
        (SPA_PROP_INFO_name, sys::SPA_PROP_INFO_name),
        (SPA_PROP_INFO_type, sys::SPA_PROP_INFO_type),
        (SPA_PROP_INFO_labels, sys::SPA_PROP_INFO_labels),
        (SPA_PROP_INFO_params, sys::SPA_PROP_INFO_params),
        (SPA_PROP_INFO_description, sys::SPA_PROP_INFO_description),
        (SPA_PROP_INFO_group, sys::SPA_PROP_INFO_group),
        (SPA_PROP_INFO_visibility, sys::SPA_PROP_INFO_visibility),
        (SPA_PROP_INFO_displayName, sys::SPA_PROP_INFO_displayName),
    ] {
        assert_eq!(portable, native);
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn projects_owner_serialized_prop_info() {
    use pipewire::spa::{
        self,
        pod::{Object, Property, Value as NativeValue, serialize::PodSerializer},
    };
    let native = NativeValue::Object(Object {
        type_: spa::sys::SPA_TYPE_OBJECT_PropInfo,
        id: spa::sys::SPA_PARAM_PropInfo,
        properties: vec![
            Property::new(
                spa::sys::SPA_PROP_INFO_name,
                NativeValue::String("genicam.Gain".into()),
            ),
            Property::new(spa::sys::SPA_PROP_INFO_params, NativeValue::Bool(true)),
            Property::new(spa::sys::SPA_PROP_INFO_type, NativeValue::Double(1.25)),
            Property::new(
                spa::sys::SPA_PROP_INFO_displayName,
                NativeValue::String("Sensor gain".into()),
            ),
            Property::new(
                spa::sys::SPA_PROP_INFO_visibility,
                NativeValue::String("Guru".into()),
            ),
        ],
    });
    let bytes = PodSerializer::serialize(std::io::Cursor::new(Vec::new()), &native)
        .unwrap()
        .0
        .into_inner();
    let projected = parse_prop_info(&bytes).unwrap();
    assert_eq!(projected.key, PropertyKey::Name("genicam.Gain".into()));
    assert_eq!(projected.display_name.as_deref(), Some("Sensor gain"));
    assert_eq!(projected.visibility, Some(PropertyVisibility::Guru));
    assert_eq!(
        projected.shape,
        PropertyShape::Float {
            storage: FloatStorage::Double,
            constraint: FloatConstraint {
                default: 1.25,
                minimum: None,
                maximum: None,
                step: None
            }
        }
    );
    assert!(projected.writable);
}
