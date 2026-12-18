use super::*;
use crate::client::PropertyValue;
use crate::test_ui::HeadlessContext as _;
use std::{collections::BTreeMap, num::NonZeroUsize, sync::Arc};

use crate::{
    client::{
        AdapterEvent, ClientAdapter, ClientModel, GraphSnapshot, PropInfoSnapshot, PropertyKey,
        PropertyRole, PropertyShape, PropsObservation, PropsObservationKind,
        SourceControlObservation,
    },
    operator_view::{ConfigLimits, OperatorViewSpec, parse_and_validate},
    simulated_adapter::SimulatedAdapter,
    view_panel::{ViewPanel, ViewPanelOptions},
};

const CONFIG: &str = r#"
schema_version: 11
view:
- id: "simulator"
  kind: "node_properties"
  title: "Simulator properties"
  source: { node_name: "simulator", media_name: "WFS" }
  properties: [
  { name: "aos.simulation.package", title: "Package" },
  { name: "pipewireao.source-snapshot.running", title: "Running" },
  { name: "missing", title: "Missing", units: "ns" },
  ]
  egui: { open_on_start: true }
"#;

fn limits() -> ConfigLimits {
    ConfigLimits {
        max_views: NonZeroUsize::new(8).unwrap(),
        max_identifier_bytes: NonZeroUsize::new(96).unwrap(),
        max_title_bytes: NonZeroUsize::new(160).unwrap(),
    }
}

fn view() -> ViewPanel {
    ViewPanel::from_document(&parse_and_validate(CONFIG, limits()).unwrap()).remove(0)
}

fn node(generation: u64, serial: u64) -> NodeSnapshot {
    NodeSnapshot {
        identity: Some(NodeIdentity::with_object_serial(
            ConnectionGeneration(generation),
            10,
            Some(serial),
        )),
        name: "simulator".into(),
        media_name: "WFS".into(),
        // This kind binds an exact node, independent of the video/ndarray media class.
        media_class: "Test/Node".into(),
        has_controls: true,
        props_params: Some(Arc::new(BTreeMap::from([(
            "pipewireao.source-snapshot.running".into(),
            ObservedPropertyValue::Value(PropertyValue::Boolean(true)),
        )]))),
        info_properties: Arc::new(BTreeMap::from([(
            "aos.simulation.package".into(),
            "AdaptiveOpticsSim".into(),
        )])),
        ..Default::default()
    }
}

fn running(source: NodeIdentity, value: bool) -> SourceControlObservation {
    let key = PropertyKey::Name("pipewireao.source-snapshot.running".into());
    SourceControlObservation {
        source,
        prop_info_revision: 1,
        properties: vec![PropInfoSnapshot {
            key: key.clone(),
            name: "pipewireao.source-snapshot.running".into(),
            display_name: None,
            description: None,
            group: None,
            visibility: None,
            shape: PropertyShape::Boolean { default: false },
            writable: true,
            role: PropertyRole::Value,
        }],
        props: Some(PropsObservation {
            revision: 1,
            kind: PropsObservationKind::CompleteSnapshot,
            values: BTreeMap::from([(key, PropertyValue::Boolean(value))]),
        }),
        diagnostic: None,
    }
}

fn graph(model: &mut ClientModel, generation: u64, revision: u64, nodes: Vec<NodeSnapshot>) {
    let mut adapter = SimulatedAdapter::default();
    let controls = nodes
        .iter()
        .filter_map(|node| node.identity.map(|source| running(source, true)))
        .collect();
    adapter.push_event(AdapterEvent::Graph {
        generation: ConnectionGeneration(generation),
        revision,
        snapshot: GraphSnapshot {
            connection_status: ConnectionStatus::Connected,
            nodes,
            controls,
            ..Default::default()
        },
    });
    for event in adapter.poll() {
        assert!(model.reduce_event(event).is_empty());
    }
    assert_eq!(adapter.request_count(), 0);
}

