//! Behavioral regressions for source-owned channel metadata and saved name preferences.

use super::*;
use crate::{
    client::{
        ConnectionGeneration, NDARRAY_CHANNELS_PROPERTY, NdArrayElementType, NodeSnapshot,
        ObservedPropertyValue, PortDirection, PortSnapshot, PropertyValue, SampleBytes,
        SampleHeader,
    },
    operator_view::{ConfigLimits, OperatorViewSpec, parse_and_validate},
    test_ui::HeadlessContext as _,
};
use serde_json::{Value, json};
use std::{collections::BTreeMap, num::NonZeroUsize, sync::Arc};

fn spec(xy: bool) -> TimeSeriesView {
    let config = format!(
        r#"schema_version: 11
view:
- id: channels
  kind: time_series
  title: Source channels
  expected_schema: test/scalars/1
  units: configured unit
  y_axis_title: Configured values
  history_capacity: 4
  channels: [{{index: 0, title: Configured first}}, {{index: 1, title: Configured second}}]
  source: {{node_name: producer, media_name: measurements}}
{}"#,
        if xy {
            "  xy_axes: {x_index: 0, y_index: 1, x_axis_title: Configured X, y_axis_title: Configured Y, x_units: configured X unit, y_units: configured Y unit}"
        } else {
            ""
        }
    );
    let limits = ConfigLimits {
        max_views: NonZeroUsize::new(4).unwrap(),
        max_identifier_bytes: NonZeroUsize::new(96).unwrap(),
        max_title_bytes: NonZeroUsize::new(160).unwrap(),
    };
    let document = parse_and_validate(&config, limits).unwrap();
    let OperatorViewSpec::TimeSeries(spec) = document.views()[0].clone() else {
        panic!("expected scalar history view")
    };
    spec
}

fn catalog(swapped: bool) -> Value {
    json!({"version":1,"outputs":[{
        "port":"values", "schema":"test/scalars/1", "element_type":18,
        "layout":1, "shape":[2], "channels":[
            {"name":"first_value","index":usize::from(swapped),"title":"Published first","units":"source count"},
            {"name":"second_value","index":usize::from(!swapped),"title":"Published second","units":null}
        ]
    }]})
}

fn named_spec(xy: bool) -> TimeSeriesView {
    let mut spec = spec(xy);
    spec.channels.clear();
    spec.units.clear();
    spec.xy_axes = None;
    if xy {
        spec.xy_channels = Some(["first_value".into(), "second_value".into()]);
        spec.xy_equal_axes = Some(true);
    } else {
        spec.channel_names = Some(vec!["first_value".into(), "second_value".into()]);
    }
    spec
}

#[test]
fn configured_names_resolve_positions_titles_and_units_from_node_information() {
    for xy in [false, true] {
        let spec = named_spec(xy);
        let mut panel = TimeSeriesPanel::new(&spec);
        let mut current = snapshot(1, 1, false);
        Arc::make_mut(&mut current.nodes[0].info_properties)
            .insert(NDARRAY_CHANNELS_PROPERTY.into(), catalog(true).to_string());
        panel.update(&current, &spec);
        assert!(panel.error.is_none(), "{:?}", panel.error);
        assert_eq!(panel.channels(&spec)[0].index, 1);
        assert_eq!(panel.channels(&spec)[0].title, "Published first");
        assert_eq!(panel.channel_units(1, &spec), "source count");
        assert_eq!(panel.history.back().unwrap().values, [5.0, 2.0]);
        assert_eq!(panel.presentation.selected_channels, [true, true]);
        assert_eq!(panel.axes(&spec).is_some(), xy);
        if xy {
            let axes = panel.axes(&spec).unwrap();
            assert_eq!((axes.x_index, axes.y_index), (1, 0));
            assert_eq!(axes.x_axis_title, "Published first");
            assert!(axes.equal_axes);
        }
    }
}

