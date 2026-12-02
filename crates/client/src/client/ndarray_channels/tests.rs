use std::{collections::BTreeMap, sync::Arc};

use serde_json::{Value, json};

use super::*;
use crate::client::{ConnectionGeneration, SampleBytes};

fn identity(id: u64) -> NodeIdentity {
    NodeIdentity::with_object_serial(ConnectionGeneration(1), id, Some(1000 + id))
}

fn port(id: u64, node_id: u64, name: &str, direction: PortDirection) -> PortSnapshot {
    PortSnapshot {
        id,
        node_id,
        name: name.into(),
        direction,
        object_serial: Some(2000 + id),
    }
}

fn catalog() -> Value {
    json!({"version":1,"outputs":[{
        "port":"measurements", "schema":"test/independent-scalars/1",
        "element_type":18, "layout":1, "shape":[3],
        "channels":[
            {"name":"first_value","index":0,"title":"First value","units":"count"},
            {"name":"last_value","index":2,"title":"Last value","units":null}
        ]
    }]})
}

fn publish(snapshot: &mut ClientSnapshot, value: &Value) {
    publish_text(snapshot, value.to_string());
}

fn publish_text(snapshot: &mut ClientSnapshot, text: String) {
    snapshot.nodes[0].props_params = Some(Arc::new(BTreeMap::from([(
        NDARRAY_CHANNELS_PROPERTY.into(),
        ObservedPropertyValue::Value(PropertyValue::String(text)),
    )])));
}

fn fixture(queue: bool) -> (ClientSnapshot, NodeIdentity) {
    let source = identity(if queue { 12 } else { 10 });
    let mut snapshot = ClientSnapshot {
        connection_generation: Some(ConnectionGeneration(1)),
        connection_status: ConnectionStatus::Connected,
        nodes: vec![NodeSnapshot {
            identity: Some(identity(10)),
            name: "source".into(),
            media_class: "Data/Source".into(),
            ..NodeSnapshot::default()
        }],
        ports: vec![port(20, 10, "measurements", PortDirection::Output)],
        ..ClientSnapshot::default()
    };
    if queue {
        add_queue(&mut snapshot, 11, 12, 21, 22, 30, 10, 20, "q1");
    }
    snapshot.ndarray_frames.insert(
        source,
        NdArrayFrameSnapshot {
            metadata_records: Vec::new(),
            trigger_classification: None,
            optical_classification: None,
            acquisition: None,
            source,
            sample_revision: 1,
            header: None,
            native_shape: vec![3],
            native_rank: 1,
            rows: 1,
            columns: 3,
            element_type: NdArrayElementType::F32Le,
            layout: NdArrayLayout::RowMajor,
            schema: "test/independent-scalars/1".into(),
            bytes: Arc::new(SampleBytes::new(vec![0; 12])),
        },
    );
    publish(&mut snapshot, &catalog());
    (snapshot, source)
}

#[allow(clippy::too_many_arguments)]
fn add_queue(
    snapshot: &mut ClientSnapshot,
    input: u64,
    output: u64,
    input_port: u64,
    output_port: u64,
    link: u64,
    upstream: u64,
    upstream_port: u64,
    queue_id: &str,
) {
    for (id, media_class) in [(input, "Data/Sink"), (output, "Data/Source")] {
        snapshot.nodes.push(NodeSnapshot {
            identity: Some(identity(id)),
            client_id: Some(5),
            queue_id: queue_id.into(),
            device_api: if media_class == "Data/Source" {
                "pipewireao.queue".into()
            } else {
                String::new()
            },
            media_class: media_class.into(),
            ..NodeSnapshot::default()
        });
    }
    snapshot.ports.extend([
        port(input_port, input, "in", PortDirection::Input),
        port(output_port, output, "out", PortDirection::Output),
    ]);
    snapshot.links.push(LinkSnapshot {
        id: link,
        object_serial: Some(3000 + link),
        output_node_id: upstream,
        output_port_id: upstream_port,
        input_node_id: input,
        input_port_id: input_port,
        state: "active".into(),
    });
}

