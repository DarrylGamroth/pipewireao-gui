use super::*;
use pipewireao_gui::bridge_protocol::Header;
use tungstenite::client::IntoClientRequest;

#[cfg(target_os = "linux")]
#[path = "engineering_live_tests.rs"]
mod engineering_live_tests;

#[tokio::test]
async fn upgraded_socket_writes_outlive_the_http_stall_timeout() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt, duplex};

    let (socket, mut peer) = duplex(1);
    let upgraded = Arc::new(AtomicBool::new(false));
    let mut socket = HttpStream::new(socket, Arc::clone(&upgraded));

    assert_eq!(
        socket.write_all(b"ab").await.unwrap_err().kind(),
        io::ErrorKind::TimedOut
    );

    upgraded.store(true, Ordering::Relaxed);
    // The peer still holds the first byte. The HTTP timeout no longer applies.
    let stall = HTTP_WRITE_TIMEOUT + Duration::from_millis(100);
    assert!(
        tokio::time::timeout(stall, socket.write_all(b"c"))
            .await
            .is_err()
    );
    assert_eq!(peer.read_u8().await.unwrap(), b'a');
    socket.write_all(b"c").await.unwrap();
    assert_eq!(peer.read_u8().await.unwrap(), b'c');
}

#[test]
fn rtc_control_capability_is_explicit_and_uses_its_own_protocol() {
    assert!(
        !Config::parse(["--no-auth".to_owned()].into_iter())
            .unwrap()
            .unwrap()
            .service
            .allow_rtc_controls
    );
    let empty = Config::parse(
        ["--no-auth", "--allow-rtc-controls"]
            .map(str::to_owned)
            .into_iter(),
    )
    .unwrap()
    .unwrap();
    assert!(empty.service.allow_rtc_controls);
    assert!(
        empty
            .service
            .view_document
            .as_ref()
            .unwrap()
            .session()
            .is_none()
    );
    let mut file = tempfile::NamedTempFile::new().unwrap();
    write!(
        file,
        "schema_version: 11\nsession: {{label: selected, graphs: [graph]}}\nview: []\n"
    )
    .unwrap();
    let config = Config::parse(
        vec![
            "--no-auth".into(),
            "--allow-rtc-controls".into(),
            "--view-config".into(),
            file.path().to_string_lossy().into_owned(),
        ]
        .into_iter(),
    )
    .unwrap()
    .unwrap();
    assert!(config.service.allow_rtc_controls);
    let mut config = test_config("127.0.0.1:8080".parse().unwrap());
    config.token = None;
    let mut request = "ws://127.0.0.1:8080/rtc".into_client_request().unwrap();
    request
        .headers_mut()
        .insert("Origin", "http://127.0.0.1:8080".parse().unwrap());
    request.headers_mut().insert(
        "Sec-WebSocket-Protocol",
        pipewireao_gui::rtc_bridge::PROTOCOL.parse().unwrap(),
    );
    assert!(authorized_protocol(
        &request,
        &config,
        pipewireao_gui::rtc_bridge::PROTOCOL
    ));
    assert!(!authorized(&request, &config));
    request
        .headers_mut()
        .insert("Origin", "http://other.invalid".parse().unwrap());
    assert!(!authorized_protocol(
        &request,
        &config,
        pipewireao_gui::rtc_bridge::PROTOCOL
    ));
}

#[test]
fn no_auth_is_explicit_and_preserves_host_origin_and_protocol_checks() {
    assert!(Config::parse(std::iter::empty()).is_err());
    let mut config = match Config::parse(["--no-auth".to_owned()].into_iter()) {
        Ok(Some(config)) => config,
        _ => panic!("explicit no-auth mode was rejected"),
    };
    assert!(config.token.is_none());
    config.origin = Some("http://127.0.0.1:8080".to_owned());
    let mut ws = "ws://127.0.0.1:8080/events".into_client_request().unwrap();
    ws.headers_mut()
        .insert("Origin", "http://127.0.0.1:8080".parse().unwrap());
    ws.headers_mut()
        .insert("Sec-WebSocket-Protocol", PROTOCOL.parse().unwrap());
    assert!(authorized(&ws, &config));
    for retired in ["pipewireao-bridge.v1", "pipewireao-bridge.v2"] {
        ws.headers_mut()
            .insert("Sec-WebSocket-Protocol", retired.parse().unwrap());
        assert!(!authorized(&ws, &config), "retired protocol {retired}");
    }
    ws.headers_mut()
        .insert("Sec-WebSocket-Protocol", PROTOCOL.parse().unwrap());
    ws.headers_mut()
        .insert("Origin", "http://attacker.invalid".parse().unwrap());
    assert!(!authorized(&ws, &config));
    ws.headers_mut()
        .insert("Origin", "http://127.0.0.1:8080".parse().unwrap());
    ws.headers_mut().remove("Sec-WebSocket-Protocol");
    assert!(!authorized(&ws, &config));
    let http = b"GET /view-config.yaml HTTP/1.1\r\nHost: 127.0.0.1:8080\r\n\r\n";
    assert!(authorized_config(http, &config));
    assert!(!authorized_config(
        b"GET /view-config.yaml HTTP/1.1\r\nHost: attacker.invalid\r\n\r\n",
        &config
    ));
    assert!(
        Config::parse(
            ["--no-auth", "--token-file", "/unused"]
                .map(str::to_owned)
                .into_iter()
        )
        .is_err()
    );
}

#[test]
fn network_listener_requires_explicit_opt_in_and_keeps_authentication() {
    let mut token_file = tempfile::NamedTempFile::new().unwrap();
    write!(token_file, "{}", "a".repeat(64)).unwrap();
    let args = vec![
        "--token-file".to_owned(),
        token_file.path().to_str().unwrap().to_owned(),
        "--listen".to_owned(),
        "192.0.2.10:8080".to_owned(),
    ];
    assert!(Config::parse(args.clone().into_iter()).is_err());
    let mut opted_in = args;
    opted_in.push("--allow-insecure-network".to_owned());
    let mut config = match Config::parse(opted_in.into_iter()) {
        Ok(Some(config)) => config,
        _ => panic!("explicit network listener was rejected"),
    };
    config.origin = Some(format!("http://{}", config.listen));
    assert!(authorized(
        &request(
            &config,
            "http://192.0.2.10:8080",
            config.token.as_deref().unwrap()
        ),
        &config
    ));
    assert!(!authorized(
        &request(&config, "http://192.0.2.10:8080", &"b".repeat(64)),
        &config
    ));
    assert!(!authorized(
        &request(
            &config,
            "http://attacker.invalid",
            config.token.as_deref().unwrap()
        ),
        &config
    ));
}

