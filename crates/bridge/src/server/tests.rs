use super::*;
use crate::{service::PROTOCOL, wire};
use pipewire::spa::pod::Value;
use pipewireao_gui::bridge_protocol::{self, Kind};
use std::{io::Write, net::TcpStream, time::Instant};
use tungstenite::client::IntoClientRequest;
use tungstenite::{Message, handshake::server::Request as WsRequest};

#[cfg(target_os = "linux")]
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
    config.listen.set_port(0);
    config.origin = None;
    config.service.view_config = Some(b"view: []\n".to_vec());
    let server = Bridge::configured(config).unwrap();
    let address = server.address();
    assert!(get_view_config(address, &address.to_string(), "").ends_with("view: []\n"));
    assert!(get_view_config(address, "wrong.example", "").starts_with("HTTP/1.1 403"));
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

fn authorized(request: &WsRequest, config: &Config) -> bool {
    authorized_protocol(request, config, PROTOCOL)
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
fn connection_permit_is_bounded_and_released() {
    let count = Arc::new(AtomicUsize::new(0));
    let permit = Permit::reserve(&count, 1).unwrap();
    assert!(Permit::reserve(&count, 1).is_err());
    drop(permit);
    assert!(Permit::reserve(&count, 1).is_ok());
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
fn binary_registry_roundtrip_over_websocket() {
    let mut config = test_config("127.0.0.1:0".parse().unwrap());
    let token = config.token.clone().unwrap();
    config.origin = None;
    let server = Bridge::configured(config).unwrap();
    let address = server.address();
    let stream = TcpStream::connect(address).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    stream
        .set_write_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let config = test_config(address);
    let (mut socket, _) = tungstenite::client::client(
        request(&config, config.origin.as_deref().unwrap(), &token),
        stream,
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
    let Message::Binary(initial) = socket.read().unwrap() else {
        panic!("missing initial registry");
    };
    let initial = bridge_protocol::decode(&initial, wire::MAX_REPLY).unwrap();
    assert_eq!(initial.header.kind, Kind::Registry);
    assert_eq!(initial.header.request_id, 0);

    // Connecting and disconnected registry snapshots can arrive between replies.
    let next_reply = |socket: &mut tungstenite::WebSocket<TcpStream>| {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            assert!(Instant::now() < deadline, "WebSocket reply timed out");
            let message = socket.read();
            if let Ok(Message::Binary(bytes)) = &message {
                let frame = bridge_protocol::decode(bytes, wire::MAX_REPLY).unwrap();
                if frame.header.kind == Kind::Registry && frame.header.request_id == 0 {
                    continue;
                }
            }
            return message;
        }
    };
    let payload = b"bridge test".as_slice();
    socket.send(Message::Ping(payload.into())).unwrap();
    assert_eq!(
        next_reply(&mut socket).unwrap(),
        Message::Pong(payload.into())
    );

    let request = wire::message(
        Kind::Registry,
        u64::MAX,
        initial.header.generation,
        Value::Struct(vec![]),
    )
    .unwrap();
    socket.send(Message::Binary(request.into())).unwrap();
    let Message::Binary(reply) = next_reply(&mut socket).unwrap() else {
        panic!("missing registry")
    };
    let reply = bridge_protocol::decode(&reply, wire::MAX_REPLY).unwrap();
    assert_eq!(reply.header.request_id, u64::MAX);
    assert_eq!(reply.header.kind, Kind::Registry);
    assert_eq!(reply.header.generation, initial.header.generation);
    assert_eq!(wire::fields(reply.payload).unwrap().len(), 6);

    socket
        .send(Message::Binary(
            vec![0; Endpoint::Events { full: false }.max_request() + 1].into(),
        ))
        .unwrap();
    let rejected = next_reply(&mut socket);
    assert!(
        matches!(
            rejected,
            Ok(Message::Close(_))
                | Err(tungstenite::Error::ConnectionClosed)
                | Err(tungstenite::Error::Protocol(
                    tungstenite::error::ProtocolError::ResetWithoutClosingHandshake
                ))
        ),
        "oversized request left the connection open: {rejected:?}"
    );
}

fn get_view_config(address: SocketAddr, host: &str, headers: &str) -> String {
    let mut stream = TcpStream::connect(address).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    stream
        .set_write_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    write!(
        stream,
        "GET /view-config.yaml HTTP/1.1\r\nHost: {host}\r\n{headers}Connection: close\r\n\r\n"
    )
    .unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    response
}

#[test]
fn view_configuration_requires_bearer_and_exact_host_origin() {
    let mut config = test_config("127.0.0.1:0".parse().unwrap());
    config.origin = None;
    config.service.view_config = Some(b"view: []\n".to_vec());
    let token = config.token.clone().unwrap();
    let server = Bridge::configured(config).unwrap();
    let address = server.address();
    let host = address.to_string();
    let authorization = format!("Authorization: Bearer {token}\r\n");
    let origin = format!("Origin: http://{host}\r\n");
    for headers in [authorization.clone(), format!("{origin}{authorization}")] {
        let response = get_view_config(address, &host, &headers);
        assert!(response.starts_with("HTTP/1.1 200"));
        assert!(response.ends_with("view: []\n"));
    }
    for (host, headers) in [
        (host.as_str(), origin.clone()),
        (
            host.as_str(),
            format!("{origin}Authorization: Basic {token}\r\n"),
        ),
        (
            host.as_str(),
            format!("{origin}Authorization: Bearer {}\r\n", "b".repeat(64)),
        ),
        (
            host.as_str(),
            format!("Origin: http://wrong.example\r\n{authorization}"),
        ),
        ("wrong.example", format!("{origin}{authorization}")),
        (host.as_str(), format!("{origin}{origin}{authorization}")),
        (
            host.as_str(),
            format!("{origin}Authorization: invalid\r\n{authorization}"),
        ),
    ] {
        let response = get_view_config(address, host, &headers);
        assert!(response.starts_with("HTTP/1.1 403"), "{response}");
        assert!(!response.contains("view: []"));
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
    let hello = read(&mut socket);
    assert_eq!(hello.id, 0);
    assert_eq!(hello.event, sessions::Event::Ready);
    let generation = hello.generation;
    let submit = |socket: &mut tungstenite::WebSocket<TcpStream>, id, action| {
        let bytes = sessions::encode_request(&sessions::Request {
            generation,
            id,
            action,
        })
        .unwrap();
        socket.send(Message::Binary(bytes.into())).unwrap();
        let reply = read(socket);
        assert_eq!(reply.generation, generation);
        assert_eq!(reply.id, id);
        reply.event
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
    socket
        .send(Message::Ping(b"session picker".as_slice().into()))
        .unwrap();
    assert!(
        matches!(socket.read().unwrap(), Message::Pong(bytes) if bytes.as_ref() == b"session picker")
    );
    let sessions::Event::Choices {
        choices: refreshed, ..
    } = submit(&mut socket, 3, sessions::Action::Refresh)
    else {
        panic!("Expected refreshed session choices");
    };
    assert_eq!(refreshed, choices);
    let sessions::Event::Selected {
        selection: replacement,
    } = submit(
        &mut socket,
        4,
        sessions::Action::Select {
            choice_id: *id,
            current_attachment: Some(selection.attachment.clone()),
        },
    )
    else {
        panic!("Expected a replacement attachment");
    };
    assert_ne!(replacement.attachment, selection.attachment);
    assert_eq!(
        submit(
            &mut socket,
            5,
            sessions::Action::Release {
                attachment: selection.attachment.clone()
            },
        ),
        sessions::Event::Released {
            attachment: selection.attachment
        },
    );
    let endpoint = sessions::endpoint("/events", Some(&replacement.attachment)).unwrap();
    let protocol = pipewireao_gui::engineering::FULL_PROTOCOL;
    let (mut events, _) = connect(&endpoint, &format!("{protocol}, token.{token}")).unwrap();
    assert!(matches!(events.read().unwrap(), Message::Binary(_)));
    let error = connect(&endpoint, protocol).unwrap_err();
    assert!(
        matches!(*error, tungstenite::HandshakeError::Failure(tungstenite::Error::Http(response)) if response.status() == 403)
    );

    let mut http = TcpStream::connect(address).unwrap();
    http.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let resource = sessions::endpoint("/view-config.yaml", Some(&replacement.attachment)).unwrap();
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

#[test]
#[ignore = "requires the private daemon from scripts/test-native-registry.sh"]
fn live_profile_events_socket() {
    let remote = std::env::var("PIPEWIREAO_GUI_REGISTRY_TEST_REMOTE").unwrap();
    let mut config = test_config("127.0.0.1:0".parse().unwrap());
    config.origin = None;
    config.token = None;
    config.service.remote = remote;
    let server = Bridge::configured(config).unwrap();
    let address = server.address();
    let mut request = format!("ws://{address}/events")
        .into_client_request()
        .unwrap();
    request.headers_mut().insert(
        "Sec-WebSocket-Protocol",
        pipewireao_gui::engineering::FULL_PROTOCOL.parse().unwrap(),
    );
    let stream = TcpStream::connect(address).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let (mut socket, _) = tungstenite::client::client(request, stream).unwrap();

    use pipewireao_gui::profiling::ProfileMode;
    let modes = std::env::var("PIPEWIREAO_GUI_TEST_PROFILER_MODES").unwrap();
    let frames_supported = modes.split(',').any(|mode| mode == "frames");
    let mut started = false;
    let mut requested_trace = false;
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        assert!(Instant::now() < deadline, "No live driver profile");
        let Message::Binary(bytes) = socket.read().unwrap() else {
            panic!("Expected observation data")
        };
        let message = bridge_protocol::decode(&bytes, wire::MAX_REPLY).unwrap();
        let request = |id, mode| {
            let data = Value::Struct(vec![mode]);
            Message::Binary(
                wire::message(Kind::Profile, id, message.header.generation, data)
                    .unwrap()
                    .into(),
            )
        };
        match message.header.kind {
            Kind::Hello => {}
            Kind::Registry => {
                if !started
                    && wire::fields(message.payload).unwrap()[1]
                        == Value::String("Connected".into())
                {
                    socket
                        .send(request(1, Value::Int(ProfileMode::Frames as i32)))
                        .unwrap();
                    started = true;
                }
            }
            Kind::Profile => {
                use pipewire::spa::pod::deserialize::PodDeserializer;
                use pipewireao_gui::profiling::{Profile, Role};
                let (_, Value::Bytes(data)) =
                    PodDeserializer::deserialize_any_from(message.payload).unwrap()
                else {
                    panic!("Expected profile bytes")
                };
                let view = Profile::decode(&data).unwrap();
                if view.mode == ProfileMode::Frames {
                    assert!(view.rows.is_empty());
                    if frames_supported {
                        assert!(view.notice.is_empty(), "{view:?}");
                    } else {
                        // The initial empty snapshot may precede capability discovery.
                        if view.notice.is_empty() {
                            continue;
                        }
                        assert!(view.notice.contains("choose Tracing + cycles"), "{view:?}");
                    }
                    if !requested_trace {
                        requested_trace = true;
                        socket.send(request(2, Value::Bool(true))).unwrap();
                    }
                    continue;
                }
                assert!(requested_trace);
                assert!(view.notice.is_empty(), "{view:?}");
                assert_eq!(view.mode, ProfileMode::Trace);
                if view
                    .rows
                    .iter()
                    .any(|row| row.role == Role::Driver && row.elapsed.n > 0)
                {
                    socket.send(request(3, Value::Bool(false))).unwrap();
                    socket.close(None).unwrap();
                    break;
                }
            }
            kind => panic!("Unexpected {kind:?}"),
        }
    }
}

#[test]
#[ignore = "requires the private daemon from scripts/test-native-registry.sh"]
fn sample_socket_keeps_reading_registry_across_subscription_changes() {
    let remote = std::env::var("PIPEWIREAO_GUI_REGISTRY_TEST_REMOTE").unwrap();
    let mut config = test_config("127.0.0.1:0".parse().unwrap());
    config.origin = None;
    config.token = None;
    config.service.remote = remote;
    let server = Bridge::configured(config).unwrap();
    let address = server.address();
    let mut request = format!("ws://{address}/samples")
        .into_client_request()
        .unwrap();
    request.headers_mut().insert(
        "Sec-WebSocket-Protocol",
        pipewireao_gui::engineering::FULL_PROTOCOL.parse().unwrap(),
    );
    let stream = TcpStream::connect(address).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let (mut socket, _) = tungstenite::client::client(request, stream).unwrap();

    let read = |socket: &mut tungstenite::WebSocket<TcpStream>| {
        let Message::Binary(bytes) = socket.read().unwrap() else {
            panic!("Expected an observation message")
        };
        let message = bridge_protocol::decode(&bytes, wire::MAX_REPLY).unwrap();
        (message.header, wire::fields(message.payload).unwrap())
    };
    let (hello, _) = read(&mut socket);
    assert_eq!(hello.kind, Kind::Hello);
    let deadline = Instant::now() + Duration::from_secs(3);
    let (node, serial) = loop {
        assert!(
            Instant::now() < deadline,
            "Source did not appear in the registry"
        );
        let (header, fields) = read(&mut socket);
        assert_eq!(header.kind, Kind::Registry);
        if fields[1] != Value::String("Connected".into()) {
            continue;
        }
        let Value::Struct(nodes) = &fields[3] else {
            panic!("Expected registry nodes")
        };
        if let Some(identity) = nodes.iter().find_map(|node| {
            let Value::Struct(fields) = node else {
                return None;
            };
            matches!(fields.get(2), Some(Value::String(name)) if name == "gui-idle-video-source")
                .then(|| (fields[0].clone(), fields[1].clone()))
        }) {
            break identity;
        }
    };
    let send = |socket: &mut tungstenite::WebSocket<TcpStream>, kind, request_id, fields| {
        let bytes =
            wire::message(kind, request_id, hello.generation, Value::Struct(fields)).unwrap();
        socket.send(Message::Binary(bytes.into())).unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            assert!(Instant::now() < deadline, "Missing reply to {kind:?}");
            let (header, fields) = read(socket);
            assert_eq!(header.generation, hello.generation);
            if header.request_id == request_id {
                break header.kind;
            }
            assert_eq!(header.kind, Kind::Registry);
            assert_eq!(header.request_id, 0);
            assert!(!fields.is_empty());
        }
    };

    let subscription = vec![node, serial, wire::id(0), Value::Int(33), Value::None];
    assert_eq!(
        send(&mut socket, Kind::UpdateRate, 1, vec![Value::Int(33)]),
        Kind::Error
    );
    assert_eq!(
        send(&mut socket, Kind::Subscribe, 2, subscription.clone()),
        Kind::Subscribe
    );
    assert_eq!(
        send(&mut socket, Kind::Subscribe, 3, subscription.clone()),
        Kind::Error
    );
    assert_eq!(
        send(&mut socket, Kind::UpdateRate, 4, vec![Value::Int(80)]),
        Kind::UpdateRate
    );
    assert_eq!(
        send(&mut socket, Kind::UpdateRate, 5, vec![Value::Int(-1)]),
        Kind::Error
    );
    assert_eq!(send(&mut socket, Kind::Ack, 6, vec![]), Kind::Error);
    assert_eq!(
        send(&mut socket, Kind::Unsubscribe, 7, vec![]),
        Kind::Unsubscribe
    );
    assert_eq!(send(&mut socket, Kind::Registry, 8, vec![]), Kind::Registry);
    assert_eq!(
        send(&mut socket, Kind::Subscribe, 9, subscription),
        Kind::Subscribe
    );
    assert_eq!(
        send(&mut socket, Kind::Unsubscribe, 10, vec![]),
        Kind::Unsubscribe
    );
}

#[test]
fn history_retention_has_finite_time_bounds() {
    for seconds in [
        "nan", "0", "-5", "86401", "garbage", "inf", "0.001", "86400", "2.5",
    ] {
        let result = Config::parse(
            [
                "--no-auth",
                "--retain-chart-history",
                "--history-seconds",
                seconds,
            ]
            .into_iter()
            .map(String::from),
        );
        if matches!(seconds, "0.001" | "86400" | "2.5") {
            let service = result.unwrap().unwrap().service;
            assert!(service.retain_chart_history);
            assert_eq!(service.history_seconds, seconds.parse::<f64>().unwrap());
        } else {
            assert!(result.is_err());
        }
    }
}