#[test]
fn direct_source_and_queue_use_only_source_published_descriptions() {
    for queued in [false, true] {
        let (snapshot, source) = fixture(queued);
        let channels = snapshot.ndarray_channels(source).unwrap().unwrap();
        assert_eq!(channels.producer, identity(10));
        assert_eq!(channels.output.id, 20);
        assert_eq!(channels.channels[0].name, "first_value");
        assert_eq!(channels.channels[0].units.as_deref(), Some("count"));
        assert_eq!(channels.channels[1].index, 2);
        assert_eq!(channels.channels[1].units, None);
        let mut next = snapshot.clone();
        next.ndarray_frames
            .get_mut(&source)
            .unwrap()
            .sample_revision += 1;
        assert_eq!(Some(channels), next.ndarray_channels(source).unwrap());
    }
}

#[test]
fn missing_catalog_is_optional_and_schema_does_not_infer_channels() {
    for queued in [false, true] {
        let (mut snapshot, source) = fixture(queued);
        snapshot.nodes[0].props_params = None;
        assert_eq!(snapshot.ndarray_channels(source).unwrap(), None);
        snapshot.nodes[0].props_params = Some(Arc::new(BTreeMap::new()));
        assert_eq!(snapshot.ndarray_channels(source).unwrap(), None);
    }
}

#[test]
fn immutable_node_information_resolves_direct_and_queued_stream_sources() {
    for queued in [false, true] {
        let (mut snapshot, source) = fixture(queued);
        let from_props = snapshot.ndarray_channels(source).unwrap();
        Arc::make_mut(&mut snapshot.nodes[0].info_properties)
            .insert(NDARRAY_CHANNELS_PROPERTY.into(), catalog().to_string());
        assert_eq!(snapshot.ndarray_channels(source).unwrap(), from_props);
        snapshot.nodes[0].props_params = None;
        assert_eq!(snapshot.ndarray_channels(source).unwrap(), from_props);
        Arc::make_mut(&mut snapshot.nodes[0].info_properties).clear();
        assert_eq!(snapshot.ndarray_channels(source).unwrap(), None);
    }
}

#[test]
fn invalid_or_conflicting_metadata_cannot_hide_behind_another_location() {
    for queued in [false, true] {
        let (mut snapshot, source) = fixture(queued);
        Arc::make_mut(&mut snapshot.nodes[0].info_properties)
            .insert(NDARRAY_CHANNELS_PROPERTY.into(), "{".into());
        assert!(snapshot.ndarray_channels(source).is_err());
        snapshot.nodes[0].props_params = None;
        assert!(snapshot.ndarray_channels(source).is_err());
        Arc::make_mut(&mut snapshot.nodes[0].info_properties)
            .insert(NDARRAY_CHANNELS_PROPERTY.into(), catalog().to_string());
        for property in [
            ObservedPropertyValue::Unknown,
            ObservedPropertyValue::Unavailable,
            ObservedPropertyValue::Value(PropertyValue::Integer(1)),
            ObservedPropertyValue::Value(PropertyValue::String("{".into())),
        ] {
            snapshot.nodes[0].props_params = Some(Arc::new(BTreeMap::from([(
                NDARRAY_CHANNELS_PROPERTY.into(),
                property,
            )])));
            assert!(snapshot.ndarray_channels(source).is_err());
        }
        let mut changed = catalog();
        changed["outputs"][0]["channels"][0]["title"] = json!("Different title");
        publish(&mut snapshot, &changed);
        assert!(snapshot.ndarray_channels(source).is_err());
    }
}

#[test]
fn all_native_scalar_ids_match_the_native_abi() {
    #[cfg(not(target_arch = "wasm32"))]
    {
        use pipewire::spa::param::format::ElementType as Native;
        for (element, native) in [
            (NdArrayElementType::Bool8, Native::Bool8),
            (NdArrayElementType::I8, Native::I8),
            (NdArrayElementType::U8, Native::U8),
            (NdArrayElementType::I16Le, Native::I16Le),
            (NdArrayElementType::U16Le, Native::U16Le),
            (NdArrayElementType::I32Le, Native::I32Le),
            (NdArrayElementType::U32Le, Native::U32Le),
            (NdArrayElementType::I64Le, Native::I64Le),
            (NdArrayElementType::U64Le, Native::U64Le),
            (NdArrayElementType::I128Le, Native::I128Le),
            (NdArrayElementType::U128Le, Native::U128Le),
            (NdArrayElementType::F32Le, Native::F32Le),
            (NdArrayElementType::F64Le, Native::F64Le),
        ] {
            assert_eq!(native_element_id(element), Some(native.as_raw()));
        }
    }
}