#[test]
fn configured_names_never_fall_back_to_raw_indices_or_saved_meaning() {
    for xy in [false, true] {
        let spec = named_spec(xy);
        let mut panel = TimeSeriesPanel::new(&spec);
        let mut current = snapshot(1, 1, false);
        panel.update(&current, &spec);
        assert!(panel.history.is_empty());
        assert!(panel.error.is_some());
        let context = egui::Context::default();
        let output = context.run_test_ui(egui::RawInput::default(), |ui| {
            panel.channel_settings(ui, &spec);
            panel.xy_settings(ui, &spec);
        });
        let labels = painted_text(&output);
        assert!(!labels.contains("source index"), "{labels}");
        assert!(!labels.contains("Configured first"), "{labels}");
        let mut missing = catalog(false);
        missing["outputs"][0]["channels"][1]["name"] = json!("unselected_value");
        publish(&mut current, &missing);
        panel.update(&current, &spec);
        assert!(panel.history.is_empty());
        assert!(panel.error.as_deref().unwrap().contains("second_value"));

        publish(&mut current, &catalog(false));
        panel.update(&current, &spec);
        assert!(panel.error.is_none(), "{:?}", panel.error);
        let saved = panel.presentation();
        assert!(saved.channels.is_none());
        assert!(saved.units.is_none());
        assert!(saved.xy_axes.is_none());
        let mut restored = TimeSeriesPanel::new(&spec);
        assert!(restored.restore(&saved, &spec));
        restored.update(&snapshot(2, 1, false), &spec);
        assert!(restored.history.is_empty());
        restored.update(&snapshot(2, 1, true), &spec);
        assert_eq!(restored.history.len(), 1);

        let mut raw_saved = TimeSeriesPanel::new(&self::spec(xy)).presentation();
        raw_saved.channel_names = None;
        assert!(!restored.restore(&raw_saved, &spec));
    }
}

#[test]
fn returning_to_named_configuration_restores_selection_count_without_a_frame() {
    let spec = named_spec(false);
    let mut panel = TimeSeriesPanel::new(&spec);
    let mut current = snapshot(1, 1, false);
    panel.select_source(
        Some(SourceMatchCriteria {
            name: "producer".into(),
            media_name: "measurements".into(),
            media_class: "Data/Source".into(),
        }),
        &spec,
        &current,
    );
    assert_eq!(panel.presentation.selected_channels, [true]);
    current.ndarray_frames.clear();
    panel.select_source(None, &spec, &current);
    assert_eq!(panel.presentation.selected_channels, [true, true]);
    assert_eq!(
        panel.presentation.channel_names.as_deref().unwrap(),
        ["first_value", "second_value"]
    );
    assert!(panel.history.is_empty());
    panel.update(&snapshot(1, 2, true), &spec);
    assert_eq!(panel.history.len(), 1);
}

fn publish(snapshot: &mut ClientSnapshot, catalog: &Value) {
    snapshot.nodes[0].props_params = Some(Arc::new(BTreeMap::from([(
        NDARRAY_CHANNELS_PROPERTY.into(),
        ObservedPropertyValue::Value(PropertyValue::String(catalog.to_string())),
    )])));
    snapshot.graph_revision += 1;
}

fn snapshot(generation: u64, revision: u64, described: bool) -> ClientSnapshot {
    let generation = ConnectionGeneration(generation);
    let source = NodeIdentity::with_object_serial(generation, 10, Some(100));
    let mut snapshot = ClientSnapshot {
        connection_generation: Some(generation),
        connection_status: ConnectionStatus::Connected,
        graph_revision: 1,
        nodes: vec![NodeSnapshot {
            identity: Some(source),
            name: "producer".into(),
            media_name: "measurements".into(),
            media_class: "Data/Source".into(),
            ..NodeSnapshot::default()
        }],
        ports: vec![PortSnapshot {
            id: 20,
            object_serial: Some(200),
            node_id: 10,
            name: "values".into(),
            direction: PortDirection::Output,
        }],
        ..ClientSnapshot::default()
    };
    snapshot.ndarray_frames.insert(
        source,
        NdArrayFrameSnapshot {
            metadata_records: Vec::new(),
            trigger_classification: None,
            optical_classification: None,
            acquisition: None,
            source,
            sample_revision: revision,
            header: Some(SampleHeader {
                sequence: revision,
                flags: 0,
                offset: 0,
                timestamp_nanoseconds: Some(revision as i64 * 1_000_000),
                discontinuity: false,
                corrupted: false,
            }),
            native_shape: vec![2],
            native_rank: 1,
            rows: 1,
            columns: 2,
            element_type: NdArrayElementType::F32Le,
            layout: NdArrayLayout::RowMajor,
            schema: "test/scalars/1".into(),
            bytes: Arc::new(SampleBytes::new(
                [2.0f32, 5.0]
                    .into_iter()
                    .flat_map(f32::to_le_bytes)
                    .collect(),
            )),
        },
    );
    if described {
        publish(&mut snapshot, &catalog(false));
    }
    snapshot
}