fn rendered(view: &mut ViewPanel, snapshot: &ClientSnapshot, content: PanelContent) -> Vec<String> {
    let context = egui::Context::default();
    let mut intents = vec![];
    let output = context.run_test_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1000.0, 900.0),
            )),
            ..Default::default()
        },
        |ui| {
            view.show_content(
                ui,
                snapshot,
                ViewPanelOptions {
                    show_tooltips: true,
                    direct_engineering_access: true,
                    content,
                },
                &mut intents,
            );
        },
    );
    view.request_observations(&mut intents);
    view.hide(&mut intents);
    assert!(
        intents.is_empty(),
        "read-only panel must never emit intents, including with engineering access enabled"
    );
    fn texts(shape: &egui::Shape, out: &mut Vec<String>) {
        match shape {
            egui::Shape::Text(text) => out.push(text.galley.text().into()),
            egui::Shape::Vec(shapes) => {
                for shape in shapes {
                    texts(shape, out);
                }
            }
            _ => {}
        }
    }
    let mut text = vec![];
    for shape in output.shapes {
        texts(&shape.shape, &mut text);
    }
    text
}

#[test]
fn node_properties_schema_is_closed_bounded_and_instance_owned() {
    let document = parse_and_validate(CONFIG, limits()).unwrap();
    let OperatorViewSpec::NodeProperties(spec) = &document.views()[0] else {
        panic!("kind");
    };
    assert_eq!(spec.properties[2].units.as_deref(), Some("ns"));
    for invalid in [
        CONFIG.replace("units: \"ns\"", "units: 2"),
        CONFIG.replace("title: \"Package\"", "title: \"Package\", writable: true"),
        CONFIG.replace("name: \"missing\"", "name: \"aos.simulation.package\""),
        CONFIG.replace("node_name: \"simulator\"", "node_name: \"\""),
        CONFIG.replace("title: \"Missing\"", "title: \"\""),
        CONFIG.replace("units: \"ns\"", "units: \"\\n\""),
        CONFIG.replace(
            "kind: \"node_properties\"",
            "kind: \"node_properties\"\ncomponent: \"fake\"",
        ),
    ] {
        assert!(parse_and_validate(&invalid, limits()).is_err(), "{invalid}");
    }
    let mut spec = spec.clone();
    for count in [0, 64, 65] {
        spec.properties = (0..count)
            .map(|n| crate::operator_view::NodePropertySpec {
                name: format!("key{n}"),
                title: "Field".into(),
                units: None,
            })
            .collect();
        // Exercise validation rather than relying on decoding errors.
        let mut value: serde_json::Value = serde_yaml_ng::from_str(CONFIG).unwrap();
        value["view"][0]["properties"] = serde_json::Value::Array(
            spec.properties
                .iter()
                .map(|field| {
                    serde_json::Value::Object(serde_json::Map::from_iter([
                        ("name".into(), field.name.clone().into()),
                        ("title".into(), field.title.clone().into()),
                    ]))
                })
                .collect(),
        );
        assert_eq!(
            parse_and_validate(&serde_yaml_ng::to_string(&value).unwrap(), limits()).is_ok(),
            count == 64
        );
    }
    let mut first = view();
    let mut second = view();
    let mut model = ClientModel::default();
    graph(&mut model, 1, 1, vec![node(1, 20)]);
    first.update(model.snapshot());
    // Binding state is local to each instance, never copied from another panel.
    assert_eq!(first.status(model.snapshot()), "Observed node properties");
    assert_eq!(
        second.status(model.snapshot()),
        "Node properties unavailable"
    );
    second.update(model.snapshot());
    assert_eq!(second.status(model.snapshot()), "Observed node properties");
}

#[test]
fn node_properties_projects_owned_observed_values_without_any_intents() {
    let mut panel = view();
    let mut model = ClientModel::default();
    graph(&mut model, 1, 1, vec![node(1, 20)]);
    panel.update(model.snapshot());
    assert!(!panel.supports_preview());
    panel.set_panel_preview(true);
    assert!(!panel.panel_preview);
    for content in [
        PanelContent::Combined,
        PanelContent::Display,
        PanelContent::Settings,
    ] {
        let text = rendered(&mut panel, model.snapshot(), content);
        if content != PanelContent::Settings {
            assert!(text.iter().any(|text| text == "AdaptiveOpticsSim"));
            assert!(text.iter().any(|text| text == "Yes"));
            assert!(text.iter().any(|text| text == "Unavailable"));
            assert!(
                text.iter()
                    .any(|text| text.contains("Last acknowledged snapshot"))
            );
            assert!(!text.iter().any(|text| text == "false")); // advertised default is not the observation
        }
    }
    assert!(model.reconcile_observations().is_empty());
}