fn source() -> NodeIdentity {
    NodeIdentity::with_object_serial(ConnectionGeneration(7), 3, Some(9))
}

fn ndarray_fixture(bytes: Vec<u8>) -> crate::pipewire_worker::SamplePollSnapshot {
    let mut samples = PipeWireWorker::for_test().sample_poll_snapshot();
    samples.ndarray_frames.insert(
        3,
        crate::pipewire_worker::NdArrayFrameSnapshot {
            metadata_records: Vec::new(),
            trigger_classification: None,
            optical_classification: None,
            acquisition: None,
            node_id: 3,
            sample_revision: 11,
            header: None,
            native_shape: vec![(bytes.len() / 4) as u32],
            native_rank: 1,
            rows: 1,
            columns: (bytes.len() / 4) as u32,
            element_type: spa::param::format::ElementType::F32Le,
            layout: spa::param::format::NdArrayLayout::RowMajor,
            schema: "bridge/test-f32/1".into(),
            bytes: Arc::new(crate::pipewire_worker::ReusableBytes::for_test(bytes)),
        },
    );
    samples
}

#[test]
fn native_ndarray_copy_preserves_shape_header_and_numeric_bits() {
    let bits = [0x7fc0_1234u32, 0x8000_0000, 0x7f80_0000, 0xff80_0000];
    let bytes = bits
        .iter()
        .flat_map(|x| x.to_le_bytes())
        .collect::<Vec<_>>();
    let (revision, metadata, copied) = sample(
        ndarray_fixture(bytes.clone()),
        source(),
        ObservationKind::NdArray,
        None,
    )
    .unwrap()
    .unwrap();
    assert_eq!(revision, 11);
    assert_eq!(bytes, copied);
    let fields = wire::fields(&metadata).unwrap();
    assert!(matches!(&fields[4], Value::Struct(shape) if shape == &vec![id(4)]));
    assert!(matches!(&fields[7], Value::String(schema) if schema == "bridge/test-f32/1"));
    assert!(matches!(fields[8], Value::None));
    assert!(matches!(fields[9], Value::Bool(false)));
}

#[test]
fn native_rank_three_sample_preserves_full_shape_and_both_layouts() {
    use spa::param::format::NdArrayLayout;
    let bytes: Vec<u8> = (0..30u32).flat_map(u32::to_le_bytes).collect();
    for layout in [NdArrayLayout::RowMajor, NdArrayLayout::ColumnMajor] {
        let mut native = ndarray_fixture(bytes.clone());
        let frame = native.ndarray_frames.get_mut(&3).unwrap();
        frame.native_shape = vec![2, 3, 5];
        frame.native_rank = 3;
        frame.rows = 3;
        frame.columns = 5;
        frame.layout = layout;
        let (_, metadata, payload) = sample(native, source(), ObservationKind::NdArray, None)
            .unwrap()
            .unwrap();
        let fields = wire::fields(&metadata).unwrap();
        assert_eq!(fields[4], Value::Struct(vec![id(2), id(3), id(5)]));
        assert_eq!(fields[6], id(layout.as_raw()));
        assert_eq!(payload, bytes);
    }
}

#[test]
fn shared_payload_copy_does_not_hide_an_established_selectors_boundary() {
    use pipewireao_gui::{client::NdArraySelection, operator_view::OpticalClassification};
    let selection = NdArraySelection {
        optical_classification: Some(OpticalClassification::Fringed),
        trigger_state: None,
    };
    let mut samples = ndarray_fixture(vec![0; 4]);
    let frame = samples.ndarray_frames.get_mut(&3).unwrap();
    frame.optical_classification = selection.optical_classification;
    samples
        .ndarray_optical_frames
        .insert((3, OpticalClassification::Fringed), frame.clone());
    let mut copied = std::collections::BTreeMap::new();
    let raw = crate::observation::copy_for_selection(
        &samples,
        source(),
        ObservationKind::NdArray,
        None,
        4,
        NdArraySelection::default(),
        &mut copied,
    )
    .unwrap()
    .unwrap();
    let selected = crate::observation::copy_for_selection(
        &samples,
        source(),
        ObservationKind::NdArray,
        Some(10),
        4,
        selection,
        &mut copied,
    )
    .unwrap()
    .unwrap();
    assert!(Arc::ptr_eq(&raw, &selected));
    samples.invalidations.push((
        (ObservationKind::NdArray, 3),
        SampleInvalidation::AcquisitionBoundary,
    ));
    assert!(
        crate::observation::copy_for_selection(
            &samples,
            source(),
            ObservationKind::NdArray,
            None,
            4,
            NdArraySelection::default(),
            &mut copied
        )
        .unwrap()
        .is_some()
    );
    assert!(
        crate::observation::copy_for_selection(
            &samples,
            source(),
            ObservationKind::NdArray,
            Some(10),
            4,
            selection,
            &mut copied
        )
        .is_err()
    );
}

#[test]
fn initial_ndarray_boundaries_allow_waiting_and_the_first_fresh_sample() {
    let acquisition = pipewireao_gui::client::SampleAcquisition {
        domain: [1; 16],
        generation: 2,
        sequence: 99,
    };
    // Format negotiation and the first Acquisition epoch can arrive in separate
    // polls, before any sample, or alongside the first owned replacement frame.
    for fresh_frame in [false, true] {
        let mut samples = ndarray_fixture(vec![0; 4]);
        samples.ndarray_frames.get_mut(&3).unwrap().acquisition = Some(acquisition);
        if !fresh_frame {
            samples.ndarray_frames.clear();
        }
        samples.invalidations.push((
            (ObservationKind::NdArray, 3),
            SampleInvalidation::AcquisitionBoundary,
        ));
        let received = sample(samples, source(), ObservationKind::NdArray, None)
            .expect("initial boundary must not retire a healthy pending observation");
        assert_eq!(received.is_some(), fresh_frame);
        if let Some((revision, metadata, bytes)) = received {
            assert_eq!(revision, 11);
            let pipewireao_gui::client::SampleSnapshot::NdArray(frame) =
                wire::project_sample(&metadata, source(), bytes).unwrap()
            else {
                panic!("ndarray")
            };
            assert_eq!(frame.acquisition, Some(acquisition));
        } else {
            assert!(
                sample(
                    ndarray_fixture(vec![0; 4]),
                    source(),
                    ObservationKind::NdArray,
                    None,
                )
                .unwrap()
                .is_some()
            );
        }
    }
}

