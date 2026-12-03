//! Opt-in socket/native-worker failure acceptance on a daemon owned by this test.
use super::*;
use crate::service::POLL;
use pipewire::spa;
use pipewireao_gui::{
    bridge_protocol::Header,
    client::{LocalRequestId, PropertyKey, PropertyValue, RequestStage},
    engineering::{Event, FULL_PROTOCOL, Request as EngineeringRequest},
};
use std::{
    path::Path,
    process::{Child, Command, Stdio},
    sync::Mutex,
};
use tungstenite::WebSocket;

static ENGINEERING_TEST: Mutex<()> = Mutex::new(());

struct PrivateDaemon {
    child: Child,
    _directory: tempfile::TempDir,
    remote: String,
}

impl PrivateDaemon {
    fn start(sdk: &Path, fault: Option<(&Path, &str, &Path)>) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let config = directory.path().join("private.conf");
        std::fs::write(
            &config,
            r#"
context.properties = {
    core.daemon = true
    core.name = engineering-test
    support.dbus = false
    context.data-loop.library.name = support/libspa-support
}
context.spa-libs = {
    support.* = support/libspa-support
}
context.modules = [
    { name = libpipewire-module-scheduler-v1 }
    { name = libpipewire-module-protocol-native }
    { name = libpipewire-module-access }
    { name = libpipewire-module-metadata }
    { name = libpipewire-module-spa-node-factory }
]
context.objects = [
    { factory = spa-node-factory args = {
        factory.name = support.node.driver
        node.name = engineering-test-node
    } }
]
"#,
        )
        .unwrap();
        let mut command = if let Some((fixture, scenario, writes)) = fault {
            let mut command = Command::new(fixture);
            command.arg(&config).arg(scenario).arg(writes);
            command
        } else {
            let mut command = Command::new(sdk.join("bin/pipewire-ao"));
            command.arg("-c").arg(&config);
            command
        };
        let child = command
            .env("PIPEWIREAO_RUNTIME_DIR", directory.path())
            .env("XDG_RUNTIME_DIR", directory.path())
            .env("PIPEWIREAO_MODULE_DIR", sdk.join("lib/pipewire-ao-0.3"))
            .env("PIPEWIREAO_SPA_PLUGIN_DIR", sdk.join("lib/spa-ao-0.2"))
            .env("PIPEWIREAO_CONFIG_DIR", sdk.join("share/pipewire-ao"))
            .env("LD_LIBRARY_PATH", sdk.join("lib"))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .spawn()
            .expect("start explicit test SDK daemon");
        let remote = directory.path().join("engineering-test");
        let mut daemon = Self {
            child,
            _directory: directory,
            remote: remote.to_str().unwrap().into(),
        };
        let deadline = Instant::now() + Duration::from_secs(5);
        while !remote.exists() {
            assert!(daemon.child.try_wait().unwrap().is_none(), "daemon exited");
            assert!(Instant::now() < deadline, "private daemon socket not ready");
            thread::sleep(POLL);
        }
        daemon
    }

    fn signal(&mut self, signal: i32) {
        // Retaining this unreaped Child prevents PID reuse between this check
        // and kill(), including if the child exits in that interval.
        assert!(
            self.child.try_wait().unwrap().is_none(),
            "owned daemon exited"
        );
        assert_eq!(unsafe { libc::kill(self.child.id() as i32, signal) }, 0);
    }

    fn pause(&mut self) -> PausedDaemon<'_> {
        self.signal(libc::SIGSTOP);
        let paused = PausedDaemon(self);
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            let status =
                std::fs::read_to_string(format!("/proc/{}/status", paused.0.child.id())).unwrap();
            if status.lines().any(|line| line.starts_with("State:\tT")) {
                break;
            }
            assert!(Instant::now() < deadline, "owned daemon did not stop");
            thread::sleep(POLL);
        }
        paused
    }
}

struct PausedDaemon<'a>(&'a mut PrivateDaemon);

