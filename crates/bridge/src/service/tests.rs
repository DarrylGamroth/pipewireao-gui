use super::*;
use crate::{observation::SharedObservations, pipewire_worker::PipeWireWorker};
use pipewireao_gui::bridge_protocol::Header;
use std::collections::VecDeque;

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
    let session = test_session(PipeWireWorker::for_test_snapshot(snapshot.clone()));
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
        let reply = handle_session(&session, &snapshot, sample_path, &mut None, request, false)
            .unwrap()
            .unwrap();
        let Value::Struct(fields) = reply else {
            panic!("registry")
        };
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
            handle_session(&session, &snapshot, sample_path, &mut None, request, false).unwrap(),
            Some(Value::Struct(vec![
                id(3),
                long(9),
                long(0),
                long(0),
                id(spa::sys::SPA_PARAM_Props),
                Value::Struct(vec![Value::Struct(vec![
                    id(0),
                    Value::Bytes(props.clone())
                ])]),
            ]))
        );
    }
}

#[test]
fn rejects_unsupported_requests_and_stale_generations() {
    let worker = PipeWireWorker::for_test();
    let snapshot = worker.snapshot();
    let session = test_session(worker);
    let payload = wire::pod(&Value::Struct(vec![])).unwrap();
    let mut subscription = None;
    for kind in [Kind::Hello, Kind::Sample, Kind::Error] {
        let request = bridge_protocol::Message {
            header: Header {
                kind,
                request_id: 1,
                generation: snapshot.generation,
            },
            payload: &payload,
        };
        assert_eq!(
            handle_session(
                &session,
                &snapshot,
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
            generation: snapshot.generation + 1,
        },
        payload: &payload,
    };
    assert_eq!(
        handle_session(
            &session,
            &snapshot,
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

#[derive(Default)]
struct MemoryTransport {
    incoming: VecDeque<Receive>,
    outgoing: Vec<Vec<u8>>,
    limits: Vec<usize>,
}
impl BinaryTransport for MemoryTransport {
    fn receive(&mut self, max_bytes: usize) -> Result<Receive, String> {
        self.limits.push(max_bytes);
        Ok(self.incoming.pop_front().unwrap_or(Receive::Closed))
    }
    fn send(&mut self, bytes: Vec<u8>) -> Result<(), String> {
        self.outgoing.push(bytes);
        Ok(())
    }
    fn close(&mut self) -> Result<(), String> {
        Ok(())
    }
}

#[test]
fn registry_roundtrip_uses_only_an_owned_binary_transport() {
    let request = wire::message(Kind::Registry, 44, 0, Value::Struct(vec![])).unwrap();
    let mut transport = MemoryTransport {
        incoming: [
            Receive::Control,
            Receive::Idle,
            Receive::Binary(request),
            Receive::Closed,
        ]
        .into_iter()
        .collect(),
        ..MemoryTransport::default()
    };
    connection(
        &mut transport,
        PipeWireWorker::for_test(),
        false,
        &SharedObservations::new("absent-test".into()),
    )
    .unwrap();
    assert_eq!(transport.outgoing.len(), 3);
    let hello = bridge_protocol::decode(&transport.outgoing[0], wire::MAX_REPLY).unwrap();
    assert_eq!(hello.header.kind, Kind::Hello);
    let fields = wire::fields(hello.payload).unwrap();
    assert!(matches!(fields[1], Value::Bool(true)));
    let initial = bridge_protocol::decode(&transport.outgoing[1], wire::MAX_REPLY).unwrap();
    let response = bridge_protocol::decode(&transport.outgoing[2], wire::MAX_REPLY).unwrap();
    assert_eq!(initial.header.kind, Kind::Registry);
    assert_eq!(response.header.kind, Kind::Registry);
    assert_eq!(response.header.request_id, 44);
    assert_eq!(response.payload, initial.payload);
    assert_eq!(
        transport.limits,
        vec![Endpoint::Events { full: false }.max_request(); 4]
    );
}

#[test]
fn service_rejects_oversized_input_even_if_an_adapter_violates_its_bound() {
    let mut transport = MemoryTransport {
        incoming: [Receive::Binary(vec![
            0;
            Endpoint::Events { full: false }
                .max_request()
                + 1
        ])]
        .into_iter()
        .collect(),
        ..MemoryTransport::default()
    };
    let result = connection(
        &mut transport,
        PipeWireWorker::for_test(),
        false,
        &SharedObservations::new("absent-test".into()),
    );
    assert_eq!(
        result.unwrap_err(),
        "binary request exceeds service byte budget"
    );
    assert_eq!(transport.outgoing.len(), 2);
}
