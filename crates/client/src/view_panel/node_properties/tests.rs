use super::*;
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
            assert!(text.iter().any(|text| text == "true"));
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
            text.iter().any(|value| value == "true"),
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