impl Drop for PausedDaemon<'_> {
    fn drop(&mut self) {
        if self.0.child.try_wait().is_ok_and(|status| status.is_none()) {
            unsafe {
                libc::kill(self.0.child.id() as i32, libc::SIGCONT);
            }
        }
    }
}

impl Drop for PrivateDaemon {
    fn drop(&mut self) {
        if self.child.try_wait().is_ok_and(|status| status.is_none()) {
            // Always release a stopped child, including on assertion failure.
            unsafe {
                libc::kill(self.child.id() as i32, libc::SIGCONT);
            }
            let _ = self.child.kill();
        }
        let _ = self.child.wait();
    }
}

fn engineering_bridge(daemon: &PrivateDaemon) -> Bridge {
    let mut config = test_config("127.0.0.1:0".parse().unwrap());
    config.origin = None;
    config.token = None;
    config.service.remote.clone_from(&daemon.remote);
    config.service.allow_engineering_controls = true;
    Bridge::configured(config).unwrap()
}

struct EventsClient {
    socket: WebSocket<TcpStream>,
    generation: u64,
    node: u32,
    serial: u64,
    info_revision: u64,
    props_revision: u64,
}

impl EventsClient {
    fn connect(bridge: &Bridge, name: &str) -> Self {
        let address = bridge.address();
        let mut request = format!("ws://{address}/events")
            .into_client_request()
            .unwrap();
        request
            .headers_mut()
            .insert("Sec-WebSocket-Protocol", FULL_PROTOCOL.parse().unwrap());
        let stream = TcpStream::connect(address).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        stream
            .set_write_timeout(Some(Duration::from_secs(1)))
            .unwrap();
        let (mut socket, response) = tungstenite::client::client(request, stream).unwrap();
        assert_eq!(response.headers()["Sec-WebSocket-Protocol"], FULL_PROTOCOL);
        let deadline = Instant::now() + Duration::from_secs(5);
        // Registry revisions can advance before the first writable PropInfo
        // arrives. Confirm the advertisement on the socket that will write.
        let (generation, node, serial, info_revision, props_revision) = loop {
            assert!(Instant::now() < deadline, "metadata for {name} not ready");
            let Message::Binary(bytes) = socket.read().unwrap() else {
                panic!("expected observation data before socket close");
            };
            let message = bridge_protocol::decode(&bytes, wire::MAX_REPLY).unwrap();
            match message.header.kind {
                Kind::Registry => {
                    let fields = wire::fields(message.payload).unwrap();
                    let [_, _, _, Value::Struct(nodes), ..] = fields.as_slice() else {
                        panic!("expected a registry snapshot");
                    };
                    for row in nodes {
                        let Value::Struct(row) = row else { continue };
                        let [
                            Value::Id(node),
                            Value::Long(serial),
                            Value::String(node_name),
                            ..,
                        ] = row.as_slice()
                        else {
                            continue;
                        };
                        if node_name == name {
                            let request = wire::message(
                                Kind::Parameters,
                                1,
                                message.header.generation,
                                Value::Struct(vec![
                                    Value::Id(*node),
                                    Value::Long(*serial),
                                    wire::id(spa::sys::SPA_PARAM_PropInfo),
                                ]),
                            )
                            .unwrap();
                            socket.send(Message::Binary(request.into())).unwrap();
                            break;
                        }
                    }
                }
                Kind::Parameters => {
                    assert_eq!(message.header.request_id, 1);
                    let fields = wire::fields(message.payload).unwrap();
                    let [
                        Value::Id(node),
                        Value::Long(serial),
                        Value::Long(info),
                        Value::Long(props),
                        _,
                        Value::Struct(records),
                    ] = fields.as_slice()
                    else {
                        panic!("expected an observed parameter catalog");
                    };
                    let writable = records.iter().any(|record| {
                        let Value::Struct(fields) = record else {
                            return false;
                        };
                        let [_, Value::Bytes(bytes)] = fields.as_slice() else {
                            return false;
                        };
                        crate::native_property::parse_prop_info(bytes).is_ok_and(|info| {
                            info.writable && info.key == PropertyKey::Id(spa::sys::SPA_PROP_clockId)
                        })
                    });
                    if writable && *props != 0 {
                        break (
                            message.header.generation,
                            node.0,
                            *serial as u64,
                            *info as u64,
                            *props as u64,
                        );
                    }
                }
                Kind::Hello => {}
                _ => panic!(
                    "unexpected reply during engineering setup: {:?}",
                    message.header
                ),
            }
        };
        socket
            .get_mut()
            .set_read_timeout(Some(Duration::from_secs(35)))
            .unwrap();
        let mut client = Self {
            socket,
            generation,
            node,
            serial,
            info_revision,
            props_revision,
        };
        client.send(1, EngineeringRequest::Enable(true));
        assert_eq!(client.event(1), Event::Enabled(true));
        client
    }

