use super::*;
use crate::test_ui::HeadlessContext as _;
use pipewire::spa::pod::{Object, Property, Value, serialize::PodSerializer};
use pipewireao_gui::{
    client::ClientModel,
    operator_view::{ConfigLimits, parse_and_validate},
    view_panel::{PanelContent, ViewPanel, ViewPanelOptions},
};
use std::{io::Cursor, num::NonZeroUsize};

fn fixture() -> (pipewire_worker::NodeSnapshot, Vec<(u32, Vec<u8>)>) {
    let captured: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../tests/fixtures/simulator-source-props.json"
    ))
    .unwrap();
    assert!(captured["prop_info"].as_array().unwrap().is_empty());
    let records = captured["props"]
        .as_array()
        .unwrap()
        .iter()
        .enumerate()
        .map(|(index, record)| {
            let fields = record["params"]
                .as_array()
                .unwrap()
                .iter()
                .map(|value| match value {
                    serde_json::Value::String(value) => Value::String(value.clone()),
                    serde_json::Value::Bool(value) => Value::Bool(*value),
                    value => Value::Long(value.as_i64().unwrap()),
                })
                .collect();
            let object = Object {
                type_: spa::sys::SPA_TYPE_OBJECT_Props,
                id: spa::sys::SPA_PARAM_Props,
                properties: vec![Property::new(
                    spa::sys::SPA_PROP_params,
                    Value::Struct(fields),
                )],
            };
            (
                index as u32,
                PodSerializer::serialize(Cursor::new(Vec::new()), &Value::Object(object))
                    .unwrap()
                    .0
                    .into_inner(),
            )
        })
        .collect();
    (
        pipewire_worker::NodeSnapshot {
            id: captured["id"].as_u64().unwrap() as u32,
            object_serial: captured["object_serial"].as_u64(),
            name: captured["node_name"].as_str().unwrap().into(),
            media_name: captured["media_name"].as_str().unwrap().into(),
            ..Default::default()
        },
        records,
    )
}

#[test]
fn empty_prop_info_four_props_records_reach_read_only_panel_without_intents() {
    let (mut native, records) = fixture();
    assert_eq!(records.len(), 4);
    native.props = Arc::new(records);
    native.props_revision = 1;
    let mut controls = Vec::new();
    let node = NativeAdapter::project_node(7, &native, &mut controls, &mut None);
    assert!(controls.is_empty());
    assert!(!node.has_controls);
    let mut model = ClientModel::default();
    assert!(
        model
            .reduce_event(AdapterEvent::Graph {
                generation: ConnectionGeneration(7),
                revision: 1,
                snapshot: GraphSnapshot {
                    connection_status: ConnectionStatus::Connected,
                    nodes: vec![node],
                    controls,
                    ..Default::default()
                }
            })
            .is_empty()
    );
    let document = parse_and_validate(
        r#"schema_version: 11
view:
- id: "simulator"
  kind: "node_properties"
  title: "Simulator settings"
  source: {node_name: "simulator-wfs", media_name: "simulator-wfs"}
  properties: [{name: "pipewireao.source-snapshot.instance", title: "Instance"}]
"#,
        ConfigLimits {
            max_views: NonZeroUsize::new(8).unwrap(),
            max_identifier_bytes: NonZeroUsize::new(96).unwrap(),
            max_title_bytes: NonZeroUsize::new(160).unwrap(),
        },
    )
    .unwrap();
    let mut panel = ViewPanel::from_document(&document).remove(0);
    panel.update(model.snapshot());
    let mut intents = Vec::new();
    let output = egui::Context::default().run_test_ui(Default::default(), |ui| {
        panel.show_content(
            ui,
            model.snapshot(),
            ViewPanelOptions {
                show_tooltips: true,
                direct_engineering_access: true,
                content: PanelContent::Display,
            },
            &mut intents,
        )
    });
    fn text(shape: &egui::Shape) -> String {
        match shape {
            egui::Shape::Text(t) => t.galley.text().into(),
            egui::Shape::Vec(shapes) => shapes.iter().map(text).collect::<Vec<_>>().join("\n"),
            _ => String::new(),
        }
    }
    let rendered = output
        .shapes
        .iter()
        .map(|shape| text(&shape.shape))
        .collect::<Vec<_>>()
        .join("\n");
    panel.request_observations(&mut intents);
    panel.hide(&mut intents);
    assert!(intents.is_empty());
    assert!(rendered.contains("4611686018427387905"), "{rendered}");
}