#[test]
fn malformed_published_catalogs_never_resolve() {
    let (snapshot, source) = fixture(false);
    for text in [
        "{".to_owned(),
        " ".repeat(MAX_NDARRAY_CHANNELS_BYTES + 1),
        r#"{"version":1,"version":1,"outputs":[]}"#.into(),
    ] {
        let mut changed = snapshot.clone();
        publish_text(&mut changed, text);
        assert!(changed.ndarray_channels(source).is_err());
    }
    let mut invalid = Vec::new();
    for (path, replacement) in [
        ("/version", json!(3)),
        ("/outputs", json!([])),
        ("/outputs/0/shape", json!([])),
        ("/outputs/0/shape", json!([0])),
        ("/outputs/0/shape", json!([1, 1, 3])),
        ("/outputs/0/element_type", json!(0)),
        ("/outputs/0/element_type", json!(99999)),
        ("/outputs/0/layout", json!(0)),
        ("/outputs/0/channels", json!([])),
        ("/outputs/0/channels/0/index", json!(3)),
        ("/outputs/0/channels/0/index", json!(-1)),
        ("/outputs/0/channels/0/index", json!(1.5)),
        ("/outputs/0/channels/1/index", json!(0)),
        ("/outputs/0/channels/1/name", json!("first_value")),
        ("/outputs/0/channels/0/name", json!("First_value")),
        ("/outputs/0/channels/0/name", json!("first_Value")),
        ("/outputs/0/channels/0/name", json!("first-value")),
        ("/outputs/0/channels/0/title", json!("")),
        ("/outputs/0/channels/0/title", json!("x\n")),
        ("/outputs/0/channels/0/units", json!("")),
        ("/outputs/0/channels/0/units", json!(true)),
        ("/outputs/0/channels/0/units", json!("é".repeat(128))),
    ] {
        let mut value = catalog();
        *value.pointer_mut(path).unwrap() = replacement;
        invalid.push(value);
    }
    for path in ["", "/outputs/0", "/outputs/0/channels/0"] {
        let mut value = catalog();
        value
            .pointer_mut(path)
            .unwrap()
            .as_object_mut()
            .unwrap()
            .insert("unknown".into(), json!(1));
        invalid.push(value);
    }
    let mut value = catalog();
    value["outputs"][0]["channels"][0]
        .as_object_mut()
        .unwrap()
        .remove("units");
    invalid.push(value);
    let mut value = catalog();
    let duplicate = value["outputs"][0].clone();
    value["outputs"].as_array_mut().unwrap().push(duplicate);
    invalid.push(value);
    for value in invalid {
        let mut changed = snapshot.clone();
        publish(&mut changed, &value);
        assert!(changed.ndarray_channels(source).is_err(), "{value}");
    }
}

#[test]
fn observed_schema_shape_rank_element_and_layout_must_match() {
    let (snapshot, source) = fixture(true);
    for case in 0..6 {
        let mut changed = snapshot.clone();
        let frame = changed.ndarray_frames.get_mut(&source).unwrap();
        match case {
            0 => frame.schema = "different".into(),
            1 => frame.columns = 4,
            2 => frame.rows = 3,
            3 => frame.native_rank = 2,
            4 => frame.element_type = NdArrayElementType::F64Le,
            _ => frame.layout = NdArrayLayout::ColumnMajor,
        }
        assert!(changed.ndarray_channels(source).is_err(), "case {case}");
    }
}

#[test]
fn rank_two_uses_logical_shape_independent_of_storage_order() {
    for layout in [NdArrayLayout::RowMajor, NdArrayLayout::ColumnMajor] {
        let (mut snapshot, source) = fixture(true);
        let frame = snapshot.ndarray_frames.get_mut(&source).unwrap();
        frame.native_shape = vec![3, 2];
        frame.native_rank = 2;
        frame.rows = 3;
        frame.columns = 2;
        frame.layout = layout;
        let mut value = catalog();
        value["outputs"][0]["shape"] = json!([3, 2]);
        value["outputs"][0]["layout"] = json!(if layout == NdArrayLayout::RowMajor {
            1
        } else {
            2
        });
        value["outputs"][0]["channels"][1]["index"] = json!(5);
        publish(&mut snapshot, &value);
        assert_eq!(
            snapshot.ndarray_channels(source).unwrap().unwrap().channels[1].index,
            5
        );
    }
}

