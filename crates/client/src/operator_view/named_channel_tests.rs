use super::*;
use serde_json::{Value, json};
use std::num::NonZeroUsize;

fn document(selection: Value) -> Value {
    let mut view = json!({
        "kind": "time_series", "id": "measurements", "title": "Measurements",
        "source": {"node_name": "producer", "media_name": "values"},
        "expected_schema": "owner/scalars/1"
    });
    view.as_object_mut()
        .unwrap()
        .extend(selection.as_object().unwrap().clone());
    json!({"schema_version": 11, "view": [view]})
}

fn parse(value: &Value) -> Result<OperatorViewDocument, ConfigError> {
    parse_and_validate(
        &value.to_string(),
        ConfigLimits {
            max_views: NonZeroUsize::new(8).unwrap(),
            max_identifier_bytes: NonZeroUsize::new(96).unwrap(),
            max_title_bytes: NonZeroUsize::new(160).unwrap(),
        },
    )
}

#[test]
fn named_configuration_omits_positions_labels_and_units_and_round_trips() {
    for selection in [
        json!({"channel_names": ["first_value", "second_value"]}),
        json!({"xy_channels": ["first_value", "second_value"], "xy_equal_axes": true}),
    ] {
        let document = parse(&document(selection)).unwrap();
        let OperatorViewSpec::TimeSeries(spec) = &document.views()[0] else {
            panic!("time series")
        };
        assert_eq!(
            spec.named_channels().unwrap(),
            ["first_value", "second_value"]
        );
        assert!(spec.channels.is_empty());
        assert!(spec.units.is_empty());
        assert!(spec.xy_axes.is_none());
        assert_eq!(spec.channel_count(), 2);
        assert_eq!(spec.y_axis_title, "Value");
        let encoded = serde_json::to_value(spec).unwrap();
        let decoded: TimeSeriesView = serde_json::from_value(encoded).unwrap();
        assert_eq!(*spec, decoded);
    }
}

#[test]
fn named_configuration_rejects_ambiguous_and_invalid_bindings() {
    for selection in [
        json!({"channel_names": []}),
        json!({"channel_names": ["first_value", "first_value"]}),
        json!({"channel_names": ["First_value"]}),
        json!({"channel_names": ["first-value"]}),
        json!({"channel_names": ["first_value"], "xy_equal_axes": false}),
        json!({"channel_names": ["first_value"], "xy_channels": ["first_value", "second_value"]}),
        json!({"channel_names": ["first_value"], "channels": [{"index": 0, "title": "Guessed"}]}),
        json!({"channel_names": ["first_value"], "units": "guessed unit"}),
        json!({"xy_channels": ["first_value", "first_value"]}),
        json!({"xy_channels": ["first_value"]}),
        json!({"xy_channels": ["first_value", "second_value", "third_value"]}),
        json!({"xy_channels": ["first_value", "second_value"], "xy_axes": {
            "x_index": 0, "y_index": 1, "x_axis_title": "X", "y_axis_title": "Y",
            "x_units": "unit", "y_units": "unit"
        }}),
        json!({"channel_names": vec!["v"; 65]}),
        json!({"channel_names": ["v".repeat(256)]}),
    ] {
        assert!(parse(&document(selection.clone())).is_err(), "{selection}");
    }
}

#[test]
fn named_configuration_keeps_exact_source_schema_and_time_contract() {
    let mut value = document(json!({"channel_names": ["first_value"]}));
    for (key, invalid) in [
        ("expected_schema", json!("")),
        ("history_capacity", json!(0)),
        ("sample_period_seconds", json!(0)),
        ("channel_names", json!([""])),
    ] {
        let mut changed = value.clone();
        changed["view"][0][key] = invalid;
        assert!(parse(&changed).is_err(), "{key}");
    }
    value["view"][0]["sample_period_seconds"] = json!(0.002);
    value["view"][0]["history_capacity"] = json!(32);
    assert!(parse(&value).is_ok());
}

#[test]
fn maintained_waveform_and_xy_examples_declare_named_selections() {
    for source in [
        include_str!("../../../../config/time-series.example.yaml"),
        include_str!("../../../../config/xy-plot.example.yaml"),
    ] {
        let value: Value = serde_yaml_ng::from_str(source).unwrap();
        let document = parse(&value).unwrap();
        let OperatorViewSpec::TimeSeries(spec) = &document.views()[0] else {
            panic!("time series")
        };
        assert!(spec.named_channels().is_some());
        assert!(spec.channels.is_empty());
        assert!(spec.units.is_empty());
    }
}