#[test]
fn raw_params_updates_and_disappearance_replace_owned_values_without_controls() {
    use pipewireao_gui::client::{ObservedPropertyValue, PropertyValue};
    let (mut native, records) = fixture();
    native.props = Arc::new(records);
    let mut model = ClientModel::default();
    for revision in 1..=3 {
        native.props_revision = revision;
        if revision == 2 {
            let fields = vec![
                Value::String("pipewireao.source-snapshot.running".into()),
                Value::Bool(true),
            ];
            let object = Object {
                type_: spa::sys::SPA_TYPE_OBJECT_Props,
                id: spa::sys::SPA_PARAM_Props,
                properties: vec![Property::new(
                    spa::sys::SPA_PROP_params,
                    Value::Struct(fields),
                )],
            };
            native.props = Arc::new(vec![(
                2,
                PodSerializer::serialize(Cursor::new(Vec::new()), &Value::Object(object))
                    .unwrap()
                    .0
                    .into_inner(),
            )]);
        } else if revision == 3 {
            native.props = Arc::default();
        }
        let mut controls = Vec::new();
        let node = NativeAdapter::project_node(7, &native, &mut controls, &mut None);
        let expected = if revision == 3 {
            None
        } else {
            Some(ObservedPropertyValue::Value(PropertyValue::Boolean(
                revision == 2,
            )))
        };
        assert_eq!(
            node.props_params
                .as_ref()
                .unwrap()
                .get("pipewireao.source-snapshot.running"),
            expected.as_ref()
        );
        if revision > 1 {
            assert!(
                !node
                    .props_params
                    .as_ref()
                    .unwrap()
                    .contains_key("pipewireao.source-snapshot.sequence")
            );
        }
        if revision == 1 {
            assert_eq!(node.props_params.as_ref().unwrap().len(), 29);
        }
        assert!(
            model
                .reduce_event(AdapterEvent::Graph {
                    generation: ConnectionGeneration(7),
                    revision,
                    snapshot: GraphSnapshot {
                        connection_status: ConnectionStatus::Connected,
                        nodes: vec![node],
                        controls,
                        ..Default::default()
                    }
                })
                .is_empty()
        );
        assert!(model.snapshot().controls.is_empty());
        assert!(model.snapshot().observations.is_empty());
        assert_eq!(
            model.snapshot().nodes[0]
                .props_params
                .as_ref()
                .unwrap()
                .get("pipewireao.source-snapshot.running"),
            expected.as_ref()
        );
    }
    native.object_serial = Some(99);
    native.props_revision += 1;
    let replacement = NativeAdapter::project_node(8, &native, &mut Vec::new(), &mut None);
    assert_eq!(
        replacement.identity,
        Some(NodeIdentity::with_object_serial(
            ConnectionGeneration(8),
            97,
            Some(99)
        ))
    );
    assert!(replacement.props_params.as_ref().unwrap().is_empty());
}

#[test]
fn numeric_advertised_control_values_are_merged_from_all_props_records() {
    let object = Object {
        type_: spa::sys::SPA_TYPE_OBJECT_PropInfo,
        id: spa::sys::SPA_PARAM_PropInfo,
        properties: vec![
            Property::new(spa::sys::SPA_PROP_INFO_id, Value::Id(spa::utils::Id(42))),
            Property::new(
                spa::sys::SPA_PROP_INFO_name,
                Value::String("advertised".into()),
            ),
            Property::new(spa::sys::SPA_PROP_INFO_type, Value::Bool(false)),
        ],
    };
    let info = PodSerializer::serialize(Cursor::new(Vec::new()), &Value::Object(object))
        .unwrap()
        .0
        .into_inner();
    let objects = [
        vec![Property::new(42, Value::Bool(true))],
        vec![Property::new(
            spa::sys::SPA_PROP_params,
            Value::Struct(vec![
                Value::String("status".into()),
                Value::String("ready".into()),
            ]),
        )],
    ];
    let props = objects
        .into_iter()
        .enumerate()
        .map(|(index, properties)| {
            let object = Object {
                type_: spa::sys::SPA_TYPE_OBJECT_Props,
                id: spa::sys::SPA_PARAM_Props,
                properties,
            };
            (
                index as u32,
                PodSerializer::serialize(Cursor::new(Vec::new()), &Value::Object(object))
                    .unwrap()
                    .0
                    .into_inner(),
            )
        })
        .collect();
    let native = pipewire_worker::NodeSnapshot {
        id: 97,
        object_serial: Some(98),
        prop_info: Arc::new(vec![(0, info)]),
        props: Arc::new(props),
        props_revision: 1,
        ..Default::default()
    };
    let mut controls = Vec::new();
    let node = NativeAdapter::project_node(7, &native, &mut controls, &mut None);
    assert!(node.has_controls);
    assert_eq!(controls.len(), 1);
    assert_eq!(controls[0].properties.len(), 1);
    assert_eq!(
        controls[0]
            .props
            .as_ref()
            .unwrap()
            .values
            .get(&pipewireao_gui::client::PropertyKey::Id(42)),
        Some(&pipewireao_gui::client::PropertyValue::Boolean(true))
    );
    assert_eq!(
        node.props_params.as_ref().unwrap().get("status"),
        Some(&pipewireao_gui::client::ObservedPropertyValue::Value(
            pipewireao_gui::client::PropertyValue::String("ready".into())
        ))
    );
}