#[test]
fn connection_frame_and_identity_replacement_fail_closed() {
    let (snapshot, source) = fixture(true);
    for case in 0..10 {
        let mut changed = snapshot.clone();
        match case {
            0 => changed.connection_status = ConnectionStatus::Disconnected,
            1 => changed.connection_generation = Some(ConnectionGeneration(2)),
            2 => {
                changed.ndarray_frames.clear();
            }
            3 => changed.nodes[2].identity.as_mut().unwrap().object_serial = Some(9000),
            4 => changed.nodes[0].identity.as_mut().unwrap().object_serial = None,
            5 => changed.nodes[1].identity.as_mut().unwrap().object_serial = None,
            6 => changed.ports[0].object_serial = None,
            7 => changed.ports[1].object_serial = None,
            8 => changed.ports[2].object_serial = None,
            _ => changed.links[0].object_serial = None,
        }
        assert!(changed.ndarray_channels(source).is_err(), "case {case}");
    }
}

#[test]
fn catalog_and_every_route_object_serial_change_the_binding() {
    let (snapshot, source) = fixture(true);
    let before = snapshot.ndarray_channels(source).unwrap().unwrap();
    for case in 0..7 {
        let mut changed = snapshot.clone();
        match case {
            0 => changed.nodes[0].identity.as_mut().unwrap().object_serial = Some(9000),
            1 => changed.nodes[1].identity.as_mut().unwrap().object_serial = Some(9000),
            2..=4 => changed.ports[case - 2].object_serial = Some(9000),
            5 => changed.links[0].object_serial = Some(9000),
            _ => {
                let mut value = catalog();
                value["outputs"][0]["channels"][0]["title"] = json!("Changed");
                publish(&mut changed, &value);
            }
        }
        assert_ne!(
            changed.ndarray_channels(source).unwrap().unwrap(),
            before,
            "case {case}"
        );
    }
}

#[test]
fn ambiguous_graph_and_wrong_queue_client_are_rejected() {
    let (snapshot, source) = fixture(true);
    for case in 0..7 {
        let mut changed = snapshot.clone();
        match case {
            0 => changed.links.push(changed.links[0].clone()),
            1 => changed.nodes.push(changed.nodes[1].clone()),
            2 => changed.ports.push(changed.ports[0].clone()),
            3 => changed.nodes[1].client_id = Some(6),
            4 => changed.links[0].input_port_id = 999,
            5 => changed.links[0].output_port_id = 999,
            _ => changed
                .ports
                .push(port(99, 10, "measurements", PortDirection::Output)),
        }
        assert!(changed.ndarray_channels(source).is_err(), "case {case}");
    }
    let mut other_client = snapshot.nodes[1].clone();
    other_client.client_id = Some(6);
    other_client.identity = Some(identity(99));
    let mut changed = snapshot;
    changed.nodes.push(other_client);
    assert!(changed.ndarray_channels(source).unwrap().is_some());
}

#[test]
fn nested_queues_resolve_and_cycles_or_excessive_depth_fail() {
    let (mut snapshot, source) = fixture(true);
    add_queue(&mut snapshot, 13, 14, 23, 24, 31, 12, 22, "q2");
    let mut frame = snapshot.ndarray_frames[&source].clone();
    frame.source = identity(14);
    snapshot.ndarray_frames.insert(identity(14), frame);
    assert!(snapshot.ndarray_channels(identity(14)).unwrap().is_some());
    snapshot.links[0].output_node_id = 14;
    snapshot.links[0].output_port_id = 24;
    assert!(snapshot.ndarray_channels(identity(14)).is_err());

    let (mut snapshot, _) = fixture(false);
    let mut upstream = 10;
    let mut upstream_port = 20;
    for n in 0..=MAX_QUEUE_HOPS as u64 {
        let input = 100 + n * 2;
        let output = input + 1;
        let input_port = 1000 + n * 2;
        let output_port = input_port + 1;
        add_queue(
            &mut snapshot,
            input,
            output,
            input_port,
            output_port,
            2000 + n,
            upstream,
            upstream_port,
            &format!("q{n}"),
        );
        upstream = output;
        upstream_port = output_port;
    }
    let mut frame = snapshot.ndarray_frames[&identity(10)].clone();
    frame.source = identity(upstream);
    snapshot.ndarray_frames.insert(frame.source, frame);
    assert!(snapshot.ndarray_channels(identity(upstream)).is_err());
}