#[test]
fn node_properties_rejects_lost_ambiguous_stale_and_replaced_identity() {
    for failure in [
        "missing",
        "duplicate",
        "serial",
        "generation",
        "no-serial",
        "disconnected",
    ] {
        let mut panel = view();
        let mut model = ClientModel::default();
        graph(&mut model, 1, 1, vec![node(1, 20)]);
        panel.update(model.snapshot());
        let mut nodes = vec![node(1, 20)];
        match failure {
            "missing" => nodes.clear(),
            "duplicate" => nodes.push(node(1, 21)),
            "serial" => nodes[0] = node(1, 21),
            "generation" => nodes[0] = node(2, 20),
            "no-serial" => nodes[0].identity.as_mut().unwrap().object_serial = None,
            "disconnected" => {}
            _ => unreachable!(),
        }
        graph(&mut model, 1, 2, nodes);
        if failure == "disconnected" {
            model.reduce_event(AdapterEvent::Disconnected {
                generation: ConnectionGeneration(1),
                diagnostic: None,
            });
        }
        panel.update(model.snapshot());
        assert_eq!(
            panel.status(model.snapshot()),
            "Node properties unavailable",
            "{failure}"
        );
        assert!(
            !rendered(&mut panel, model.snapshot(), PanelContent::Combined)
                .iter()
                .any(|text| text == "AdaptiveOpticsSim")
        );
        // A new connection may bind its exact unique serial.
        graph(&mut model, 2, 1, vec![node(2, 30)]);
        panel.update(model.snapshot());
        assert_eq!(panel.status(model.snapshot()), "Observed node properties");
    }
    let mut panel = view();
    let mut model = ClientModel::default();
    graph(&mut model, 1, 1, vec![node(1, 20)]);
    panel.update(model.snapshot());
    graph(&mut model, 1, 2, vec![node(1, 21)]);
    panel.update(model.snapshot());
    graph(&mut model, 1, 3, vec![node(1, 21)]);
    panel.update(model.snapshot());
    assert_eq!(
        panel.status(model.snapshot()),
        "Node properties unavailable"
    );
}

#[test]
fn node_properties_raw_params_do_not_depend_on_control_drafts_or_advertisements() {
    let mut model = ClientModel::default();
    graph(&mut model, 1, 1, vec![node(1, 20)]);
    let mut snapshot = model.snapshot().clone();
    let mut node = snapshot.nodes[0].clone();
    let name = "pipewireao.source-snapshot.running";
    assert_eq!(
        property_value(&snapshot, &node, name).as_deref(),
        Some("true")
    );
    let controls = snapshot.controls.get_mut(&node.identity.unwrap()).unwrap();
    controls.properties[0].observed = ObservedPropertyValue::Unknown;
    controls.properties.push(controls.properties[0].clone());
    // Repeated metadata for the same raw name is not a second value publisher.
    assert_eq!(
        property_value(&snapshot, &node, name).as_deref(),
        Some("true")
    );
    Arc::make_mut(node.props_params.as_mut().unwrap())
        .insert(name.into(), ObservedPropertyValue::Unavailable);
    assert_eq!(property_value(&snapshot, &node, name), None);
    Arc::make_mut(node.props_params.as_mut().unwrap()).insert(
        name.into(),
        ObservedPropertyValue::Value(PropertyValue::Boolean(false)),
    );
    Arc::make_mut(&mut node.info_properties).insert(name.into(), "true".into());
    assert_eq!(property_value(&snapshot, &node, name), None);
    Arc::make_mut(&mut node.info_properties)
        .insert("oversized".into(), "x".repeat(MAX_VALUE_BYTES + 1));
    assert_eq!(property_value(&snapshot, &node, "oversized"), None);
}

