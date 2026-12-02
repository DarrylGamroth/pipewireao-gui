//! Explicit, disconnected graph fixture for the browser layout gate.

use std::{collections::BTreeMap, sync::Arc};

use pipewireao_gui::client::{
    AdapterEvent, ClientInfoSnapshot, ConnectionGeneration, ConnectionStatus, GraphSnapshot,
    LinkSnapshot, NodeIdentity, NodeSnapshot, PortDirection, PortSnapshot,
};

fn node(id: u64, client_id: u64, name: &str, media_class: &str) -> NodeSnapshot {
    NodeSnapshot {
        identity: Some(NodeIdentity::new(ConnectionGeneration(1), id)),
        client_id: Some(client_id),
        name: name.into(),
        media_class: media_class.into(),
        state: "running".into(),
        ..NodeSnapshot::default()
    }
}

fn port(id: u64, node_id: u64, name: &str, direction: PortDirection) -> PortSnapshot {
    PortSnapshot {
        id,
        object_serial: None,
        node_id,
        name: name.into(),
        direction,
    }
}

fn link(
    id: u64,
    output_node_id: u64,
    output_port_id: u64,
    input_node_id: u64,
    input_port_id: u64,
) -> LinkSnapshot {
    LinkSnapshot {
        id,
        object_serial: None,
        output_node_id,
        output_port_id,
        input_node_id,
        input_port_id,
        state: "active".into(),
    }
}

pub(super) fn event() -> AdapterEvent {
    let client_id = 201;
    let mut nodes = vec![
        node(1, 101, "fixture-wavefront", "Video/Source"),
        node(2, 102, "fixture-estimator", "Processing"),
        node(3, 103, "fixture-controller", "Processing"),
        node(4, client_id, "fixture-plant-actuator", "Processing"),
        node(5, client_id, "fixture-plant-sensor", "Processing"),
    ];
    for node in &mut nodes[3..5] {
        node.info_properties = Arc::new(BTreeMap::from([
            (
                "pipewireao.graph.group.id".into(),
                "fixture-owner-id".into(),
            ),
            (
                "pipewireao.graph.group.name".into(),
                "fixture-plant-group".into(),
            ),
            (
                "pipewireao.graph.group.class".into(),
                "Published fixture class".into(),
            ),
            (
                "node.description".into(),
                format!("Description for {}", node.name),
            ),
        ]));
    }
    let ports = vec![
        port(11, 1, "wavefront_out", PortDirection::Output),
        port(21, 2, "wavefront_in", PortDirection::Input),
        port(22, 2, "estimate_out", PortDirection::Output),
        port(23, 2, "feedback_in", PortDirection::Input),
        port(24, 2, "unused_in", PortDirection::Input),
        port(31, 3, "estimate_in", PortDirection::Input),
        port(32, 3, "command_out", PortDirection::Output),
        port(41, 4, "command_in", PortDirection::Input),
        port(42, 4, "actuation_out", PortDirection::Output),
        port(51, 5, "actuation_in", PortDirection::Input),
        port(52, 5, "measurement_out", PortDirection::Output),
    ];
    let links = vec![
        link(61, 1, 11, 2, 21),
        link(62, 2, 22, 3, 31),
        link(63, 3, 32, 4, 41),
        link(64, 4, 42, 5, 51),
        link(65, 5, 52, 2, 23),
    ];
    AdapterEvent::Graph {
        generation: ConnectionGeneration(1),
        revision: 1,
        snapshot: GraphSnapshot {
            connection_status: ConnectionStatus::Connected,
            clients: vec![ClientInfoSnapshot {
                id: client_id,
                object_serial: None,
                info_properties: Arc::new(BTreeMap::from([(
                    "application.name".into(),
                    "fixture-plant-group".into(),
                )])),
            }],
            nodes,
            ports,
            links,
            ..GraphSnapshot::default()
        },
    }
}
