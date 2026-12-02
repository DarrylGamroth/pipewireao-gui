use super::*;

fn record(index: u32, fields: Vec<Value>) -> (u32, Vec<u8>) {
    let object = Object {
        type_: spa::sys::SPA_TYPE_OBJECT_Props,
        id: spa::sys::SPA_PARAM_Props,
        properties: vec![Property::new(
            spa::sys::SPA_PROP_params,
            Value::Struct(fields),
        )],
    };
    (
        index,
        PodSerializer::serialize(Cursor::new(Vec::new()), &Value::Object(object))
            .unwrap()
            .0
            .into_inner(),
    )
}

#[test]
fn named_props_accept_only_bounded_observed_scalar_values() {
    for (native, expected) in [
        (Value::Bool(true), PropertyValue::Boolean(true)),
        (Value::Int(-2), PropertyValue::Integer(-2)),
        (Value::Long(i64::MAX), PropertyValue::Integer(i64::MAX)),
        (Value::Float(0.5), PropertyValue::Float(0.5)),
        (Value::Double(0.25), PropertyValue::Float(0.25)),
        (
            Value::String("ready".into()),
            PropertyValue::String("ready".into()),
        ),
    ] {
        let params =
            parse_props_params(&[record(0, vec![Value::String("key".into()), native])]).unwrap();
        assert_eq!(
            params.get("key"),
            Some(&ObservedPropertyValue::Value(expected))
        );
    }
    for unsupported in [
        Value::Double(f64::NAN),
        Value::Float(f32::INFINITY),
        Value::Struct(vec![]),
        Value::String("x".repeat(MAX_PARAM_STRING_BYTES + 1)),
        Value::String("line\nbreak".into()),
    ] {
        let params =
            parse_props_params(&[record(0, vec![Value::String("key".into()), unsupported])])
                .unwrap();
        assert_eq!(params.get("key"), Some(&ObservedPropertyValue::Unavailable));
    }
}

#[test]
fn duplicate_names_stay_unavailable_within_or_across_records() {
    let a = || vec![Value::String("duplicate".into()), Value::Bool(true)];
    for records in [
        vec![record(0, [a(), a()].concat())],
        vec![record(0, a()), record(1, a())],
    ] {
        let params = parse_props_params(&records).unwrap();
        assert_eq!(
            params.get("duplicate"),
            Some(&ObservedPropertyValue::Unavailable)
        );
    }
}

#[test]
fn malformed_names_and_bounded_payloads_invalidate_the_projection() {
    for fields in [
        vec![Value::String("unpaired".into())],
        vec![Value::Int(1), Value::Bool(true)],
        vec![Value::String("bad\nname".into()), Value::Bool(true)],
        vec![Value::String(" ".into()), Value::Bool(true)],
        vec![
            Value::String("x".repeat(MAX_PARAM_NAME_BYTES + 1)),
            Value::Bool(true),
        ],
        (0..=MAX_PROPS_PARAMS)
            .flat_map(|i| [Value::String(format!("key{i}")), Value::Bool(true)])
            .collect(),
    ] {
        assert!(parse_props_params(&[record(0, fields)]).is_err());
    }
    assert!(parse_props_params(&[(0, vec![0; MAX_PROPS_BYTES + 1])]).is_err());
    assert!(
        parse_props_params(
            &(0..=MAX_PROPS_RECORDS as u32)
                .map(|i| record(i, vec![]))
                .collect::<Vec<_>>()
        )
        .is_err()
    );
    assert!(parse_props_params(&[record(0, vec![]), record(0, vec![])]).is_err());
    assert!(parse_props_params(&[(0, vec![0])]).is_err());
    assert!(parse_props_params(&[]).unwrap().is_empty());
}