#[test]
fn numeric_advertised_values_remain_available_without_raw_named_params() {
    let mut model = ClientModel::default();
    graph(&mut model, 1, 1, vec![node(1, 20)]);
    let mut snapshot = model.snapshot().clone();
    let mut node = snapshot.nodes[0].clone();
    let name = "pipewireao.source-snapshot.running";
    node.props_params = Some(Arc::default());
    let controls = snapshot.controls.get_mut(&node.identity.unwrap()).unwrap();
    controls.properties[0].info.key = PropertyKey::Id(42);
    assert_eq!(
        property_value(&snapshot, &node, name).as_deref(),
        Some("true")
    );
    node.props_params = None;
    assert_eq!(property_value(&snapshot, &node, name), None);
    node.props_params = Some(Arc::new(BTreeMap::from([(
        name.into(),
        ObservedPropertyValue::Unavailable,
    )])));
    assert_eq!(property_value(&snapshot, &node, name), None);
    node.props_params = Some(Arc::default());
    let controls = snapshot.controls.get_mut(&node.identity.unwrap()).unwrap();
    controls.properties.push(controls.properties[0].clone());
    assert_eq!(property_value(&snapshot, &node, name), None);
}

const SPLIT_CONFIG: &str = r#"
schema_version: 11
view:
- id: "status"
  kind: "node_properties"
  title: "Status"
  source: { node_name: "simulator", media_name: "WFS" }
  properties: [{ name: "pipewireao.source-snapshot.running", title: "Running" }]
  settings_properties: [
  { name: "aos.simulation.package", title: "Plant" },
  { name: "missing", title: "Period", units: "ns" },
  ]
"#;

#[test]
fn node_properties_settings_fields_are_optional_strict_and_share_the_panel_budget() {
    let original = parse_and_validate(CONFIG, limits()).unwrap();
    let OperatorViewSpec::NodeProperties(original) = &original.views()[0] else {
        panic!("kind")
    };
    assert!(original.settings_properties.is_empty());
    let split = parse_and_validate(SPLIT_CONFIG, limits()).unwrap();
    let OperatorViewSpec::NodeProperties(split) = &split.views()[0] else {
        panic!("kind")
    };
    assert_eq!(split.properties.len(), 1);
    assert_eq!(split.settings_properties.len(), 2);
    assert_eq!(split.settings_properties[1].units.as_deref(), Some("ns"));
    for invalid in [
        SPLIT_CONFIG.replace("name: \"missing\"", "name: \"aos.simulation.package\""),
        SPLIT_CONFIG.replace(
            "name: \"missing\"",
            "name: \"pipewireao.source-snapshot.running\"",
        ),
        SPLIT_CONFIG.replace("name: \"missing\"", "name: \"\""),
        SPLIT_CONFIG.replace("name: \"missing\"", "name: 7"),
        SPLIT_CONFIG.replace("title: \"Plant\"", "title: \"\""),
        SPLIT_CONFIG.replace("title: \"Plant\"", &format!("title: {:?}", "x".repeat(161))),
        SPLIT_CONFIG.replace("units: \"ns\"", "units: 2"),
        SPLIT_CONFIG.replace("units: \"ns\"", "units: \"\\n\""),
        SPLIT_CONFIG.replace("title: \"Plant\"", "title: \"Plant\", writable: true"),
    ] {
        assert!(parse_and_validate(&invalid, limits()).is_err(), "{invalid}");
    }
    for count in [0, 63, 64] {
        let mut value: serde_json::Value = serde_yaml_ng::from_str(SPLIT_CONFIG).unwrap();
        value["view"][0]["settings_properties"] = serde_json::Value::Array(
            (0..count)
                .map(|i| {
                    serde_json::Value::Object(serde_json::Map::from_iter([
                        ("name".into(), format!("setting{i}").into()),
                        ("title".into(), "Setting".into()),
                    ]))
                })
                .collect(),
        );
        assert_eq!(
            parse_and_validate(&serde_yaml_ng::to_string(&value).unwrap(), limits()).is_ok(),
            count <= 63
        );
    }
    let mut value: serde_json::Value = serde_yaml_ng::from_str(SPLIT_CONFIG).unwrap();
    value["view"][0]["properties"] = serde_json::Value::Array(vec![]);
    assert!(parse_and_validate(&serde_yaml_ng::to_string(&value).unwrap(), limits()).is_err());
}

