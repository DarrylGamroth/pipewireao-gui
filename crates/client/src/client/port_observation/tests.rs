use super::*;
use crate::client::{
    AdapterEvent, AdapterRequest, ClientIntent, ClientModel, ObservationId, ObservationKind,
    ObservationState, ViewBinding,
};

fn identity(id: u64) -> NodeIdentity {
    NodeIdentity::with_object_serial(ConnectionGeneration(1), id, Some(1000 + id))
}

fn port(id: u64, node_id: u64, direction: PortDirection) -> PortSnapshot {
    PortSnapshot {
        id,
        node_id,
        direction,
        object_serial: Some(2000 + id),
        name: "array".into(),
    }
}

pub(super) fn fixture() -> ClientSnapshot {
    ClientSnapshot {
        connection_generation: Some(ConnectionGeneration(1)),
        connection_status: ConnectionStatus::Connected,
        nodes: vec![
            NodeSnapshot {
                identity: Some(identity(10)),
                name: "producer".into(),
                media_class: "Data/Source".into(),
                ..NodeSnapshot::default()
            },
            NodeSnapshot {
                identity: Some(identity(11)),
                name: "queue-input".into(),
                media_class: "Data/Sink".into(),
                device_api: "pipewireao.queue".into(),
                queue_id: "queue-1".into(),
                ..NodeSnapshot::default()
            },
            NodeSnapshot {
                identity: Some(identity(12)),
                name: "queue-output".into(),
                media_class: "Data/Source".into(),
                media_name: "image".into(),
                device_api: "pipewireao.queue".into(),
                queue_id: "queue-1".into(),
                info_properties: std::sync::Arc::new(std::collections::BTreeMap::from([
                    ("queue.storage".into(), "copy".into()),
                    ("queue.overflow".into(), "drop-oldest".into()),
                    ("queue.max-buffers".into(), "1".into()),
                ])),
                ..NodeSnapshot::default()
            },
        ],
        ports: vec![
            port(20, 10, PortDirection::Output),
            port(21, 11, PortDirection::Input),
            port(22, 12, PortDirection::Output),
        ],
        links: vec![LinkSnapshot {
            id: 30,
            object_serial: Some(3030),
            output_node_id: 10,
            output_port_id: 20,
            input_node_id: 11,
            input_port_id: 21,
            state: "active".into(),
        }],
        ..ClientSnapshot::default()
    }
}

fn bridge_graph(snapshot: &ClientSnapshot) -> GraphSnapshot {
    GraphSnapshot {
        connection_status: snapshot.connection_status,
        nodes: snapshot.nodes.clone(),
        ports: snapshot.ports.clone(),
        links: snapshot.links.clone(),
        ..GraphSnapshot::default()
    }
}

#[track_caller]
fn assert_unavailable(snapshot: &ClientSnapshot, node: NodeIdentity, port_id: u64) {
    assert!(PortObservation::resolve(snapshot, node, port_id).is_none());
    let graph = bridge_graph(snapshot);
    let generation = snapshot.connection_generation.unwrap();
    assert!(
        PortObservation::resolve_in(
            PortRouteGraph::from_graph(&graph, generation),
            node,
            port_id
        )
        .is_none()
    );
}

#[track_caller]
fn assert_current(proof: &PortObservation, snapshot: &ClientSnapshot, expected: bool) {
    assert_eq!(proof.is_current(snapshot), expected, "client snapshot");
    assert_eq!(
        proof.is_current_in_graph(
            &bridge_graph(snapshot),
            snapshot.connection_generation.unwrap()
        ),
        expected,
        "bridge graph"
    );
}

fn graph_event(snapshot: ClientSnapshot, revision: u64) -> AdapterEvent {
    AdapterEvent::Graph {
        generation: snapshot.connection_generation.unwrap(),
        revision,
        snapshot: GraphSnapshot {
            connection_status: snapshot.connection_status,
            clients: snapshot.clients,
            nodes: snapshot.nodes,
            ports: snapshot.ports,
            links: snapshot.links,
            controls: vec![],
            diagnostic: None,
        },
    }
}

