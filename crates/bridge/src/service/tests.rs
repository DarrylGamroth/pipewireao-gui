use super::{
    Profile,
    observation::handle_session,
    wire::{self, id, long},
};
use crate::backend::ObservationSession;
use crate::{observation::SharedObservations, pipewire_worker::PipeWireWorker};
use pipewire::spa::{self, pod::Value};
use pipewireao_gui::bridge_protocol::{self, Header, Kind};
use std::sync::Arc;

fn test_session(worker: PipeWireWorker) -> ObservationSession {
    ObservationSession::from_worker(
        worker,
        Arc::new(SharedObservations::new("absent-test".into())),
        Profile::Restricted,
    )
}

#[test]
fn registry_requests_use_endpoint_projection_and_parameters_remain_exact() {
    use crate::pipewire_worker::{ConnectionStatus, NodeSnapshot};
    use std::collections::BTreeMap;
    let mut snapshot = PipeWireWorker::for_test().snapshot();
    snapshot.connection_status = ConnectionStatus::Connected;
    let props = wire::pod(&Value::Struct(vec![Value::String(
        "opaque parameter body".into(),
    )]))
    .unwrap();
    snapshot.nodes.push(NodeSnapshot {
        id: 3,
        object_serial: Some(9),
        info_properties: Arc::new(BTreeMap::from([("instrument".into(), "x".repeat(33_000))])),
        props: Arc::new(vec![(0, props.clone())]),
        ..Default::default()
    });
    let session = test_session(PipeWireWorker::for_test_snapshot(snapshot));
    let snapshot = session.raw_snapshot().unwrap();
    for sample_path in [false, true] {
        let payload = wire::pod(&Value::Struct(vec![])).unwrap();
        let request = bridge_protocol::Message {
            header: Header {
                kind: Kind::Registry,
                request_id: 1,
                generation: snapshot.generation,
            },
            payload: &payload,
        };
        let reply = handle_session(
            &session,
            &snapshot,
            snapshot.generation,
            sample_path,
            &mut None,
            request,
            false,
        )
        .unwrap()
        .unwrap();
        let expected = wire::message(
            Kind::Registry,
            request.header.request_id,
            request.header.generation,
            wire::registry(
                &snapshot,
                session.wire_status(&snapshot, sample_path),
                if sample_path {
                    wire::RegistryProjection::Samples
                } else {
                    wire::RegistryProjection::Full
                },
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(reply, expected);
        let peer = session
            .registry_message(
                &snapshot,
                session.wire_status(&snapshot, sample_path),
                sample_path,
                91,
                snapshot.generation + 1,
            )
            .unwrap();
        let peer = bridge_protocol::decode(&peer, wire::MAX_REPLY).unwrap();
        let reply = bridge_protocol::decode(&reply, wire::MAX_REPLY).unwrap();
        assert_eq!(peer.payload, reply.payload);
        assert_eq!(peer.header.request_id, 91);
        assert_eq!(peer.header.generation, snapshot.generation + 1);
        assert_eq!(reply.header, request.header);
        let fields = wire::fields(reply.payload).unwrap();
        let Value::Struct(nodes) = &fields[3] else {
            panic!("nodes")
        };
        let Value::Struct(node) = &nodes[0] else {
            panic!("node")
        };
        assert!(
            matches!(&node[10], Value::Struct(rows) if rows.len() == usize::from(!sample_path))
        );
        let parameters = vec![id(3), long(9), id(spa::sys::SPA_PARAM_Props)];
        let payload = wire::pod(&Value::Struct(parameters)).unwrap();
        let request = bridge_protocol::Message {
            header: Header {
                kind: Kind::Parameters,
                request_id: 2,
                generation: snapshot.generation,
            },
            payload: &payload,
        };
        assert_eq!(
            wire::fields(
                bridge_protocol::decode(
                    &handle_session(
                        &session,
                        &snapshot,
                        snapshot.generation,
                        sample_path,
                        &mut None,
                        request,
                        false
                    )
                    .unwrap()
                    .unwrap(),
                    wire::MAX_REPLY,
                )
                .unwrap()
                .payload
            )
            .unwrap(),
            vec![
                id(3),
                long(9),
                long(0),
                long(0),
                id(spa::sys::SPA_PARAM_Props),
                Value::Struct(vec![Value::Struct(vec![
                    id(0),
                    Value::Bytes(props.clone())
                ])]),
            ]
        );
    }
}

#[test]
fn rejects_unsupported_requests_and_stale_generations() {
    let worker = PipeWireWorker::for_test();
    let session = test_session(worker);
    let snapshot = session.raw_snapshot().unwrap();
    let peer_generation = snapshot.generation + 1;
    let payload = wire::pod(&Value::Struct(vec![])).unwrap();
    let mut subscription = None;
    for kind in [Kind::Hello, Kind::Sample, Kind::Error] {
        let request = bridge_protocol::Message {
            header: Header {
                kind,
                request_id: 1,
                generation: peer_generation,
            },
            payload: &payload,
        };
        assert_eq!(
            handle_session(
                &session,
                &snapshot,
                peer_generation,
                false,
                &mut subscription,
                request,
                false,
            )
            .unwrap_err(),
            "unsupported operation on this read-only endpoint"
        );
    }
    let request = bridge_protocol::Message {
        header: Header {
            kind: Kind::Registry,
            request_id: 1,
            generation: snapshot.generation,
        },
        payload: &payload,
    };
    assert_eq!(
        handle_session(
            &session,
            &snapshot,
            peer_generation,
            false,
            &mut subscription,
            request,
            false,
        )
        .unwrap_err(),
        "stale native connection generation"
    );
    assert!(subscription.is_none());
}