#[test]
fn node_properties_settings_fields_render_only_beside_status_and_keep_identity_details() {
    let document = parse_and_validate(SPLIT_CONFIG, limits()).unwrap();
    let mut panel = ViewPanel::from_document(&document).remove(0);
    let mut model = ClientModel::default();
    graph(&mut model, 1, 1, vec![node(1, 20)]);
    panel.update(model.snapshot());
    for content in [
        PanelContent::Display,
        PanelContent::Settings,
        PanelContent::Combined,
    ] {
        let text = rendered(&mut panel, model.snapshot(), content);
        assert_eq!(
            text.iter().any(|value| value == "Plant"),
            content != PanelContent::Display
        );
        assert_eq!(
            text.iter().any(|value| value == "AdaptiveOpticsSim"),
            content != PanelContent::Display
        );
        assert_eq!(
            text.iter().any(|value| value == "Unavailable"),
            content != PanelContent::Display
        );
        assert_eq!(
            text.iter().any(|value| value == "Configuration"),
            content != PanelContent::Display
        );
        assert_eq!(
            text.iter().any(|value| value == "Metadata"),
            content != PanelContent::Display
        );
        assert!(!text.iter().any(|value| value == "Object serial"));
        assert_eq!(
            text.iter().any(|value| value == "Details"),
            content != PanelContent::Display
        );
        assert_eq!(
            text.iter().any(|value| value == "Yes"),
            content != PanelContent::Settings
        );
        assert_eq!(
            text.iter()
                .any(|value| value.contains("Last acknowledged snapshot")),
            content != PanelContent::Settings
        );
    }
    assert!(model.reconcile_observations().is_empty());
}