#[test]
fn ndarray_boundaries_after_a_sample_and_reported_failures_still_invalidate() {
    for (previous, invalidation) in [
        (Some(10), SampleInvalidation::AcquisitionBoundary),
        (
            None,
            SampleInvalidation::Retired(Some("invalid acquisition payload".to_owned())),
        ),
        (
            Some(10),
            SampleInvalidation::Retired(Some("sample stream failed".to_owned())),
        ),
    ] {
        for fresh_frame in [false, true] {
            let mut samples = ndarray_fixture(vec![0; 4]);
            if !fresh_frame {
                samples.ndarray_frames.clear();
            }
            samples
                .invalidations
                .push(((ObservationKind::NdArray, 3), invalidation.clone()));
            assert!(sample(samples, source(), ObservationKind::NdArray, previous).is_err());
        }
    }
}

#[test]
fn diagnostic_free_retirement_before_first_sample_is_fatal() {
    for fresh_frame in [false, true] {
        let mut samples = ndarray_fixture(vec![0; 4]);
        if !fresh_frame {
            samples.ndarray_frames.clear();
        }
        samples.invalidations.push((
            (ObservationKind::NdArray, 3),
            SampleInvalidation::Retired(None),
        ));
        assert!(sample(samples, source(), ObservationKind::NdArray, None).is_err());
    }
}

#[test]
fn retirement_invalidates_previous_sample_even_with_credit_occupied() {
    let bytes = vec![0; 16];
    assert!(
        sample(
            ndarray_fixture(bytes.clone()),
            source(),
            ObservationKind::NdArray,
            None
        )
        .unwrap()
        .is_some()
    );
    let mut retired = ndarray_fixture(bytes);
    retired.ndarray_frames.clear();
    retired.invalidations.push((
        (ObservationKind::NdArray, 3),
        SampleInvalidation::Retired(Some("format retired".into())),
    ));
    let mut window = Window::default();
    window.sent(Instant::now()).unwrap();
    assert!(window.outstanding.is_some());
    // The connection invokes this guard before testing its credit window.
    assert!(check_invalidation(&retired, source(), ObservationKind::NdArray, Some(11)).is_err());
    assert!(sample(retired, source(), ObservationKind::NdArray, None).is_err());
}

#[test]
fn sample_chunks_reassemble_exactly_and_need_ack_before_next_frame() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let bytes = (0..247_808).map(|i| (i % 251) as u8).collect::<Vec<_>>();
    let expected = bytes.clone();
    let metadata = wire::pod(&Value::Struct(vec![id(352), id(352)])).unwrap();
    let expected_metadata = metadata.clone();
    let server = thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut socket = tungstenite::accept(Transport {
            prefix: Cursor::new(vec![]),
            stream,
        })
        .unwrap();
        socket
            .get_mut()
            .stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        socket
            .get_mut()
            .stream
            .set_write_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut window = Window::default();
        send_sample(&mut socket, &mut window, 7, &metadata, &bytes).unwrap();
        assert!(send_sample(&mut socket, &mut window, 7, &metadata, &bytes).is_err());
        let Message::Binary(ack) = socket.read().unwrap() else {
            panic!("expected ACK")
        };
        let ack = bridge_protocol::decode(&ack, wire::MAX_REQUEST).unwrap();
        assert_eq!(ack.header.kind, Kind::Ack);
        window.ack(ack.header.request_id).unwrap();
        send_sample(&mut socket, &mut window, 7, &metadata, &bytes[..4]).unwrap();
    });
    let (mut socket, _) = tungstenite::client::client(
        format!("ws://{address}/samples"),
        TcpStream::connect(address).unwrap(),
    )
    .unwrap();
    let mut received = Vec::new();
    while received.len() < expected.len() {
        let Message::Binary(message) = socket.read().unwrap() else {
            panic!("expected sample chunk")
        };
        let message = bridge_protocol::decode(&message, wire::MAX_REPLY).unwrap();
        assert_eq!(message.header.kind, Kind::Sample);
        assert_eq!(message.header.request_id, 1);
        assert_eq!(message.header.generation, 7);
        let fields = wire::fields(message.payload).unwrap();
        let [
            Value::Long(offset),
            Value::Long(total),
            Value::Bytes(metadata),
            Value::Bytes(chunk),
        ] = fields.as_slice()
        else {
            panic!("invalid chunk")
        };
        assert_eq!(*offset as usize, received.len());
        assert_eq!(*total as usize, expected.len());
        assert_eq!(metadata, &expected_metadata);
        assert!(chunk.len() <= wire::CHUNK_BYTES);
        received.extend_from_slice(chunk);
    }
    assert_eq!(received, expected);
    socket
        .send(Message::Binary(
            wire::message(Kind::Ack, 1, 7, Value::Struct(vec![]))
                .unwrap()
                .into(),
        ))
        .unwrap();
    let Message::Binary(next) = socket.read().unwrap() else {
        panic!("expected next sample")
    };
    assert_eq!(
        bridge_protocol::decode(&next, wire::MAX_REPLY)
            .unwrap()
            .header
            .request_id,
        2
    );
    server.join().unwrap();
}

fn test_config(address: SocketAddr) -> Config {
    Config {
        listen: address,
        allow_insecure_network: false,
        token: Some("a".repeat(64)),
        origin: Some(format!("http://{address}")),
        assets: None,
        service: ServiceConfig {
            remote: format!("bridge-test-absent-{}", std::process::id()),
            ..ServiceConfig::default()
        },
    }
}

fn request(config: &Config, origin: &str, token: &str) -> WsRequest {
    let mut request = format!("ws://{}/events", config.listen)
        .into_client_request()
        .unwrap();
    request
        .headers_mut()
        .insert("Origin", origin.parse().unwrap());
    request.headers_mut().insert(
        "Sec-WebSocket-Protocol",
        format!("{PROTOCOL}, token.{token}").parse().unwrap(),
    );
    request
}