    fn send(&mut self, id: u64, request: EngineeringRequest) {
        let bytes = bridge_protocol::encode(
            Header {
                kind: Kind::Engineering,
                request_id: id,
                generation: self.generation,
            },
            &pipewireao_gui::engineering::encode_request(&request).unwrap(),
            wire::MAX_REQUEST,
        )
        .unwrap();
        self.socket.send(Message::Binary(bytes.into())).unwrap();
    }

    fn property(&self, request: u64) -> EngineeringRequest {
        EngineeringRequest::SetProperty {
            request: LocalRequestId(request),
            node: self.node,
            serial: self.serial,
            info_revision: self.info_revision,
            props_revision: self.props_revision,
            key: PropertyKey::Id(spa::sys::SPA_PROP_clockId),
            value: PropertyValue::String("monotonic".into()),
        }
    }

    fn event(&mut self, id: u64) -> Event {
        loop {
            let Message::Binary(bytes) = self.socket.read().unwrap() else {
                panic!("expected engineering event before socket close")
            };
            let reply = bridge_protocol::decode(&bytes, wire::MAX_REPLY).unwrap();
            if reply.header.kind == Kind::Engineering {
                assert_eq!(reply.header.request_id, id);
                return pipewireao_gui::engineering::decode_event(reply.payload).unwrap();
            }
        }
    }

    fn expect_submitted(&mut self, id: u64, request: u64) {
        let event = self.event(id);
        assert_eq!(
            event,
            Event::Stage {
                request: LocalRequestId(request),
                stage: RequestStage::Submitted,
            }
        );
    }

    fn expect_retired(&mut self) {
        self.socket
            .get_mut()
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            assert!(Instant::now() < deadline, "native worker did not retire");
            // The web driver sends its close only after awaiting native cleanup.
            match self
                .socket
                .read()
                .expect("WebSocket closed before retirement")
            {
                Message::Close(_) => return,
                Message::Binary(bytes) => {
                    let message = bridge_protocol::decode(&bytes, wire::MAX_REPLY).unwrap();
                    assert_eq!(
                        message.header.kind,
                        Kind::Registry,
                        "unexpected message after unknown outcome"
                    );
                }
                message => panic!("unexpected message after unknown outcome: {message:?}"),
            }
        }
    }
}