#[test]
fn direct_source_equal_format_ports_are_ambiguous() {
    let (mut snapshot, source) = fixture(false);
    let mut value = catalog();
    let mut extra = value["outputs"][0].clone();
    extra["port"] = json!("other");
    value["outputs"].as_array_mut().unwrap().push(extra);
    publish(&mut snapshot, &value);
    snapshot
        .ports
        .push(port(25, 10, "other", PortDirection::Output));
    assert!(snapshot.ndarray_channels(source).is_err());
}

#[test]
fn declaration_counts_and_utf8_text_lengths_are_bounded() {
    for field in ["port", "schema"] {
        let mut value = catalog();
        value["outputs"][0][field] = json!("x".repeat(MAX_TEXT_BYTES + 1));
        assert!(parse_catalog(&value.to_string()).is_err());
    }
    let mut value = catalog();
    value["outputs"][0]["channels"][0]["title"] = json!("x".repeat(MAX_TEXT_BYTES));
    assert!(parse_catalog(&value.to_string()).is_ok());
    value["outputs"][0]["channels"][0]["title"] = json!("é".repeat(128));
    assert!(parse_catalog(&value.to_string()).is_err());

    let mut value = catalog();
    value["outputs"][0]["shape"] = json!([MAX_ENTRIES + 1]);
    value["outputs"][0]["channels"] =
        json!((0..=MAX_ENTRIES).map(|index| {
        json!({"name":format!("value_{index}"),"index":index,"title":"Value","units":null})
    }).collect::<Vec<_>>());
    assert!(parse_catalog(&value.to_string()).is_err());
    value["outputs"][0]["channels"]
        .as_array_mut()
        .unwrap()
        .pop();
    assert!(parse_catalog(&value.to_string()).is_ok());

    let mut value = catalog();
    let output = json!({"port":"p","schema":"s","element_type":18,"layout":1,"shape":[1],
        "channels":[{"name":"v","index":0,"title":"V","units":null}]});
    value["outputs"] = json!(
        (0..=MAX_ENTRIES)
            .map(|index| {
                let mut output = output.clone();
                output["port"] = json!(format!("port_{index}"));
                output
            })
            .collect::<Vec<_>>()
    );
    assert!(parse_catalog(&value.to_string()).is_err());
    value["outputs"].as_array_mut().unwrap().pop();
    assert!(parse_catalog(&value.to_string()).is_ok());
}

#[test]
fn non_string_unknown_and_unavailable_published_catalogs_are_errors() {
    for value in [
        ObservedPropertyValue::Unknown,
        ObservedPropertyValue::Unavailable,
        ObservedPropertyValue::Value(PropertyValue::Integer(1)),
    ] {
        let (mut snapshot, source) = fixture(false);
        Arc::make_mut(snapshot.nodes[0].props_params.as_mut().unwrap())
            .insert(NDARRAY_CHANNELS_PROPERTY.into(), value);
        assert!(snapshot.ndarray_channels(source).is_err());
    }
}

#[test]
fn native_queue_input_need_not_publish_device_api() {
    let (mut snapshot, source) = fixture(true);
    let input = snapshot
        .nodes
        .iter_mut()
        .find(|node| node.media_class == "Data/Sink")
        .unwrap();
    input.device_api.clear();
    let channels = snapshot.ndarray_channels(source).unwrap().unwrap();
    assert_eq!(channels.producer, identity(10));
    assert_eq!(channels.channels[0].name, "first_value");
}