#[test]
fn handshake_requires_token_and_exact_origin_and_host() {
    let config = test_config("127.0.0.1:8080".parse().unwrap());
    let valid = request(
        &config,
        config.origin.as_ref().unwrap(),
        config.token.as_deref().unwrap(),
    );
    assert!(authorized(&valid, &config));
    assert!(!authorized(
        &request(
            &config,
            "http://attacker.invalid",
            config.token.as_deref().unwrap()
        ),
        &config
    ));
    assert!(!authorized(
        &request(&config, config.origin.as_ref().unwrap(), &"b".repeat(64)),
        &config
    ));
    let mut wrong_host = valid;
    wrong_host
        .headers_mut()
        .insert("Host", "attacker.invalid".parse().unwrap());
    assert!(!authorized(&wrong_host, &config));
}

#[test]
fn one_sample_credit_rejects_duplicates_and_expires() {
    let start = Instant::now();
    let mut window = Window::default();
    let first = window.sent(start).unwrap();
    assert!(window.sent(start).is_err());
    assert!(window.ack(first + 1).is_err());
    assert!(!window.expired(start + STALL - Duration::from_millis(1)));
    assert!(window.expired(start + STALL));
    window.ack(first).unwrap();
    assert!(window.ack(first).is_err());
    assert!(window.sent(start).unwrap() > first);
}

#[test]
fn connection_permit_is_bounded_and_released() {
    let count = Arc::new(AtomicUsize::new(0));
    let permit = Permit::reserve(&count, 1).unwrap();
    assert!(Permit::reserve(&count, 1).is_err());
    drop(permit);
    assert!(Permit::reserve(&count, 1).is_ok());
}

#[test]
fn registry_requests_use_endpoint_projection_and_parameters_remain_exact() {
    use crate::pipewire_worker::NodeSnapshot;
    use std::collections::BTreeMap;
    let mut snapshot = PipeWireWorker::for_test().snapshot();
    let props = wire::pod(&Value::Struct(vec![Value::String(
        "opaque parameter body".into(),
    )]))
    .unwrap();
    snapshot.nodes.push(NodeSnapshot {
        id: 3,
        object_serial: Some(9),
        info_properties: Arc::new(BTreeMap::from([("instrument".into(), "x".repeat(33_000))])),
        props: Arc::new(vec![(0, props)]),
        ..Default::default()
    });
    let shared = SharedObservations::new("absent-test".into());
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
        let reply = handle(
            &snapshot,
            sample_path,
            &shared,
            &mut None,
            &mut Window::default(),
            request,
        )
        .unwrap()
        .unwrap();
        assert_eq!(reply, registry(&snapshot, sample_path).unwrap());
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
        let payload = wire::pod(&Value::Struct(parameters.clone())).unwrap();
        let request = bridge_protocol::Message {
            header: Header {
                kind: Kind::Parameters,
                request_id: 2,
                generation: snapshot.generation,
            },
            payload: &payload,
        };
        assert_eq!(
            handle(
                &snapshot,
                sample_path,
                &shared,
                &mut None,
                &mut Window::default(),
                request
            )
            .unwrap(),
            Some(wire::parameters(&snapshot.nodes[0], &parameters).unwrap())
        );
    }
}