#[test]
fn queue_output_and_linked_producer_resolve_to_same_safe_source() {
    let snapshot = fixture();
    let producer = PortObservation::resolve(&snapshot, identity(10), 20).unwrap();
    let direct = PortObservation::resolve(&snapshot, identity(12), 22).unwrap();
    assert_eq!(producer.source, identity(12));
    assert_eq!(producer.output, direct.output);
    assert_current(&producer, &snapshot, true);
    assert_current(&direct, &snapshot, true);
    assert_unavailable(&snapshot, identity(11), 21);
}

#[test]
fn reliable_output_without_existing_queue_export_is_unavailable() {
    let mut snapshot = fixture();
    snapshot.links.clear();
    assert_unavailable(&snapshot, identity(10), 20);
    snapshot.nodes[0].queue_id = "queue-1".into();
    assert_unavailable(&snapshot, identity(10), 20);
    snapshot.nodes[0].device_api = "pipewireao.queue".into();
    // Two outputs for one advertised queue identity are not a safe match.
    assert_unavailable(&snapshot, identity(10), 20);
}

#[test]
fn ambiguous_exports_and_multiport_outputs_are_unavailable() {
    let mut snapshot = fixture();
    snapshot.ports.push(port(23, 12, PortDirection::Output));
    assert_unavailable(&snapshot, identity(10), 20);
    snapshot.ports.pop();
    let duplicate = snapshot.links[0].clone();
    snapshot.links.push(duplicate);
    assert_unavailable(&snapshot, identity(10), 20);
    snapshot.links.pop();
    let mut output = snapshot.nodes[2].clone();
    output.identity = Some(identity(13));
    snapshot.nodes.push(output);
    assert_unavailable(&snapshot, identity(12), 22);
}

#[test]
fn serial_generation_and_mapping_changes_invalidate_selection() {
    let snapshot = fixture();
    let selection = PortObservation::resolve(&snapshot, identity(10), 20).unwrap();
    for port_index in 0..3 {
        let mut changed = snapshot.clone();
        changed.ports[port_index].object_serial = Some(9999);
        assert_current(&selection, &changed, false);
        changed.ports[port_index].object_serial = None;
        assert_current(&selection, &changed, false);
    }
    for node_index in 0..3 {
        let mut changed = snapshot.clone();
        changed.nodes[node_index]
            .identity
            .as_mut()
            .unwrap()
            .object_serial = Some(9999);
        assert_current(&selection, &changed, false);
    }
    let mut changed = snapshot.clone();
    changed.connection_generation = Some(ConnectionGeneration(2));
    assert_current(&selection, &changed, false);
    changed = snapshot.clone();
    changed.connection_status = ConnectionStatus::Disconnected;
    assert_current(&selection, &changed, false);
    changed = snapshot.clone();
    changed.nodes[2].queue_id = "replacement".into();
    assert_current(&selection, &changed, false);
    changed = snapshot;
    changed.links.clear();
    assert_current(&selection, &changed, false);
}