fn simulator_config() -> String {
    CONFIG.replace(
        "  properties: [",
        r#"  simulator_settings: true
  settings_properties:
  - { name: "aos.simulation.configuration-sha256", title: "Config SHA-256" }
  - { name: "aos.simulation.calibration-identity", title: "Calibration" }
  properties: [
  { name: "pipewireao.source-snapshot.completed", title: "Acquisition completed" },
  { name: "pipewireao.source-snapshot.generation", title: "Generation" },
  { name: "pipewireao.source-snapshot.sequence", title: "Sequence" },"#,
    )
}

fn simulator() -> ViewPanel {
    ViewPanel::from_document(&parse_and_validate(&simulator_config(), limits()).unwrap()).remove(0)
}

fn simulator_source() -> NodeSnapshot {
    let mut source = node(1, 20);
    let info = Arc::make_mut(&mut source.info_properties);
    for (key, value) in [
        ("backend", "cpu"),
        ("model-period-ns", "500000"),
        ("exposure-ns", "250000"),
    ] {
        info.insert(format!("aos.simulation.{key}"), value.into());
    }
    let params = Arc::make_mut(source.props_params.as_mut().unwrap());
    for (key, value) in [
        ("instance", 123),
        ("result", 0),
        ("generation", 2),
        ("sequence", 25),
        ("completed-token", 5),
    ] {
        params.insert(
            format!("{SNAPSHOT_PREFIX}{key}"),
            ObservedPropertyValue::Value(PropertyValue::Integer(value)),
        );
    }
    params.insert(
        format!("{SNAPSHOT_PREFIX}completed"),
        ObservedPropertyValue::Value(PropertyValue::Boolean(false)),
    );
    source
}

#[test]
fn simulator_summary_and_settings_show_the_same_complete_digests() {
    let mut panel = simulator();
    let mut model = ClientModel::default();
    let mut source = simulator_source();
    let info = Arc::make_mut(&mut source.info_properties);
    let key = "aos.simulation.configuration-sha256";
    let raw = "AB".repeat(32);
    let configuration = format!("sha256:{}", raw.to_lowercase());
    let calibration = format!("sha256:{}", "01".repeat(32));
    info.insert(key.into(), raw.clone());
    info.insert(
        "aos.simulation.calibration-identity".into(),
        calibration.clone(),
    );
    graph(&mut model, 1, 1, vec![source]);
    panel.update(model.snapshot());
    let summary = panel.simulator_summary(model.snapshot()).unwrap();
    assert_eq!(
        summary.configuration,
        [
            ("Configuration".into(), configuration.clone()),
            ("Calibration".into(), calibration.clone()),
        ]
    );
    assert!(
        summary
            .details
            .contains(&("Acquisition completed".into(), "No".into()))
    );
    let text = rendered(&mut panel, model.snapshot(), PanelContent::Settings);
    for expected in ["Configuration", "Calibration", &configuration, &calibration] {
        assert!(text.iter().any(|line| line == expected), "{text:?}");
    }
    assert!(!text.iter().any(|line| line == "Config SHA-256"));
    assert_eq!(model.snapshot().nodes[0].info_properties[key], raw);
}

#[test]
fn simulator_projects_a_single_read_only_snapshot_and_scales_model_time() {
    let mut panel = simulator();
    assert!(panel.is_simulator());
    assert!(panel.simulator_settings_mut().is_none());
    assert!(!view().is_simulator());
    let mut model = ClientModel::default();
    assert_eq!(
        panel.simulator_summary(model.snapshot()).unwrap().status,
        "Simulator unavailable"
    );
    graph(&mut model, 1, 1, vec![simulator_source()]);
    panel.update(model.snapshot());
    let summary = panel.simulator_summary(model.snapshot()).unwrap();
    assert_eq!(summary.status, "Acquisition running");
    assert_eq!(
        summary.rows,
        [
            ("Sequence", "25".into()),
            ("Generation", "2".into()),
            ("Model time", "12.5 ms".into()),
            ("Model rate", "2 kHz".into()),
            ("Model period", "500 µs".into()),
            ("Exposure", "250 µs".into()),
            ("Est. progress", "—".into()),
            ("Est. real time", "—".into()),
            ("Backend", "CPU".into())
        ]
    );
    let text = rendered(&mut panel, model.snapshot(), PanelContent::Display);
    for expected in [
        summary.status,
        super::simulator::SimulatorSummary::NOTE,
        "12.5 ms",
        "2 kHz",
        "Source diagnostics",
    ] {
        assert!(text.iter().any(|line| line == expected), "{text:?}");
    }
    assert!(!text.iter().any(|line| line == "Observed node properties"));
    graph(&mut model, 1, 2, vec![node(1, 21)]);
    panel.update(model.snapshot());
    assert_eq!(
        panel.simulator_summary(model.snapshot()).unwrap().status,
        "Simulator unavailable"
    );
}

#[test]
fn simulator_uses_sparse_metadata_and_never_reports_a_failed_request_as_running() {
    let mut panel = simulator();
    let mut model = ClientModel::default();
    let mut source = simulator_source();
    Arc::make_mut(&mut source.info_properties)
        .insert("aos.simulation.model-period-ns".into(), "0".into());
    for (revision, key, value, expected) in [
        (
            1,
            "running",
            PropertyValue::Boolean(false),
            "Acquisition paused",
        ),
        (
            2,
            "completed",
            PropertyValue::Boolean(true),
            "Acquisition complete",
        ),
        (
            3,
            "result",
            PropertyValue::Integer(-5),
            "Source request failed",
        ),
        (
            4,
            "version",
            PropertyValue::Integer(2),
            "Acquisition unavailable",
        ),
    ] {
        Arc::make_mut(source.props_params.as_mut().unwrap()).insert(
            format!("{SNAPSHOT_PREFIX}{key}"),
            ObservedPropertyValue::Value(value),
        );
        graph(&mut model, 1, revision, vec![source.clone()]);
        panel.update(model.snapshot());
        let summary = panel.simulator_summary(model.snapshot()).unwrap();
        assert_eq!(summary.status, expected);
        assert!(!summary.rows.iter().any(|(k, _)| k.starts_with("Model ")));
    }
}

#[test]
fn simulator_progress_follows_model_clock_without_new_control_replies() {
    use crate::client::{
        NdArrayElementType, NdArrayFrameSnapshot, NdArrayLayout, SampleBytes, SampleHeader,
    };
    use std::time::Duration;
    use web_time::Instant;
    let config = simulator_config()
        + r#"
  group: "plant"
- id: "clock"
  group: "plant"
  kind: "time_series"
  title: "Wavefront RMS"
  expected_schema: "pipewireao/pupil-opd-rms-nm-f32/1"
  sample_period_seconds: 0.0005
  y_axis_title: "OPD RMS"
  units: "nm"
  history_capacity: 10
  channels: [{ index: 0, title: "Input" }]
  source: { node_name: "clock", media_name: "rms" }
group: [{ id: "plant", title: "Plant" }]
"#;
    let document = parse_and_validate(&config, limits()).unwrap();
    let mut view = ViewPanel::from_document(&document).remove(0);
    let source = NodeIdentity::new(ConnectionGeneration(1), 32);
    let clock = NodeSnapshot {
        identity: Some(source),
        name: "clock".into(),
        media_name: "rms".into(),
        media_class: "Data/Source".into(),
        ..Default::default()
    };
    let mut model = ClientModel::default();
    graph(&mut model, 1, 1, vec![simulator_source(), clock]);
    let mut snapshot = model.snapshot().clone();
    let now = Instant::now();
    view.update_sources_at(&snapshot, now);
    let mut intents = Vec::new();
    view.request_primary_observations(&mut intents);
    assert_eq!(intents.len(), 1);
    for (i, ms, seq) in [(1, 0, 10), (2, 30, 12), (3, 200, 20), (4, 270, 20)] {
        snapshot.ndarray_frames.insert(
            source,
            NdArrayFrameSnapshot {
                metadata_records: vec![],
                trigger_classification: None,
                optical_classification: None,
                acquisition: None,
                source,
                sample_revision: i,
                header: Some(SampleHeader {
                    sequence: seq,
                    flags: 0,
                    offset: 0,
                    timestamp_nanoseconds: None,
                    discontinuity: false,
                    corrupted: false,
                }),
                native_shape: vec![1],
                native_rank: 1,
                rows: 1,
                columns: 1,
                element_type: NdArrayElementType::F32Le,
                layout: NdArrayLayout::RowMajor,
                schema: "pipewireao/pupil-opd-rms-nm-f32/1".into(),
                bytes: Arc::new(SampleBytes::new(vec![0; 4])),
            },
        );
        view.update_sources_at(&snapshot, now + Duration::from_millis(ms));
    }
    let summary = view.simulator_summary(&snapshot).unwrap();
    assert!(summary.rows.contains(&("Sequence", "25".into())));
    assert!(
        summary
            .rows
            .contains(&("Est. progress", "50.0 frames/s".into()))
    );
    assert!(summary.rows.contains(&("Est. real time", "0.025×".into())));
    snapshot
        .ndarray_frames
        .get_mut(&source)
        .unwrap()
        .header
        .as_mut()
        .unwrap()
        .corrupted = true;
    view.update_sources_at(&snapshot, now + Duration::from_secs(1));
    assert!(
        view.simulator_summary(&snapshot)
            .unwrap()
            .rows
            .contains(&("Est. progress", "—".into()))
    );
    view.pause_observations(&mut intents);
    assert!(matches!(intents.as_slice(),[
        crate::client::ClientIntent::RequestObservation {source: observed, .. },
        crate::client::ClientIntent::StopObservation { .. }
    ] if *observed == source));
    // A similarly named chart running at a different clock is not a timing source.
    let doc = parse_and_validate(&config.replace("0.0005", "0.02"), limits()).unwrap();
    let mut mismatched = ViewPanel::from_document(&doc).remove(0);
    mismatched.update_sources_at(&snapshot, now);
    intents.clear();
    mismatched.request_primary_observations(&mut intents);
    assert!(matches!(
        intents.as_slice(),
        [crate::client::ClientIntent::StopObservation { .. }]
    ));
    assert!(
        view.simulator_summary(&snapshot)
            .unwrap()
            .rows
            .contains(&("Est. progress", "—".into()))
    );
}

#[test]
fn simulator_rate_expires_without_a_new_event_and_does_not_return_on_repaint() {
    use crate::view_panel::ViewState;
    use web_time::{Duration, Instant};
    let mut view = simulator();
    let mut model = ClientModel::default();
    let mut source = simulator_source();
    graph(&mut model, 1, 1, vec![source.clone()]);
    let ViewState::NodeProperties { panel, spec, .. } = &mut view.state else {
        unreachable!()
    };
    panel.update(model.snapshot(), &spec.source);
    let now = Instant::now();
    panel.observe_progress(model.snapshot(), spec, now - Duration::from_secs(2));
    let params = Arc::make_mut(source.props_params.as_mut().unwrap());
    for (name, value) in [("sequence", 45), ("completed-token", 6)] {
        params.insert(
            format!("{SNAPSHOT_PREFIX}{name}"),
            ObservedPropertyValue::Value(PropertyValue::Integer(value)),
        );
    }
    graph(&mut model, 1, 2, vec![source]);
    panel.observe_progress(model.snapshot(), spec, now);
    let text = rendered(&mut view, model.snapshot(), PanelContent::Display);
    assert!(text.contains(&"10.0 frames/s".into()));
    assert!(text.contains(&"0.005×".into()));
    let later = now + Duration::from_secs(11);
    assert!(view.expire_simulator_progress(later));
    assert!(!view.expire_simulator_progress(later));
    view.update(model.snapshot());
    let summary = view.simulator_summary(model.snapshot()).unwrap();
    assert!(summary.rows.contains(&("Est. progress", "—".into())));
    assert!(summary.rows.contains(&("Est. real time", "—".into())));
    assert!(summary.rows.contains(&("Sequence", "45".into())));
    assert!(self::view().simulator_summary(model.snapshot()).is_none());
}

#[test]
fn simulator_stop_click_requires_a_matching_session_and_uses_the_rtc_route() {
    use crate::{
        rtc::{RtcCommand, RtcSnapshot, RtcState},
        view_panel::{RtcPanel, RtcPanelAction},
        workspace::{PanelTab, panel_routing::PanelRenderer},
    };
    for verified in [false, true] {
        let mut view = simulator();
        let mut model = ClientModel::default();
        graph(&mut model, 1, 1, vec![simulator_source()]);
        view.update(model.snapshot());
        let tab = PanelTab::View(view.id().into());
        let context = egui::Context::default();
        let rtc_snapshot = RtcSnapshot {
            connected: true,
            session_id: Some("lab".into()),
            state: Some(RtcState::Running),
            fresh_status: true,
            ..Default::default()
        };
        let mut rtc_panel = RtcPanel::default();
        rtc_panel.set_lifecycle_controls(true);
        let mut actions = Vec::new();
        let mut intents = Vec::new();
        let mut frame = |events| {
            context.run_test_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    PanelRenderer {
                        event_log: &Default::default(),
                        fits_inspection: &mut Default::default(),
                        inspection_actions: &mut Vec::new(),
                        graph_panel: &mut Default::default(),
                        views: std::slice::from_mut(&mut view),
                        snapshot: model.snapshot(),
                        intents: &mut intents,
                        show_source_control_tooltips: true,
                        direct_engineering_access: true,
                        panel_preview: false,
                        rtc_panel: &mut rtc_panel,
                        rtc_graph_controls_panel: &mut Default::default(),
                        rtc_snapshot: &rtc_snapshot,
                        session_matches: true,
                        graph_session_matches: verified,
                        rtc_graphs: &[],
                        rtc_actions: &mut actions,
                    }
                    .show(ui, &tab, PanelContent::Display);
                    view.show_help(ui);
                },
            )
        };
        frame(vec![]);
        let output = frame(vec![]);
        let stop = output
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == "Stop" => {
                    Some(t.pos + t.galley.size() / 2.0)
                }
                _ => None,
            })
            .unwrap();
        for pressed in [true, false] {
            frame(vec![
                egui::Event::PointerMoved(stop),
                egui::Event::PointerButton {
                    pos: stop,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ]);
        }
        assert!(intents.is_empty());
        if verified {
            assert!(matches!(
                actions.as_slice(),
                [RtcPanelAction::Command(RtcCommand::SessionStop)]
            ));
        } else {
            assert!(actions.is_empty());
        }
    }
}