#[test]
#[ignore = "requires PIPEWIREAO_GUI_ENGINEERING_TEST_SDK; owns a private daemon and waits the real 30s timeout"]
fn stalled_native_readback_retires_socket_worker_before_second_client_admission() {
    let _serial = ENGINEERING_TEST.lock().unwrap();
    let sdk = std::env::var("PIPEWIREAO_GUI_ENGINEERING_TEST_SDK")
        .expect("explicit native SDK required; no existing daemon is used");
    assert!(Path::new(&sdk).is_absolute(), "SDK path must be absolute");
    let mut daemon = PrivateDaemon::start(Path::new(&sdk), None);
    let bridge = engineering_bridge(&daemon);
    let mut first = EventsClient::connect(&bridge, "engineering-test-node");
    let mut second = EventsClient::connect(&bridge, "engineering-test-node");
    // This guard resumes the daemon before clients unwind, even if a worker
    // teardown assertion fails while the daemon is stopped.
    let paused = daemon.pause();

    first.send(2, first.property(101));
    first.expect_submitted(2, 101);
    second.send(2, second.property(201));
    assert!(matches!(second.event(2), Event::Rejected {
        request: Some(LocalRequestId(201)), reason
    } if reason.contains("busy")));

    assert!(matches!(first.event(2), Event::Stage {
        request: LocalRequestId(101), stage: RequestStage::Indeterminate { reason }
    } if reason.contains("deadline expired") && reason.contains("not retried")));
    first.expect_retired();

    // A's exact native worker has joined. B's existing native identity and its
    // own deliberate new correlation can now acquire process-wide admission.
    second.send(3, second.property(202));
    second.expect_submitted(3, 202);
    drop(paused);
    assert!(matches!(
        second.event(3),
        Event::Stage {
            request: LocalRequestId(202),
            stage: RequestStage::ObservedAfterSubmission {
                matches_requested: true
            }
        }
    ));
    // This verifies GUI/native software lifetime and admission only. A's
    // buffered native write may have affected the owner; unknown is no rollback.
}

#[test]
#[ignore = "requires PIPEWIREAO_GUI_ENGINEERING_TEST_SDK and a C compiler; owns two private cores"]
fn source_removal_and_metadata_change_retire_engineering_before_readback() {
    let _serial = ENGINEERING_TEST.lock().unwrap();
    let sdk = std::env::var("PIPEWIREAO_GUI_ENGINEERING_TEST_SDK")
        .expect("explicit native SDK required; no existing daemon is used");
    let sdk = Path::new(&sdk);
    assert!(sdk.is_absolute(), "SDK path must be absolute");
    let directory = tempfile::tempdir().unwrap();
    let fixture = directory.path().join("engineering-source");
    let build = Command::new("cc")
        .args(["-std=gnu11", "-Wall", "-Wextra", "-Werror"])
        .arg("-isystem")
        .arg(sdk.join("include/pipewire-ao-0.3"))
        .arg("-isystem")
        .arg(sdk.join("include/spa-ao-0.2"))
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/engineering-source.c"
        ))
        .arg("-L")
        .arg(sdk.join("lib"))
        .args(["-lpipewire-ao-0.3", "-o"])
        .arg(&fixture)
        .output()
        .unwrap();
    assert!(
        build.status.success(),
        "{}",
        String::from_utf8_lossy(&build.stderr)
    );

    for (scenario, expected) in [
        ("remove", "Engineering source disappeared after submission"),
        (
            "metadata",
            "Native property observation failed after submission",
        ),
    ] {
        let writes = directory.path().join(scenario);
        let daemon = PrivateDaemon::start(sdk, Some((&fixture, scenario, &writes)));
        let bridge = engineering_bridge(&daemon);
        let mut client = EventsClient::connect(&bridge, "engineering-fault-node");
        let mut survivor = EventsClient::connect(&bridge, "engineering-test-node");

        client.send(2, client.property(101));
        client.expect_submitted(2, 101);
        let outcome = client.event(2);
        assert!(
            matches!(
                &outcome,
                Event::Stage {
                    request: LocalRequestId(101),
                    stage: RequestStage::Indeterminate { reason }
                } if reason.contains(expected) && reason.contains("not retried")
            ),
            "{scenario}: {outcome:?}"
        );

        client.expect_retired();

        survivor.send(2, survivor.property(201));
        survivor.expect_submitted(2, 201);
        assert!(matches!(
            survivor.event(2),
            Event::Stage {
                request: LocalRequestId(201),
                stage: RequestStage::ObservedAfterSubmission {
                    matches_requested: true
                }
            }
        ));
        assert_eq!(
            std::fs::read_to_string(writes).unwrap(),
            "write
",
            "{scenario}"
        );
        println!(
            "{scenario}: {outcome:?}; original write counted once and second client read back"
        );
    }
}