#[test]
fn replacement_link_invalidates_the_producer_route_only() {
    let mut snapshot = fixture();
    let producer = PortObservation::resolve(&snapshot, identity(10), 20).unwrap();
    let direct = PortObservation::resolve(&snapshot, identity(12), 22).unwrap();
    let mut encoded = serde_json::to_value(&producer).unwrap();
    let roundtrip: PortObservation = serde_json::from_value(encoded.clone()).unwrap();
    assert_eq!(roundtrip, producer);
    encoded.as_object_mut().unwrap().remove("link");
    let legacy_producer: PortObservation = serde_json::from_value(encoded).unwrap();
    assert_current(&legacy_producer, &snapshot, false);
    let direct_proof = serde_json::to_value(&direct).unwrap();
    assert!(direct_proof.get("link").is_none());
    assert_eq!(
        serde_json::from_value::<PortObservation>(direct_proof).unwrap(),
        direct
    );

    snapshot.links[0].state = "paused".into();
    assert_current(&producer, &snapshot, true);
    let observation = ObservationId::new("producer-port", ViewBinding::Source);
    let mut model = ClientModel::default();
    model.reduce_event(graph_event(snapshot.clone(), 1));
    assert!(matches!(
        model
            .reduce_intent(ClientIntent::RequestPortObservation {
                observation,
                port: Box::new(producer.clone()),
            })
            .as_slice(),
        [AdapterRequest::RequestPortObservation { .. }]
    ));

    snapshot.links[0].object_serial = Some(3031);
    assert_current(&producer, &snapshot, false);
    assert_current(&direct, &snapshot, true);
    assert!(matches!(
        model
            .reduce_event(graph_event(snapshot.clone(), 2))
            .as_slice(),
        [AdapterRequest::StopObservation {
            kind: ObservationKind::NdArray,
            ..
        }]
    ));
    snapshot.links[0].object_serial = Some(3030);
    snapshot.links[0].id = 31;
    assert_current(&producer, &snapshot, false);
    snapshot.links[0].object_serial = None;
    assert_unavailable(&snapshot, identity(10), 20);
    assert_current(&direct, &snapshot, true);
}

#[test]
fn pinned_model_stops_on_port_replacement_and_never_rebinds_by_name() {
    let snapshot = fixture();
    let port = PortObservation::resolve(&snapshot, identity(12), 22).unwrap();
    let observation = ObservationId::new("port-view", ViewBinding::Source);
    let mut model = ClientModel::default();
    model.reduce_event(graph_event(snapshot.clone(), 1));
    let requests = model.reduce_intent(ClientIntent::RequestPortObservation {
        observation: observation.clone(),
        port: Box::new(port.clone()),
    });
    assert!(
        matches!(&requests[..], [AdapterRequest::RequestPortObservation { port, .. }] if port.source == identity(12))
    );
    assert!(
        model
            .reduce_intent(ClientIntent::RequestPortObservation {
                observation: observation.clone(),
                port: Box::new(port),
            })
            .is_empty()
    );
    assert!(model.reconcile_observations().is_empty());

    let mut replaced = snapshot;
    replaced.ports[2].object_serial = Some(9999);
    let requests = model.reduce_event(graph_event(replaced.clone(), 2));
    assert!(matches!(
        &requests[..],
        [AdapterRequest::StopObservation {
            kind: ObservationKind::NdArray,
            ..
        }]
    ));
    assert_eq!(
        model
            .snapshot()
            .observation(&observation, ObservationKind::NdArray)
            .unwrap()
            .state,
        ObservationState::Stale
    );
    model.adapter_submission_succeeded(&requests[0]);
    assert!(model.reconcile_observations().is_empty());
    replaced.nodes[2].identity.as_mut().unwrap().object_serial = Some(9999);
    assert!(model.reduce_event(graph_event(replaced, 3)).is_empty());
    assert_eq!(
        model
            .snapshot()
            .observation(&observation, ObservationKind::NdArray)
            .unwrap()
            .source,
        identity(12)
    );
}

#[test]
fn port_observation_requires_declared_non_gating_queue_profile() {
    let snapshot = fixture();
    let selection = PortObservation::resolve(&snapshot, identity(12), 22).unwrap();
    for (key, unsafe_value) in [
        ("queue.storage", "lease"),
        ("queue.overflow", "backpressure"),
        ("queue.max-buffers", "2"),
        ("node.reliable", "true"),
    ] {
        let mut changed = snapshot.clone();
        std::sync::Arc::make_mut(&mut changed.nodes[2].info_properties)
            .insert(key.into(), unsafe_value.into());
        assert!(!selection.is_current(&changed), "{key}");
        assert!(PortObservation::resolve(&changed, identity(12), 22).is_none());
    }
    for key in ["queue.storage", "queue.overflow", "queue.max-buffers"] {
        let mut changed = snapshot.clone();
        std::sync::Arc::make_mut(&mut changed.nodes[2].info_properties).remove(key);
        assert!(!selection.is_current(&changed), "missing {key}");
    }
}
