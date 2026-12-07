use super::*;
use crate::client::{
    AdapterEvent, AdapterRequest, ClientIntent, ClientModel, ConnectionGeneration, GraphSnapshot,
    LinkSnapshot, ObservationId, ObservationKind, ObservationState, ViewBinding,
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
    assert!(producer.is_current(&snapshot));
    assert!(direct.is_current(&snapshot));
    assert!(PortObservation::resolve(&snapshot, identity(11), 21).is_none());
}

#[test]
fn reliable_output_without_existing_queue_export_is_unavailable() {
    let mut snapshot = fixture();
    snapshot.links.clear();
    assert!(PortObservation::resolve(&snapshot, identity(10), 20).is_none());
    snapshot.nodes[0].queue_id = "queue-1".into();
    assert!(PortObservation::resolve(&snapshot, identity(10), 20).is_none());
    snapshot.nodes[0].device_api = "pipewireao.queue".into();
    // Two outputs for one advertised queue identity are not a safe match.
    assert!(PortObservation::resolve(&snapshot, identity(10), 20).is_none());
}

#[test]
fn ambiguous_exports_and_multiport_outputs_are_unavailable() {
    let mut snapshot = fixture();
    snapshot.ports.push(port(23, 12, PortDirection::Output));
    assert!(PortObservation::resolve(&snapshot, identity(10), 20).is_none());
    snapshot.ports.pop();
    let duplicate = snapshot.links[0].clone();
    snapshot.links.push(duplicate);
    assert!(PortObservation::resolve(&snapshot, identity(10), 20).is_none());
    snapshot.links.pop();
    let mut output = snapshot.nodes[2].clone();
    output.identity = Some(identity(13));
    snapshot.nodes.push(output);
    assert!(PortObservation::resolve(&snapshot, identity(12), 22).is_none());
}

#[test]
fn serial_generation_and_mapping_changes_invalidate_selection() {
    let snapshot = fixture();
    let selection = PortObservation::resolve(&snapshot, identity(10), 20).unwrap();
    for port_index in 0..3 {
        let mut changed = snapshot.clone();
        changed.ports[port_index].object_serial = Some(9999);
        assert!(!selection.is_current(&changed), "port {port_index}");
        changed.ports[port_index].object_serial = None;
        assert!(!selection.is_current(&changed));
    }
    for node_index in 0..3 {
        let mut changed = snapshot.clone();
        changed.nodes[node_index]
            .identity
            .as_mut()
            .unwrap()
            .object_serial = Some(9999);
        assert!(!selection.is_current(&changed), "node {node_index}");
    }
    let mut changed = snapshot.clone();
    changed.connection_generation = Some(ConnectionGeneration(2));
    assert!(!selection.is_current(&changed));
    changed = snapshot.clone();
    changed.nodes[2].queue_id = "replacement".into();
    assert!(!selection.is_current(&changed));
    changed = snapshot;
    changed.links.clear();
    assert!(!selection.is_current(&changed));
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
    assert!(!legacy_producer.is_current(&snapshot));
    let direct_proof = serde_json::to_value(&direct).unwrap();
    assert!(direct_proof.get("link").is_none());
    assert_eq!(
        serde_json::from_value::<PortObservation>(direct_proof).unwrap(),
        direct
    );

    snapshot.links[0].state = "paused".into();
    assert!(producer.is_current(&snapshot));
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
    assert!(!producer.is_current(&snapshot));
    assert!(direct.is_current(&snapshot));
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
    assert!(!producer.is_current(&snapshot));
    snapshot.links[0].object_serial = None;
    assert!(PortObservation::resolve(&snapshot, identity(10), 20).is_none());
    assert!(direct.is_current(&snapshot));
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