fn painted_text(output: &egui::FullOutput) -> String {
    fn text(shape: &egui::Shape) -> String {
        match shape {
            egui::Shape::Text(text) => text.galley.text().to_owned(),
            egui::Shape::Vec(shapes) => shapes.iter().map(text).collect::<Vec<_>>().join("\n"),
            _ => String::new(),
        }
    }
    output
        .shapes
        .iter()
        .map(|shape| text(&shape.shape))
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn source_titles_and_units_override_configured_labels_without_converting_values() {
    let spec = spec(false);
    let mut panel = TimeSeriesPanel::new(&spec);
    panel.update(&snapshot(1, 1, true), &spec);
    assert!(panel.error.is_none(), "{:?}", panel.error);
    assert_eq!(panel.channels(&spec)[0].title, "Published first");
    assert_eq!(panel.channels(&spec)[1].title, "Published second");
    assert_eq!(panel.channel_units(0, &spec), "source count");
    assert_eq!(panel.channel_units(1, &spec), "units not published");
    assert_eq!(panel.history.back().unwrap().values, [2.0, 5.0]);
    assert_eq!(
        panel.presentation().channel_names,
        Some(vec!["first_value".into(), "second_value".into()])
    );
    for (visible, expected) in [
        ([true, true], "mixed units"),
        ([true, false], "source count"),
        ([false, true], "units not published"),
        ([false, false], "mixed units"),
    ] {
        panel.presentation.selected_channels = visible.to_vec();
        let MeasurementAxes::Time { y_unit, .. } = panel.measurement_plot(&spec).unwrap().axes
        else {
            panic!("expected a time-series plot");
        };
        assert_eq!(y_unit.label(), expected);
    }
}

#[test]
fn detector_units_use_adu_in_configured_and_source_published_series() {
    let mut configured = spec(false);
    configured.expected_schema = crate::schemas::PYRAMID_PUPIL_FLUX_ADU_F64_V1.into();
    configured.units = "ADC counts".into();
    let panel = TimeSeriesPanel::new(&configured);
    assert_eq!(panel.units(&configured), "ADU per exposure");

    let spec = spec(false);
    let mut metadata = catalog(false);
    metadata["outputs"][0]["channels"][0]["units"] = json!("ADC counts per exposure");
    metadata["outputs"][0]["channels"][1]["units"] = json!("ADU per exposure");
    let mut current = snapshot(1, 1, true);
    publish(&mut current, &metadata);
    let mut panel = TimeSeriesPanel::new(&spec);
    panel.update(&current, &spec);
    assert!(panel.error.is_none(), "{:?}", panel.error);
    assert_eq!(panel.units(&spec), "ADU per exposure");
    assert_eq!(panel.channel_units(0, &spec), "ADU per exposure");
    assert_eq!(panel.history.back().unwrap().values, [2.0, 5.0]);
    assert_eq!(
        panel.source_channels.as_ref().unwrap().channels[0]
            .units
            .as_deref(),
        Some("ADC counts per exposure")
    );
}

#[test]
fn named_xy_settings_show_owner_choices_and_read_only_units() {
    let spec = spec(true);
    let mut panel = TimeSeriesPanel::new(&spec);
    panel.update(&snapshot(1, 1, true), &spec);
    let context = egui::Context::default();
    context.enable_accesskit();
    let output = context.run_test_ui(egui::RawInput::default(), |ui| panel.xy_settings(ui, &spec));
    let labels = painted_text(&output);
    for expected in [
        "X channel",
        "Y channel",
        "Published first",
        "Published second",
        "source count",
    ] {
        assert!(labels.contains(expected), "missing {expected}: {labels}");
    }
    assert!(!labels.contains("source index"), "{labels}");
    assert!(!labels.contains("Configured X"), "{labels}");
    let tree = output.platform_output.accesskit_update.unwrap();
    assert!(tree.nodes.iter().all(|(_, node)| !matches!(
        node.role(),
        egui::accesskit::Role::TextInput | egui::accesskit::Role::SpinButton
    )));
}

#[test]
fn catalog_changes_require_reload_and_fresh_connections_remap_names() {
    let spec = spec(true);
    let mut panel = TimeSeriesPanel::new(&spec);
    let mut current = snapshot(1, 1, true);
    panel.update(&current, &spec);
    publish(&mut current, &catalog(true));
    panel.update(&current, &spec);
    assert!(panel.history.is_empty());
    assert!(panel.error.is_some());
    panel.update(&current, &spec);
    assert!(
        panel.history.is_empty(),
        "changed source cannot auto-accept itself"
    );
    panel.reset_input();
    panel.update(&current, &spec);
    assert!(panel.error.is_none(), "{:?}", panel.error);
    assert_eq!(panel.channels(&spec)[0].index, 1);
    assert_eq!(panel.history.back().unwrap().values, [5.0, 2.0]);

    panel.update(&ClientSnapshot::default(), &spec);
    assert!(panel.history.is_empty());
    assert!(panel.source_channels.is_none());
    panel.update(&snapshot(2, 1, true), &spec);
    assert!(panel.error.is_none(), "{:?}", panel.error);
    assert_eq!(panel.channels(&spec)[0].index, 0);
    assert_eq!(panel.history.back().unwrap().values, [2.0, 5.0]);
}

#[test]
fn source_or_catalog_removal_and_malformed_replacement_never_reuse_labels() {
    let spec = spec(false);
    for case in 0..3 {
        let mut current = snapshot(1, 1, true);
        let mut panel = TimeSeriesPanel::new(&spec);
        panel.update(&current, &spec);
        match case {
            0 => current.nodes.clear(),
            1 => current.nodes[0].props_params = None,
            _ => publish(&mut current, &json!({"version":999,"outputs":[]})),
        }
        current.graph_revision += 1;
        panel.update(&current, &spec);
        assert!(panel.history.is_empty(), "case {case}");
        assert!(panel.source_channels.is_none(), "case {case}");
        assert!(panel.error.is_some(), "case {case}");
    }
}

#[test]
fn unrelated_catalog_does_not_change_legacy_numeric_observation() {
    let spec = spec(false);
    let mut panel = TimeSeriesPanel::new(&spec);
    let mut raw = snapshot(1, 1, false);
    // Legacy owned samples do not require the newer descriptor route identities.
    raw.connection_generation = None;
    raw.ports.clear();
    let legacy = NodeIdentity::new(ConnectionGeneration(1), 10);
    raw.nodes[0].identity = Some(legacy);
    let mut sample = raw.ndarray_frames.pop_first().unwrap().1;
    sample.source = legacy;
    raw.ndarray_frames.insert(legacy, sample);
    panel.update(&raw, &spec);
    assert_eq!(panel.history.len(), 1);
    let mut unrelated = NodeSnapshot {
        identity: Some(NodeIdentity::new(ConnectionGeneration(1), 99)),
        name: "unrelated".into(),
        ..NodeSnapshot::default()
    };
    unrelated.props_params = snapshot(1, 1, true).nodes[0].props_params.clone();
    raw.nodes.push(unrelated);
    raw.graph_revision += 1;
    let sample = raw.ndarray_frames.get_mut(&legacy).unwrap();
    sample.sample_revision = 2;
    sample.header.as_mut().unwrap().sequence = 2;
    sample.header.as_mut().unwrap().timestamp_nanoseconds = Some(2_000_000);
    panel.update(&raw, &spec);
    assert!(panel.error.is_none(), "{:?}", panel.error);
    assert_eq!(panel.history.len(), 2);
    assert!(panel.source_channels.is_none());
    assert!(panel.presentation().channel_names.is_none());
    assert_eq!(panel.channels(&spec)[0].title, "Configured first");
}

#[test]
fn named_preferences_save_only_names_and_restore_255_byte_owner_text_fresh() {
    let spec = spec(true);
    let title = "T".repeat(255);
    let units = "U".repeat(255);
    let mut metadata = catalog(false);
    metadata["outputs"][0]["channels"][0]["title"] = json!(title);
    metadata["outputs"][0]["channels"][0]["units"] = json!(units);
    let mut current = snapshot(1, 1, true);
    publish(&mut current, &metadata);
    let mut panel = TimeSeriesPanel::new(&spec);
    panel.update(&current, &spec);
    assert!(panel.error.is_none(), "{:?}", panel.error);
    assert_eq!(panel.channels(&spec)[0].title, title);
    assert_eq!(panel.channel_units(0, &spec), units);
    let saved = panel.presentation();
    assert!(
        saved.channels.is_none(),
        "owner positions and labels must remain ephemeral"
    );
    assert!(
        saved.xy_axes.is_none(),
        "owner axis positions and labels must remain ephemeral"
    );
    assert!(saved.units.is_none());
    assert_eq!(
        saved.xy_channels,
        Some(["first_value".into(), "second_value".into()])
    );
    let encoded = serde_json::to_string(&saved).unwrap();
    assert!(!encoded.contains(&title));
    assert!(!encoded.contains(&units));
    let decoded: TimeSeriesPresentation = serde_json::from_str(&encoded).unwrap();
    let mut restored = TimeSeriesPanel::new(&spec);
    assert!(restored.restore(&decoded, &spec));
    assert!(restored.source_channels.is_none());
    assert!(restored.history.is_empty());
    restored.update(&snapshot(2, 1, false), &spec);
    assert!(restored.error.is_some());
    assert!(restored.history.is_empty());
    let mut fresh = snapshot(2, 1, true);
    metadata["outputs"][0]["channels"][0]["title"] = json!("F".repeat(255));
    publish(&mut fresh, &metadata);
    restored.update(&fresh, &spec);
    assert!(restored.error.is_none(), "{:?}", restored.error);
    assert_eq!(restored.channels(&spec)[0].title, "F".repeat(255));
    assert_eq!(restored.history.len(), 1);
}

#[test]
fn unavailable_saved_name_never_falls_back_to_a_configured_position() {
    let spec = spec(false);
    let mut panel = TimeSeriesPanel::new(&spec);
    panel.update(&snapshot(1, 1, true), &spec);
    let mut saved = panel.presentation();
    saved.channel_names.as_mut().unwrap()[0] = "missing_channel".into();
    let mut restored = TimeSeriesPanel::new(&spec);
    assert!(restored.restore(&saved, &spec));
    restored.update(&snapshot(2, 1, true), &spec);
    assert!(restored.history.is_empty());
    assert!(restored.error.as_ref().unwrap().contains("missing_channel"));
    assert!(restored.source_channels.is_none());
}

#[test]
fn exploratory_partial_catalog_initializes_from_published_channels() {
    let spec = spec(true);
    let mut snapshot = snapshot(7, 1, true);
    let mut description = catalog(false);
    description["outputs"][0]["shape"] = json!([8]);
    description["outputs"][0]["channels"][0]["index"] = json!(6);
    description["outputs"][0]["channels"][1]["index"] = json!(7);
    publish(&mut snapshot, &description);
    let frame = snapshot.ndarray_frames.values_mut().next().unwrap();
    frame.native_shape = vec![8];
    frame.columns = 8;
    frame.bytes = Arc::new(SampleBytes::new(
        (0..8)
            .flat_map(|value| (value as f32).to_le_bytes())
            .collect(),
    ));
    let mut panel = TimeSeriesPanel::new(&spec);
    let mut waiting = snapshot.clone();
    waiting.ndarray_frames.clear();
    panel.select_source(
        Some(crate::client::SourceMatchCriteria::from_node(
            &snapshot.nodes[0],
        )),
        &spec,
        &waiting,
    );
    panel.set_xy_autoscale(&spec, false);
    assert!(panel.set_xy_range([[-1., 1.]; 2]));
    panel.update(&snapshot, &spec);
    assert!(panel.xy_range(&spec).is_none());
    assert!(panel.error.is_none(), "{:?}", panel.error);
    assert_eq!(
        panel
            .channels(&spec)
            .iter()
            .map(|channel| channel.index)
            .collect::<Vec<_>>(),
        vec![6, 7]
    );
    assert_eq!(panel.history.back().unwrap().values, vec![6.0, 7.0]);
    assert_eq!(
        panel.presentation().xy_channels,
        Some(["first_value".into(), "second_value".into()])
    );
    let mut configured = TimeSeriesPanel::new(&spec);
    configured.update(&snapshot, &spec);
    assert!(
        configured
            .error
            .as_deref()
            .unwrap()
            .contains("configured channel")
    );
}

#[test]
fn missing_observation_waits_then_revalidates_without_requiring_reload() {
    let spec = spec(true);
    let mut panel = TimeSeriesPanel::new(&spec);
    let mut first = snapshot(7, 1, true);
    panel.update(&first, &spec);
    assert_eq!(panel.history.len(), 1);
    first.ndarray_frames.clear();
    panel.update(&first, &spec);
    assert!(panel.history.is_empty());
    assert!(!panel.channels_changed);
    let fresh = snapshot(7, 2, true);
    panel.update(&fresh, &spec);
    assert!(panel.error.is_none(), "{:?}", panel.error);
    assert_eq!(panel.history.len(), 1);
    // Changes still fail closed once a current sample can validate the route.
    let mut changed = snapshot(7, 3, true);
    publish(&mut changed, &catalog(true));
    panel.update(&changed, &spec);
    assert!(panel.channels_changed);
    assert!(panel.history.is_empty());
}

#[test]
fn failed_adoption_remains_unavailable_on_cached_frames() {
    let spec = spec(false);
    let mut first = snapshot(7, 1, true);
    let mut description = catalog(false);
    description["outputs"][0]["channels"]
        .as_array_mut()
        .unwrap()
        .remove(0);
    publish(&mut first, &description);
    let mut panel = TimeSeriesPanel::new(&spec);
    panel.update(&first, &spec);
    assert!(
        panel
            .error
            .as_deref()
            .unwrap()
            .contains("configured channel")
    );
    let mut next = first.clone();
    let frame = next.ndarray_frames.values_mut().next().unwrap();
    frame.sample_revision += 1;
    frame.header.as_mut().unwrap().sequence += 1;
    frame.header.as_mut().unwrap().timestamp_nanoseconds = Some(2_000_000);
    panel.update(&next, &spec);
    assert!(panel.history.is_empty());
    assert!(
        panel
            .error
            .as_deref()
            .unwrap()
            .contains("configured channel")
    );
}

#[test]
fn configured_xy_titles_offer_channel_choices_before_source_metadata_arrives() {
    let spec = spec(true);
    let mut panel = TimeSeriesPanel::new(&spec);
    panel.update(&snapshot(1, 1, false), &spec);
    let context = egui::Context::default();
    context.enable_accesskit();
    let output = context.run_test_ui(egui::RawInput::default(), |ui| panel.xy_settings(ui, &spec));
    let labels = painted_text(&output);
    for expected in [
        "X channel",
        "Y channel",
        "Configured first",
        "Configured second",
    ] {
        assert!(labels.contains(expected), "{labels}");
    }
    assert!(!labels.contains("source index"), "{labels}");
    let tree = output.platform_output.accesskit_update.unwrap();
    assert_eq!(
        tree.nodes
            .iter()
            .filter(|(_, node)| node.role() == egui::accesskit::Role::ComboBox)
            .count(),
        2
    );
    assert!(
        tree.nodes
            .iter()
            .all(|(_, node)| node.role() != egui::accesskit::Role::SpinButton)
    );
    panel.update(&snapshot(1, 2, true), &spec);
    assert_eq!(panel.axes(&spec).unwrap().x_axis_title, "Published first");
    assert_eq!(
        panel.presentation().xy_channels.unwrap(),
        ["first_value", "second_value"]
    );
}

#[test]
fn replacing_xy_channels_drops_bounds_from_the_previous_pair() {
    let mut spec = spec(true);
    let axes = spec.xy_axes.as_mut().unwrap();
    axes.x_range = Some([-10., 10.]);
    axes.y_range = Some([-20., 20.]);
    for described in [false, true] {
        let mut panel = TimeSeriesPanel::new(&spec);
        panel.update(&snapshot(1, 1, described), &spec);
        let mut controls = ChartSettings {
            panel: &mut panel,
            spec: &spec,
        };
        controls.set_range([[-0.01, 0.01]; 2]).unwrap();
        if described {
            let [x, y] = controls.presentation().xy_channels.clone().unwrap();
            controls
                .set_named_channels(vec![x.clone(), y.clone()], Some([y, x]))
                .unwrap();
        } else {
            let mut axes = controls.axes().unwrap().clone();
            std::mem::swap(&mut axes.x_index, &mut axes.y_index);
            controls.set_axes(axes).unwrap();
        }
        assert_eq!(controls.range(), None);
        panel.update(&snapshot(1, 2, described), &spec);
        let mut controls = ChartSettings {
            panel: &mut panel,
            spec: &spec,
        };
        controls.activate(ChartSetting::Autoscale);
        assert_eq!(controls.range(), Some([[-5., 5.], [-2., 2.]]));
    }
}

#[test]
fn configured_xy_bounds_follow_the_published_pair_across_reordering() {
    let mut spec = spec(true);
    let configured = [[-10., 10.], [-20., 20.]];
    let axes = spec.xy_axes.as_mut().unwrap();
    axes.x_range = Some(configured[0]);
    axes.y_range = Some(configured[1]);
    let mut panel = TimeSeriesPanel::new(&spec);
    panel.update(&snapshot(1, 1, true), &spec);
    let mut next = snapshot(2, 2, true);
    let mut reordered = catalog(false);
    reordered["outputs"][0]["channels"][0]["index"] = json!(1);
    reordered["outputs"][0]["channels"][1]["index"] = json!(0);
    publish(&mut next, &reordered);
    let mut restored = TimeSeriesPanel::new(&spec);
    assert!(restored.restore(&panel.presentation(), &spec));
    restored.update(&next, &spec);
    assert_eq!(restored.axes(&spec).unwrap().x_index, 1);
    assert_eq!(restored.xy_range(&spec), Some(configured));

    // Older layouts stored the resolved names and inherited the configured range.
    let mut legacy = panel.presentation();
    legacy.xy_range = None;
    assert_eq!(legacy.xy_auto_scale, None);
    assert!(restored.restore(&legacy, &spec));
    restored.update(&snapshot(1, 1, true), &spec);
    assert_eq!(restored.xy_range(&spec), Some(configured));

    // After the swap this different named pair lands on the authored indices.
    let mut settings = ChartSettings {
        panel: &mut panel,
        spec: &spec,
    };
    let [x, y] = settings.presentation().xy_channels.clone().unwrap();
    settings
        .set_named_channels(vec![x.clone(), y.clone()], Some([y, x]))
        .unwrap();
    settings.activate(ChartSetting::Autoscale);
    assert!(restored.restore(&panel.presentation(), &spec));
    restored.update(&next, &spec);
    assert_eq!(restored.xy_range(&spec), Some([[-2., 2.], [-5., 5.]]));
}

#[test]
fn named_xy_preferences_keep_fixed_ranges_without_persisting_source_positions() {
    let spec = named_spec(true);
    let mut panel = TimeSeriesPanel::new(&spec);
    panel.update(&snapshot(1, 1, true), &spec);
    panel.presentation.xy_range = Some([[-1e-6, 1e-6], [-2e-6, 2e-6]]);
    panel.presentation.xy_auto_scale = Some(false);
    let saved = panel.presentation();
    assert!(saved.xy_axes.is_none());
    let saved = serde_json::from_str(&serde_json::to_string(&saved).unwrap()).unwrap();
    let mut restored = TimeSeriesPanel::new(&spec);
    assert!(restored.restore(&saved, &spec));
    assert_eq!(restored.xy_range(&spec), panel.xy_range(&spec));
    restored.update(&snapshot(2, 1, true), &spec);
    assert_eq!(
        restored.axes(&spec).unwrap().x_axis_title,
        "Published first"
    );
}