#[test]
fn unsupported_requests_and_stale_generations_never_reach_native_mutations() {
    let worker = PipeWireWorker::for_test();
    let snapshot = worker.snapshot();
    let payload = wire::pod(&Value::Struct(vec![])).unwrap();
    let mut subscription = None;
    let mut window = Window::default();
    for kind in [Kind::Hello, Kind::Sample, Kind::Error] {
        let request = bridge_protocol::Message {
            header: Header {
                kind,
                request_id: 1,
                generation: snapshot.generation,
            },
            payload: &payload,
        };
        assert!(
            handle(
                &snapshot,
                false,
                &SharedObservations::new("absent-test".into()),
                &mut subscription,
                &mut window,
                request
            )
            .is_err()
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
    assert!(
        handle(
            &snapshot,
            false,
            &SharedObservations::new("absent-test".into()),
            &mut subscription,
            &mut window,
            request
        )
        .is_err()
    );
    assert!(subscription.is_none());
    assert!(worker.request_results().is_empty());
}

#[test]
fn http_and_rejected_websocket_share_one_listener_without_native_connection() {
    let mut options = test_config("127.0.0.1:0".parse().unwrap());
    options.origin = None;
    let server = Bridge::configured(options).unwrap();
    let address = server.address();
    let mut stream = TcpStream::connect(address).unwrap();
    stream
        .write_all(format!("GET / HTTP/1.1\r\nHost: {address}\r\n\r\n").as_bytes())
        .unwrap();
    let mut body = String::new();
    stream.read_to_string(&mut body).unwrap();
    assert!(body.starts_with("HTTP/1.1 200 OK"));
    assert!(body.contains("/events and /samples"));
    let config = test_config(address);
    let stream = TcpStream::connect(address).unwrap();
    let result = tungstenite::client::client(
        request(
            &config,
            "http://attacker.invalid",
            config.token.as_deref().unwrap(),
        ),
        stream,
    );
    assert!(
        matches!(result, Err(tungstenite::HandshakeError::Failure(tungstenite::Error::Http(response))) if response.status() == 403)
    );
    drop(server);
}

#[test]
fn async_server_serves_other_clients_and_releases_partial_requests_and_upgrades() {
    let mut config = test_config("127.0.0.1:0".parse().unwrap());
    config.origin = None;
    config.token = None;
    config.service.remote = format!("absent-async-server-test-{}", std::process::id());
    let server = Bridge::configured(config).unwrap();
    let address = server.address();
    let mut partial = Vec::new();
    for _ in 0..8 {
        let mut stream = TcpStream::connect(address).unwrap();
        stream.write_all(b"GET / HTTP/1.1\r\nHost: ").unwrap();
        partial.push(stream);
    }
    let mut request = format!("ws://{address}/events")
        .into_client_request()
        .unwrap();
    request
        .headers_mut()
        .insert("Sec-WebSocket-Protocol", PROTOCOL.parse().unwrap());
    let stream = TcpStream::connect(address).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let (mut socket, _) = tungstenite::client::client(request, stream).unwrap();
    let Message::Binary(hello) = socket.read().unwrap() else {
        panic!("Expected binary Hello");
    };
    assert_eq!(
        bridge_protocol::decode(&hello, wire::MAX_REPLY)
            .unwrap()
            .header
            .kind,
        Kind::Hello
    );
    let before = Instant::now();
    drop(server);
    assert!(
        before.elapsed() < Duration::from_secs(5),
        "Shutdown failed to drain connections"
    );
    let replacement = TcpListener::bind(address).unwrap();
    for mut stream in partial {
        stream
            .set_read_timeout(Some(Duration::from_secs(1)))
            .unwrap();
        let mut byte = [0];
        assert!(matches!(stream.read(&mut byte), Ok(0)));
    }
    // At most the initial registry can precede the cancellation close.
    let mut closed = false;
    for _ in 0..4 {
        match socket.read() {
            Ok(Message::Close(_)) | Err(_) => {
                closed = true;
                break;
            }
            _ => {}
        }
    }
    assert!(closed, "Upgrade survived server destruction");
    drop(replacement);
}

#[test]
fn selected_backend_retirement_yields_and_keeps_its_admission_until_complete() {
    struct GatedDrop {
        entered: Option<tokio::sync::oneshot::Sender<()>>,
        release: std::sync::mpsc::Receiver<()>,
    }
    impl Drop for GatedDrop {
        fn drop(&mut self) {
            let _ = self.entered.take().unwrap().send(());
            let _ = self.release.recv();
        }
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let (release, gate) = std::sync::mpsc::channel();
    let fallback = release.clone();
    let (finished, watch) = std::sync::mpsc::channel();
    // Unblock even a broken synchronous destructor so the regression fails
    // finitely rather than hanging the test process.
    let watchdog = thread::spawn(move || {
        if watch.recv_timeout(Duration::from_secs(2)).is_err() {
            let _ = fallback.send(());
        }
    });
    runtime.block_on(async {
        let count = Arc::new(AtomicUsize::new(0));
        let permit = Arc::new(Permit::reserve(&count, 1).unwrap());
        let (entered, waiting) = tokio::sync::oneshot::channel();
        let owner = RequestOwner {
            value: Some(GatedDrop {
                entered: Some(entered),
                release: gate,
            }),
            cleanup: Some(tokio::runtime::Handle::current()),
            permit,
        };
        let before = Instant::now();
        drop(owner);
        assert!(
            before.elapsed() < Duration::from_secs(1),
            "Native destruction blocked the async loop"
        );
        tokio::time::timeout(Duration::from_secs(1), waiting)
            .await
            .unwrap()
            .unwrap();
        assert!(
            Permit::reserve(&count, 1).is_err(),
            "Cleanup released admission before native retirement"
        );
        // The timer must run while the native destructor remains blocked.
        tokio::time::sleep(Duration::from_millis(1)).await;
        release.send(()).unwrap();
        tokio::time::timeout(Duration::from_secs(1), async {
            while count.load(Ordering::Acquire) != 0 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert!(Permit::reserve(&count, 1).is_ok());
    });
    let _ = finished.send(());
    watchdog.join().unwrap();
}

#[test]
fn binary_registry_roundtrip_over_websocket_uses_owned_fixture_only() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut socket = tungstenite::accept(Transport {
            prefix: Cursor::new(vec![]),
            stream,
        })
        .unwrap();
        socket
            .get_mut()
            .stream
            .set_read_timeout(Some(POLL))
            .unwrap();
        socket
            .get_mut()
            .stream
            .set_write_timeout(Some(Duration::from_secs(1)))
            .unwrap();
        connection(
            &mut socket,
            PipeWireWorker::for_test(),
            false,
            &SharedObservations::new("absent-test".into()),
        )
        .unwrap();
    });
    let (mut socket, _) = tungstenite::client::client(
        format!("ws://{address}/events"),
        TcpStream::connect(address).unwrap(),
    )
    .unwrap();
    let Message::Binary(hello) = socket.read().unwrap() else {
        panic!("missing binary Hello")
    };
    let hello = bridge_protocol::decode(&hello, wire::MAX_REPLY).unwrap();
    assert_eq!(hello.header.kind, Kind::Hello);
    let fields = wire::fields(hello.payload).unwrap();
    assert!(matches!(fields[1], Value::Bool(true)));
    assert!(matches!(fields[4], Value::Bool(true)));
    assert!(matches!(socket.read().unwrap(), Message::Binary(_)));
    let request = wire::message(
        Kind::Registry,
        u64::MAX,
        hello.header.generation,
        Value::Struct(vec![]),
    )
    .unwrap();
    socket.send(Message::Binary(request.into())).unwrap();
    let Message::Binary(reply) = socket.read().unwrap() else {
        panic!("missing registry")
    };
    let reply = bridge_protocol::decode(&reply, wire::MAX_REPLY).unwrap();
    assert_eq!(reply.header.request_id, u64::MAX);
    assert_eq!(reply.header.kind, Kind::Registry);
    assert_eq!(wire::fields(reply.payload).unwrap().len(), 6);
    socket.close(None).unwrap();
    drop(socket);
    server.join().unwrap();
}

#[test]
fn view_configuration_requires_bearer_and_exact_host_origin() {
    let config = test_config("127.0.0.1:8080".parse().unwrap());
    let request = format!(
        "GET /view-config.yaml HTTP/1.1\r\nHost: 127.0.0.1:8080\r\nOrigin: http://127.0.0.1:8080\r\nAuthorization: Bearer {}\r\n\r\n",
        config.token.as_deref().unwrap()
    );
    assert!(authorized_config(request.as_bytes(), &config));
    for rejected in [
        request.replace("Bearer ", "Basic "),
        request.replace(
            "Origin: http://127.0.0.1:8080",
            "Origin: http://attacker.invalid",
        ),
        request.replace("Host: 127.0.0.1:8080", "Host: attacker.invalid"),
        request.replace(
            "Authorization: Bearer",
            "Authorization: invalid\r\nAuthorization: Bearer",
        ),
    ] {
        assert!(!authorized_config(rejected.as_bytes(), &config));
    }
}

#[test]
fn standalone_inspection_needs_no_rtc_declaration() {
    let config = Config::from_options(crate::server::Options {
        no_auth: true,
        ..Default::default()
    })
    .unwrap();
    assert!(!config.service.allow_rtc_controls);
    assert!(!config.service.allow_engineering_controls);
    assert!(
        config
            .service
            .view_document
            .as_ref()
            .unwrap()
            .session()
            .is_none()
    );
    assert!(
        config
            .service
            .view_document
            .as_ref()
            .unwrap()
            .views()
            .is_empty()
    );
    assert!(config.service.view_config.is_some());
}

#[test]
fn acquisition_identity_round_trips_without_electrical_fact_duplication() {
    use pipewireao_gui::client::{SampleAcquisition, SampleSnapshot};
    for acquisition in [
        None,
        Some(SampleAcquisition {
            domain: [1; 16],
            generation: 2,
            sequence: 99,
        }),
        Some(SampleAcquisition {
            domain: [1; 16],
            generation: 2,
            sequence: 100,
        }),
        Some(SampleAcquisition {
            domain: [1; 16],
            generation: 2,
            sequence: 101,
        }),
    ] {
        let mut samples = ndarray_fixture(vec![0; 4]);
        samples.ndarray_frames.get_mut(&3).unwrap().acquisition = acquisition;
        let (_, metadata, bytes) = sample(samples, source(), ObservationKind::NdArray, None)
            .unwrap()
            .unwrap();
        let SampleSnapshot::NdArray(frame) =
            wire::project_sample(&metadata, source(), bytes).unwrap()
        else {
            panic!("ndarray")
        };
        assert_eq!(frame.acquisition, acquisition);
        let mut values = wire::fields(&metadata).unwrap();
        assert_eq!(values[9], Value::Bool(acquisition.is_some()));
        values[9] = Value::Bool(acquisition.is_none());
        assert!(
            wire::project_sample(
                &wire::pod(&Value::Struct(values)).unwrap(),
                source(),
                vec![0; 4]
            )
            .is_err()
        );
        if acquisition.is_some() {
            let mut values = wire::fields(&metadata).unwrap();
            if let Value::Struct(fields) = &mut values[10] {
                fields.push(Value::Id(spa::utils::Id(1)));
            }
            assert!(
                wire::project_sample(
                    &wire::pod(&Value::Struct(values)).unwrap(),
                    source(),
                    vec![0; 4]
                )
                .is_err()
            );
            let mut values = wire::fields(&metadata).unwrap();
            if let Value::Struct(fields) = &mut values[10] {
                fields[2] = Value::String("invalid sequence".into());
            }
            assert!(
                wire::project_sample(
                    &wire::pod(&Value::Struct(values)).unwrap(),
                    source(),
                    vec![0; 4]
                )
                .is_err()
            );
        }
    }
}

#[test]
fn rank_three_sample_bridge_keeps_the_quantity_axis_and_exact_bytes() {
    use pipewireao_gui::client::SampleSnapshot;
    let bytes = (0..30)
        .flat_map(|value| (value as f32).to_le_bytes())
        .collect::<Vec<_>>();
    let mut samples = ndarray_fixture(bytes.clone());
    let frame = samples.ndarray_frames.get_mut(&3).unwrap();
    frame.native_rank = 3;
    frame.native_shape = vec![2, 3, 5];
    frame.rows = 3;
    frame.columns = 5;
    let (_, metadata, copied) = sample(samples, source(), ObservationKind::NdArray, None)
        .unwrap()
        .unwrap();
    let SampleSnapshot::NdArray(frame) = wire::project_sample(&metadata, source(), copied).unwrap()
    else {
        panic!("ndarray")
    };
    assert_eq!(
        (
            frame.native_rank,
            frame.native_shape.as_slice(),
            frame.rows,
            frame.columns
        ),
        (3, &[2, 3, 5][..], 3, 5)
    );
    assert_eq!(&frame.bytes[..], &bytes);
}

#[test]
fn listener_exit_notifies_once_and_preserves_the_error() {
    let error: fn() -> Result<(), String> = || Err("listener failure sentinel".into());
    let panic: fn() -> Result<(), String> = || panic!("listener panic sentinel");
    for (run, expected) in [
        (error, "listener failure sentinel"),
        (panic, "Bridge listener panicked"),
    ] {
        let (send, receive) = std::sync::mpsc::channel();
        let mut bridge = Bridge {
            address: "127.0.0.1:0".parse().unwrap(),
            stop: CancellationToken::new(),
            thread: Some(thread::spawn(move || {
                notify_on_exit(run, move || send.send(()).unwrap())
            })),
        };
        receive.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(bridge.join().unwrap().unwrap_err(), expected);
        assert!(bridge.join().is_none());
        assert_eq!(
            receive.try_recv(),
            Err(std::sync::mpsc::TryRecvError::Disconnected)
        );
    }
}

#[test]
fn typed_sample_projection_preserves_every_native_element_and_layout_id() {
    use spa::param::format::{ElementType, NdArrayLayout};
    // Includes public native types outside the portable client's supported set:
    // those IDs must cross the codec unchanged through Unsupported(raw).
    let elements = [
        ElementType::Bool8,
        ElementType::I8,
        ElementType::U8,
        ElementType::I16Le,
        ElementType::U16Le,
        ElementType::I32Le,
        ElementType::U32Le,
        ElementType::I64Le,
        ElementType::U64Le,
        ElementType::I128Le,
        ElementType::U128Le,
        ElementType::F32Le,
        ElementType::F64Le,
        ElementType::F16Le,
        ElementType::from_raw(0xffff_fffe),
    ];
    for element in elements {
        for layout in [
            NdArrayLayout::RowMajor,
            NdArrayLayout::ColumnMajor,
            NdArrayLayout::from_raw(0xffff_fffd),
        ] {
            let mut native = ndarray_fixture(vec![0xab; 16]);
            let frame = native.ndarray_frames.get_mut(&3).unwrap();
            frame.element_type = element;
            frame.layout = layout;
            frame.header = Some(pipewireao_gui::client::SampleHeader {
                sequence: u64::MAX,
                flags: 0x8000_0001,
                offset: u32::MAX,
                timestamp_nanoseconds: Some(-123),
                discontinuity: true,
                corrupted: true,
            });
            let (_, metadata, bytes) = sample(native, source(), ObservationKind::NdArray, None)
                .unwrap()
                .unwrap();
            let fields = wire::fields(&metadata).unwrap();
            assert_eq!(fields[5], id(element.as_raw()));
            assert_eq!(fields[6], id(layout.as_raw()));
            assert_eq!(
                fields[8],
                Value::Struct(vec![
                    long(u64::MAX),
                    id(0x8000_0001),
                    id(u32::MAX),
                    Value::Long(-123),
                    Value::Bool(true),
                    Value::Bool(true)
                ])
            );
            assert_eq!(bytes, vec![0xab; 16]);
        }
    }
}

#[test]
fn optical_metadata_round_trips_without_acquisition_and_rejects_unknown_classification() {
    use pipewireao_gui::{client::SampleSnapshot, operator_view::OpticalClassification as O};
    for optical in [O::Absent, O::Unfringed, O::Fringed, O::Mixed] {
        let mut samples = ndarray_fixture(vec![0; 4]);
        samples
            .ndarray_frames
            .get_mut(&3)
            .unwrap()
            .optical_classification = Some(optical);
        let (_, metadata, bytes) = sample(samples, source(), ObservationKind::NdArray, None)
            .unwrap()
            .unwrap();
        let SampleSnapshot::NdArray(frame) =
            wire::project_sample(&metadata, source(), bytes).unwrap()
        else {
            panic!("ndarray");
        };
        assert_eq!(frame.optical_classification, Some(optical));
        assert_eq!(frame.acquisition, None);
        let mut values = wire::fields(&metadata).unwrap();
        values[11] = Value::Id(spa::utils::Id(99));
        assert!(
            wire::project_sample(
                &wire::pod(&Value::Struct(values)).unwrap(),
                source(),
                vec![0; 4]
            )
            .is_err()
        );
    }
}

#[test]
fn electrical_classification_preserves_missing_and_every_explicit_state() {
    use pipewireao_gui::{
        client::{SampleAcquisition, SampleSnapshot},
        operator_view::TriggerClassification as T,
    };
    for classification in [
        None,
        Some(T::Absent),
        Some(T::Low),
        Some(T::High),
        Some(T::Mixed),
    ] {
        for identity in [false, true] {
            let mut samples = ndarray_fixture(vec![0; 4]);
            let frame = samples.ndarray_frames.get_mut(&3).unwrap();
            frame.trigger_classification = classification;
            frame.acquisition = identity.then_some(SampleAcquisition {
                domain: [1; 16],
                generation: u64::MAX,
                sequence: 9,
            });
            let (_, metadata, bytes) = sample(samples, source(), ObservationKind::NdArray, None)
                .unwrap()
                .unwrap();
            let SampleSnapshot::NdArray(frame) =
                wire::project_sample(&metadata, source(), bytes).unwrap()
            else {
                panic!("ndarray")
            };
            assert_eq!(frame.trigger_classification, classification);
            assert_eq!(
                frame.trigger_state(),
                classification.and_then(T::trigger_state)
            );
            assert_eq!(frame.acquisition.is_some(), identity);
            if classification.is_some() {
                let mut values = wire::fields(&metadata).unwrap();
                values[12] = Value::Id(spa::utils::Id(4));
                assert!(
                    wire::project_sample(
                        &wire::pod(&Value::Struct(values)).unwrap(),
                        source(),
                        vec![0; 4]
                    )
                    .is_err()
                );
            }
        }
    }
}

#[test]
fn independent_record_list_preserves_reference_nanoseconds_empty_slots_and_opaque_payloads() {
    use pipewireao_gui::client::{SampleMetadataRecord, SampleSnapshot};
    let records = vec![
        SampleMetadataRecord {
            timing: Some(pipewireao_gui::client::SampleTiming::Reference {
                clock: pipewireao_gui::client::SampleClock::Tai,
                timestamp_nanoseconds: (u64::MAX - 1).to_string(),
                duration_nanoseconds: None,
            }),
            type_id: spa::sys::SPA_META_ReferenceTimestamp,
            name: "Reference timestamp".into(),
            validity: Some(true),
            fields: vec![
                ("Timestamp (ns)".into(), (u64::MAX - 1).to_string()),
                ("Clock".into(), "TAI".into()),
            ],
            bytes: [
                spa::sys::SPA_META_CLOCK_TAI.to_ne_bytes().as_slice(),
                &[0; 4],
                &(u64::MAX - 1).to_ne_bytes(),
                &u64::MAX.to_ne_bytes(),
            ]
            .concat(),
        },
        SampleMetadataRecord {
            timing: None,
            type_id: spa::sys::SPA_META_OpticalChopping,
            name: "Optical chopping".into(),
            validity: Some(false),
            fields: vec![],
            bytes: vec![0; 8],
        },
        SampleMetadataRecord {
            timing: None,
            type_id: 0x3fe,
            name: "Unknown optional record".into(),
            validity: None,
            fields: vec![],
            bytes: u64::MAX.to_ne_bytes().to_vec(),
        },
        SampleMetadataRecord {
            timing: Some(pipewireao_gui::client::SampleTiming::Exposure {
                clock: pipewireao_gui::client::SampleClock::Unavailable,
                start_nanoseconds: None,
                duration_nanoseconds: Some(u64::MAX.to_string()),
            }),
            type_id: spa::sys::SPA_META_ExposureTiming,
            name: "Exposure timing".into(),
            validity: Some(true),
            fields: vec![],
            bytes: vec![],
        },
    ];
    for kind in [ObservationKind::Video, ObservationKind::NdArray] {
        let mut samples = ndarray_fixture(vec![0; 4]);
        samples.ndarray_frames.get_mut(&3).unwrap().metadata_records = records.clone();
        samples.video_frames.insert(
            3,
            crate::pipewire_worker::VideoFrameSnapshot {
                metadata_records: records.clone(),
                node_id: 3,
                sample_revision: 11,
                header: None,
                width: 4,
                height: 1,
                format: crate::pipewire_worker::VideoPixelFormat::Gray8,
                pixels: Arc::new(crate::pipewire_worker::ReusableBytes::for_test(vec![0; 4])),
            },
        );
        let (_, metadata, bytes) = sample(samples, source(), kind, None).unwrap().unwrap();
        let projected = wire::project_sample_kind(&metadata, source(), kind, bytes).unwrap();
        let projected_records = match projected {
            SampleSnapshot::Video(frame) => frame.metadata_records,
            SampleSnapshot::NdArray(frame) => frame.metadata_records,
        };
        assert_eq!(projected_records, records);
        for invalid in [
            Value::None,
            Value::Struct(vec![id(1), id(0), Value::String("0".into()), Value::None]),
            Value::Struct(vec![id(1), id(99), Value::String("0".into()), Value::None]),
            Value::Struct(vec![
                id(1),
                id(3),
                Value::String(u64::MAX.to_string()),
                Value::None,
            ]),
            Value::Struct(vec![
                id(1),
                id(3),
                Value::String("0".into()),
                Value::String(u64::MAX.to_string()),
            ]),
            Value::Struct(vec![id(0), id(4), Value::String("1".into()), Value::None]),
        ] {
            let mut fields = wire::fields(&metadata).unwrap();
            let Value::Struct(records) = &mut fields[13] else {
                unreachable!()
            };
            let Value::Struct(record) = &mut records[0] else {
                unreachable!()
            };
            record[5] = invalid;
            assert!(
                wire::project_sample_kind(
                    &wire::pod(&Value::Struct(fields)).unwrap(),
                    source(),
                    kind,
                    vec![0; 4]
                )
                .is_err()
            );
        }
        let mut fields = wire::fields(&metadata).unwrap();
        let Value::Struct(records) = &mut fields[13] else {
            unreachable!()
        };
        let Value::Struct(record) = &mut records[0] else {
            unreachable!()
        };
        record.pop();
        assert!(
            wire::project_sample_kind(
                &wire::pod(&Value::Struct(fields)).unwrap(),
                source(),
                kind,
                vec![0; 4]
            )
            .is_err()
        );
        let mut fields = wire::fields(&metadata).unwrap();
        if let Value::Struct(records) = &mut fields[13] {
            records.push(records[0].clone());
        }
        assert!(
            wire::project_sample_kind(
                &wire::pod(&Value::Struct(fields)).unwrap(),
                source(),
                kind,
                vec![0; 4]
            )
            .is_err()
        );
    }
}

#[test]
fn selected_session_uses_websocket_credentials() {
    use pipewireao_gui::session_bridge as sessions;

    const CHILD: &str = "PIPEWIREAO_BRIDGE_TEST_SELECTED_SESSION";
    if std::env::var_os(CHILD).is_none() {
        let runtime = tempfile::tempdir().unwrap();
        let test = format!(
            "{}::selected_session_uses_websocket_credentials",
            module_path!().split_once("::").unwrap().1
        );
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", &test])
            .env(CHILD, "1")
            .env("XDG_RUNTIME_DIR", runtime.path())
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("1 passed"),
            "{stdout}"
        );
        return;
    }

    let directory = tempfile::tempdir().unwrap();
    let view = directory.path().join("views.yaml");
    std::fs::write(&view, "schema_version: 11\nview: []\n").unwrap();
    let configuration = crate::configuration::Configuration::load(&view).unwrap();
    let mut config = test_config("127.0.0.1:0".parse().unwrap());
    config.origin = None;
    config.service.allow_rtc_controls = true;
    config.service.view_config = Some(configuration.text);
    config.service.view_document = Some(configuration.document);
    let token = config.token.clone().unwrap();
    let bridge = Bridge::configured(config).unwrap();
    let address = bridge.address();

    let connect = |path: &str, protocols: &str| {
        let mut request = format!("ws://{address}{path}")
            .into_client_request()
            .unwrap();
        request
            .headers_mut()
            .insert("Origin", format!("http://{address}").parse().unwrap());
        request
            .headers_mut()
            .insert("Sec-WebSocket-Protocol", protocols.parse().unwrap());
        let stream = TcpStream::connect(address).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        tungstenite::client::client(request, stream).map_err(Box::new)
    };
    let (mut socket, _) = connect(
        "/sessions",
        &format!("{}, token.{token}", sessions::PROTOCOL),
    )
    .unwrap();
    let read = |socket: &mut tungstenite::WebSocket<TcpStream>| {
        let Message::Binary(bytes) = socket.read().unwrap() else {
            panic!("Expected session response");
        };
        sessions::decode_response(&bytes).unwrap()
    };
    let generation = read(&mut socket).generation;
    let submit = |socket: &mut tungstenite::WebSocket<TcpStream>, id, action| {
        let bytes = sessions::encode_request(&sessions::Request {
            generation,
            id,
            action,
        })
        .unwrap();
        socket.send(Message::Binary(bytes.into())).unwrap();
        read(socket).event
    };
    let sessions::Event::Choices { choices, .. } =
        submit(&mut socket, 1, sessions::Action::Refresh)
    else {
        panic!("Expected session choices");
    };
    let Some(sessions::Choice::Standalone { id, .. }) = choices.first() else {
        panic!("Expected the standalone choice");
    };
    let sessions::Event::Selected { selection } = submit(
        &mut socket,
        2,
        sessions::Action::Select {
            choice_id: *id,
            current_attachment: None,
        },
    ) else {
        panic!("Expected a selected attachment");
    };
    let endpoint = sessions::endpoint("/events", Some(&selection.attachment)).unwrap();
    let protocol = pipewireao_gui::engineering::FULL_PROTOCOL;
    let (mut events, _) = connect(&endpoint, &format!("{protocol}, token.{token}")).unwrap();
    assert!(matches!(events.read().unwrap(), Message::Binary(_)));
    let error = connect(&endpoint, protocol).unwrap_err();
    assert!(
        matches!(*error, tungstenite::HandshakeError::Failure(tungstenite::Error::Http(response)) if response.status() == 403)
    );

    let mut http = TcpStream::connect(address).unwrap();
    http.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let resource = sessions::endpoint("/view-config.yaml", Some(&selection.attachment)).unwrap();
    write!(
        http,
        "GET {resource} HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer {token}\r\n\r\n"
    )
    .unwrap();
    let mut response = String::new();
    http.read_to_string(&mut response).unwrap();
    assert!(response.starts_with("HTTP/1.1 200 OK"));
    assert!(response.contains("view: []"));
}