fn plane_fixture(queued: bool) -> (ClientSnapshot, NodeIdentity, Value) {
    let (mut snapshot, source) = fixture(queued);
    let frame = snapshot.ndarray_frames.get_mut(&source).unwrap();
    frame.native_shape = vec![2, 3, 4];
    frame.native_rank = 3;
    frame.rows = 3;
    frame.columns = 4;
    frame.bytes = Arc::new(SampleBytes::new(vec![0; 2 * 3 * 4 * 4]));
    let mut descriptor = catalog();
    descriptor["version"] = json!(2);
    let output = descriptor["outputs"][0].as_object_mut().unwrap();
    output.remove("channels");
    output.insert("shape".into(), json!([2, 3, 4]));
    output.insert("planes".into(), json!([
        {"name":"opd_m", "index":0, "title":"Pupil OPD", "units":"m OPD"},
        {"name":"amplitude", "index":1, "title":"Pupil amplitude", "units":"relative field amplitude"}
    ]));
    publish(&mut snapshot, &descriptor);
    (snapshot, source, descriptor)
}

#[test]
fn plane_names_resolve_through_the_same_exact_source_and_queue_bindings() {
    for queued in [false, true] {
        let (mut snapshot, source, _) = plane_fixture(queued);
        let planes = snapshot.ndarray_planes(source).unwrap().unwrap();
        assert_eq!(planes.planes[0].name, "opd_m");
        assert_eq!(planes.planes[1].index, 1);
        assert!(snapshot.ndarray_channels(source).unwrap().is_none());
        snapshot
            .ndarray_frames
            .get_mut(&source)
            .unwrap()
            .native_shape = vec![3, 2, 4];
        assert!(snapshot.ndarray_planes(source).is_err());
    }
}

#[test]
fn plane_descriptions_reject_ambiguous_or_out_of_bounds_declarations() {
    let (mut snapshot, source, descriptor) = plane_fixture(false);
    for change in [
        "old_version",
        "both",
        "duplicate_name",
        "duplicate_index",
        "out_of_range",
        "wrong_rank",
        "wrong_layout",
    ] {
        let mut invalid = descriptor.clone();
        match change {
            "old_version" => invalid["version"] = json!(1),
            "both" => {
                invalid["outputs"][0]["channels"] = catalog()["outputs"][0]["channels"].clone()
            }
            "duplicate_name" => invalid["outputs"][0]["planes"][1]["name"] = json!("opd_m"),
            "duplicate_index" => invalid["outputs"][0]["planes"][1]["index"] = json!(0),
            "out_of_range" => invalid["outputs"][0]["planes"][1]["index"] = json!(2),
            "wrong_rank" => invalid["outputs"][0]["shape"] = json!([6, 4]),
            "wrong_layout" => invalid["outputs"][0]["layout"] = json!(2),
            _ => unreachable!(),
        }
        publish(&mut snapshot, &invalid);
        assert!(snapshot.ndarray_planes(source).is_err(), "{change}");
    }
}

#[test]
fn plane_bindings_change_on_catalog_or_queue_replacement() {
    let (mut snapshot, source, mut descriptor) = plane_fixture(true);
    let original = snapshot.ndarray_planes(source).unwrap().unwrap();
    descriptor["outputs"][0]["planes"][0]["units"] = json!(null);
    publish(&mut snapshot, &descriptor);
    let changed = snapshot.ndarray_planes(source).unwrap().unwrap();
    assert_ne!(original, changed);
    snapshot.links[0].object_serial = Some(99999);
    assert_ne!(changed, snapshot.ndarray_planes(source).unwrap().unwrap());
    snapshot.nodes[0].props_params = None;
    assert!(snapshot.ndarray_planes(source).unwrap().is_none());
}

#[test]
fn null_description_fields_do_not_masquerade_as_absent() {
    let (mut scalar, source) = fixture(false);
    let mut descriptor = catalog();
    descriptor["outputs"][0]["planes"] = json!(null);
    publish(&mut scalar, &descriptor);
    assert!(scalar.ndarray_channels(source).is_err());
    let (mut planes, source, mut descriptor) = plane_fixture(false);
    descriptor["outputs"][0]["channels"] = json!(null);
    publish(&mut planes, &descriptor);
    assert!(planes.ndarray_planes(source).is_err());
}
