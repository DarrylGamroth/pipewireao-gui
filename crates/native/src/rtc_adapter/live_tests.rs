//! Opt-in local-control integration against a harness-owned non-actuating RTC.
//! This is adapter/model evidence, not numerical, hardware, or RTC-DEV-006 evidence.

use super::*;
use crate::test_ui::HeadlessContext as _;
use pipewireao_gui::rtc::{
    RtcCommand, RtcGeneration, RtcGroupState, RtcLastOutcome, RtcModel, RtcOutcome, RtcResult,
    RtcScalar, RtcState,
};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

#[test]
#[ignore = "requires explicitly selected harness-owned native session and private XDG session registry"]
fn native_session_selection_and_read_only_status() {
    let wanted = std::env::var("PIPEWIREAO_GUI_NATIVE_SESSION_UUID")
        .expect("supply one explicit harness-owned session UUID");
    let runtime =
        PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR").expect("private registry runtime"));
    let entries = discovery::list_sessions(&runtime).unwrap();
    let record = entries
        .into_iter()
        .filter_map(|entry| entry.record)
        .find(|record| record.session_id == wanted)
        .expect("exact selected native record");
    let mut adapter = RtcAdapter::select(record_dto(record.clone()), 1).unwrap();
    let end = Instant::now() + REQUEST_TIMEOUT + Duration::from_secs(2);
    let selected = loop {
        let events = pipewireao_gui::rtc::RtcAdapter::poll(&mut adapter).unwrap();
        if let Some(RtcAdapterEvent::Selected {
            generation,
            session,
        }) = events.into_iter().next()
        {
            assert_eq!(generation, 1);
            break session;
        }
        assert!(Instant::now() < end);
        thread::sleep(POLL_INTERVAL);
    };
    assert_eq!(selected.record.session_id, wanted);
    assert_eq!(selected.record.owner_pid, record.owner_pid);
    assert_eq!(selected.record.incarnation, record.incarnation);
    assert!(selected.global_id > 0 && selected.object_serial > 0 && selected.query_token > 0);
    let mut model = RtcModel::new();
    model.connect();
    let request = model.request(RtcCommand::Status).unwrap();
    pipewireao_gui::rtc::RtcAdapter::submit(
        &mut adapter,
        RtcAdapterRequest::Command(request),
        None,
    )
    .unwrap();
    let event = loop {
        let events = pipewireao_gui::rtc::RtcAdapter::poll(&mut adapter).unwrap();
        if let Some(RtcAdapterEvent::Rtc(event)) = events.into_iter().next() {
            break event;
        }
        assert!(Instant::now() < end);
        thread::sleep(POLL_INTERVAL);
    };
    assert!(matches!(event, RtcEvent::Reply { .. }));
    model.apply(event);
    assert!(model.snapshot().fresh_status && model.snapshot().state.is_some());
    // Offscreen production rendering uses only this actual native selection/Status.
    use pipewireao_gui::view_panel::{RtcPanel, RtcSessionPicker, RtcSessionPickerView};
    let context = egui::Context::default();
    let mut picker = RtcSessionPicker;
    let mut panel = RtcPanel::default();
    let entries = vec![entry_dto(discovery::DiscoveryEntry::new(
        Some(record),
        discovery::Verification::Unverified,
        "live fixture listing",
    ))];
    let snapshot = model.snapshot();
    let mut actions = Vec::new();
    let output = context.run_test_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1024.0, 900.0),
            )),
            ..Default::default()
        },
        |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                assert!(
                    picker
                        .show(
                            ui,
                            RtcSessionPickerView {
                                entries: &entries,
                                refreshing: false,
                                selecting_session: None,
                                selected: Some(&selected),
                                fresh_status: snapshot.fresh_status,
                                fresh_state: snapshot.state,
                                error: None,
                            }
                        )
                        .is_none()
                );
                panel.show(ui, &snapshot, &mut actions);
            });
        },
    );
    assert!(actions.is_empty(), "passive rendering submitted a control");
    assert!(
        !output.shapes.is_empty()
            && !context
                .tessellate(output.shapes, output.pixels_per_point)
                .is_empty()
    );
    eprintln!(
        "RTC live: production picker/session panels rendered offscreen using UUID={}, state={:?}; no native-window claim",
        selected.record.session_id, snapshot.state
    );
    drop(adapter); // Ordinary GUI detach has no owner mutation.
}

fn session_records() -> BTreeMap<String, SessionRecord> {
    let runtime =
        PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR").expect("private registry runtime"));
    discovery::list_sessions(&runtime)
        .unwrap()
        .into_iter()
        .filter_map(|entry| entry.record)
        .map(|record| (record.session_id.clone(), record))
        .collect()
}

fn selected_adapter(uuid: &str, locator: Option<&Path>) -> RtcAdapter {
    let runtime =
        PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR").expect("private registry runtime"));
    let record = discovery::list_sessions(&runtime)
        .unwrap()
        .into_iter()
        .filter_map(|entry| entry.record)
        .find(|record| record.session_id == uuid)
        .expect("exact harness-owned session UUID must be listed");
    if let Some(locator) = locator {
        let binding = Binding::from_locator(locator).unwrap();
        assert_eq!(binding.remote, record.remote);
        assert_eq!(binding.node, record.node_name);
        assert_eq!(binding.owner_pid, record.owner_pid);
        assert_eq!(binding.instance, record.incarnation);
    }
    let adapter = RtcAdapter::select(record_dto(record.clone()), 1).unwrap();
    let deadline = Instant::now() + REQUEST_TIMEOUT + Duration::from_secs(2);
    let selected = loop {
        if let Some(result) = adapter.poll_session() {
            break result.unwrap();
        }
        assert!(Instant::now() < deadline, "native selection did not finish");
        thread::sleep(POLL_INTERVAL);
    };
    assert_eq!(selected.record, record_dto(record));
    assert!(selected.global_id > 0 && selected.object_serial > 0 && selected.query_token > 0);
    adapter
}

/// Native control-client stall/detach evidence. No sample stream is created here.
#[test]
#[ignore = "requires explicit harness-owned native session UUID and private XDG runtime"]
fn native_session_stall_disconnect_and_reselect() {
    let uuid = std::env::var("PIPEWIREAO_GUI_NATIVE_SESSION_UUID")
        .expect("supply one exact harness-owned session UUID");
    let records = session_records();
    let make_client = || Client {
        adapter: selected_adapter(&uuid, None),
        model: {
            let mut model = RtcModel::new();
            model.connect();
            model
        },
        session: None,
    };
    let mut observer = make_client();
    let counts = observer.status(RtcState::Running);
    let mut witness = make_client();
    assert_eq!(witness.status(RtcState::Running), counts);
    assert_eq!(observer.session, witness.session);
    let request = observer.model.request(RtcCommand::Status).unwrap();
    observer.adapter.submit(request).unwrap();
    let deadline = Instant::now() + REQUEST_TIMEOUT + Duration::from_secs(2);
    // Leave the GUI completion unread while an independent client progresses.
    for _ in 0..5 {
        thread::sleep(Duration::from_millis(200));
        assert_eq!(witness.status(RtcState::Running), counts);
    }
    let event = loop {
        if let Some(event) = observer.adapter.poll() {
            break event;
        }
        assert!(
            Instant::now() < deadline,
            "Status did not resolve after GUI stall"
        );
        thread::sleep(POLL_INTERVAL);
    };
    assert!(matches!(event, RtcEvent::Reply { .. }));
    observer.model.apply(event);
    let old_generation = observer.model.snapshot().generation;
    drop(observer.adapter);
    observer.model.disconnect();
    assert!(observer.model.request(RtcCommand::SessionStop).is_err());
    assert_eq!(witness.status(RtcState::Running), counts);
    // Retirement is asynchronous; wait for capacity, without owner selection or requests.
    let deadline = Instant::now() + REQUEST_TIMEOUT + Duration::from_secs(2);
    while ACTIVE_WORKERS.load(Ordering::Acquire) > 1 {
        assert!(Instant::now() < deadline, "detached worker did not retire");
        thread::sleep(POLL_INTERVAL);
    }
    observer.model.connect();
    assert!(observer.model.snapshot().generation > old_generation);
    assert!(observer.model.request(RtcCommand::SessionStop).is_err());
    assert_eq!(
        session_records(),
        records,
        "selected or unrelated owner identity changed"
    );
    observer.adapter = selected_adapter(&uuid, None); // Explicit same immutable owner.
    assert_eq!(observer.status(RtcState::Running), counts);
    assert_eq!(observer.session, witness.session);
    assert_eq!(witness.status(RtcState::Running), counts);
    assert_eq!(
        session_records(),
        records,
        "selected or unrelated owner identity changed"
    );
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Fixture {
    fixture: String,
    locator: PathBuf,
    supervisor_uuid: String,
    runtime: PathBuf,
    graph: String,
    group: String,
    node: String,
    parameter: String,
    element_type: String,
    dimensions: Vec<u32>,
    schema: String,
    parameter_path: PathBuf,
    scalar_property: String,
    scalar_value: f32,
}

impl Fixture {
    fn read() -> Self {
        let path = PathBuf::from(
            std::env::var_os("PIPEWIREAO_GUI_RTC_FIXTURE")
                .expect("this legacy test requires the retired coordinator fixture harness"),
        );
        assert!(path.is_absolute(), "fixture manifest must be absolute");
        let owner = std::fs::metadata("/proc/self").unwrap().uid();
        let metadata = std::fs::symlink_metadata(&path).unwrap();
        assert!(metadata.is_file() && metadata.len() <= 16 * 1024);
        assert_eq!(metadata.uid(), owner);
        assert_eq!(metadata.mode() & 0o022, 0);
        let fixture: Self = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        assert_eq!(fixture.fixture, "isolated-recorded-non-actuating-v1");
        assert!(fixture.runtime.is_absolute());
        assert_eq!(fixture.runtime.canonicalize().unwrap(), fixture.runtime);
        let root = fixture.runtime.parent().unwrap();
        assert!(
            root.file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with("gui-rtc-")
        );
        assert!(
            fixture
                .runtime
                .file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with("run-")
        );
        for directory in [root, fixture.runtime.as_path()] {
            let metadata = std::fs::symlink_metadata(directory).unwrap();
            assert!(metadata.is_dir());
            assert_eq!(metadata.uid(), owner);
            assert_eq!(metadata.mode() & 0o777, 0o700);
        }
        assert_eq!(fixture.locator, root.join("control.json"));
        let metadata = std::fs::symlink_metadata(&fixture.locator).unwrap();
        assert!(metadata.is_file() && metadata.len() <= 4096);
        assert!(!fixture.supervisor_uuid.is_empty());
        assert_eq!(metadata.uid(), owner);
        assert_eq!(metadata.mode() & 0o077, 0);
        assert!(fixture.parameter_path.is_absolute());
        let metadata = std::fs::symlink_metadata(&fixture.parameter_path).unwrap();
        assert!(metadata.is_file());
        assert_eq!(metadata.uid(), owner);
        assert_eq!(metadata.mode() & 0o022, 0);
        assert_eq!(fixture.element_type, "F32_LE");
        assert!(!fixture.dimensions.is_empty() && !fixture.dimensions.contains(&0));
        let bytes = fixture
            .dimensions
            .iter()
            .try_fold(4_u64, |size, dim| size.checked_mul(u64::from(*dim)))
            .unwrap();
        assert!(bytes <= 512 * 1024 * 1024);
        assert_eq!(metadata.len(), bytes);
        for name in [
            &fixture.graph,
            &fixture.group,
            &fixture.node,
            &fixture.schema,
        ] {
            assert!(!name.is_empty() && name.len() <= 256);
        }
        assert_eq!(
            fixture.scalar_property.split_once(':').unwrap().0,
            fixture.node
        );
        assert!(!fixture.parameter.split_once(':').unwrap().1.is_empty());
        assert!(fixture.scalar_value.is_finite() && fixture.scalar_value != 0.0);
        fixture
    }

    fn scalar(&self, value: RtcScalar) -> RtcCommand {
        RtcCommand::PropertiesSet {
            graph: self.graph.clone(),
            values: BTreeMap::from([(self.scalar_property.clone(), value)]),
        }
    }

    fn property_generation(&self) -> RtcCommand {
        RtcCommand::PropertyGeneration {
            graph: self.graph.clone(),
            node: self.node.clone(),
        }
    }

    fn parameter_generation(&self) -> RtcCommand {
        RtcCommand::ParameterGeneration {
            graph: self.graph.clone(),
            node: self.parameter.split_once(':').unwrap().0.to_owned(),
        }
    }
}

struct Client {
    adapter: RtcAdapter,
    model: RtcModel,
    session: Option<String>,
}

/// Validate direct-session identity on every matched completion.
fn validate_reply_identity(reply: &RtcReply, session: &mut Option<String>) -> bool {
    let actual = reply.session_id.as_ref().expect("owner session identity");
    assert!(!actual.is_empty());
    if let Some(expected) = session {
        assert_eq!(actual, expected, "RTC owner session was replaced");
    } else {
        *session = Some(actual.clone());
    }
    assert!(reply.state.is_some(), "owner lifecycle observation");
    reply.accepted == Some(false)
}

#[test]
fn identity_validation_requires_exact_identity_for_success_and_rejection() {
    let mut session = Some("native-session:1".to_owned());
    let rejection = RtcReply {
        accepted: Some(false),
        id: "rejected".into(),
        session_id: Some("native-session:1".into()),
        state: Some(RtcState::Configuring),
        response: Err(RtcRejection {
            field: "session.state".into(),
            message: "request rejected".into(),
        }),
    };
    assert!(validate_reply_identity(&rejection, &mut session));
}

#[test]
#[should_panic(expected = "RTC owner session was replaced")]
fn identity_validation_rejects_replacement() {
    let mut session = Some("native-session:1".to_owned());
    let replacement = RtcReply {
        accepted: Some(true),
        id: "status".into(),
        session_id: Some("native-session:2".into()),
        state: Some(RtcState::Running),
        response: Ok((
            RtcOutcome::Observed,
            RtcResult::Status {
                lifecycle_state: RtcState::Running,
                running: true,
                owned_nodes: 2,
                owned_links: 1,
                discarded_buffers: 0,
            },
        )),
    };
    validate_reply_identity(&replacement, &mut session);
}

#[test]
#[should_panic(expected = "owner session identity")]
fn identity_validation_rejects_success_without_identity() {
    let mut session = None;
    let success = RtcReply {
        accepted: Some(true),
        id: "success".into(),
        session_id: None,
        state: None,
        response: Err(RtcRejection {
            field: "session.status".into(),
            message: "status unavailable".into(),
        }),
    };
    validate_reply_identity(&success, &mut session);
}

impl Client {
    fn new(fixture: &Fixture) -> Self {
        let mut model = RtcModel::new();
        model.connect();
        Self {
            adapter: selected_adapter(&fixture.supervisor_uuid, Some(&fixture.locator)),
            model,
            session: None,
        }
    }

    // Every exchange resolves before another is admitted. Unknown mutations fail;
    // only explicit read-only generation queries below are polled again.
    fn exchange(&mut self, command: RtcCommand) -> RtcReply {
        let request = self.model.request(command).unwrap();
        self.adapter.submit(request.clone()).unwrap();
        assert!(self.model.request(RtcCommand::Status).is_err());
        let deadline = Instant::now() + REQUEST_TIMEOUT + Duration::from_secs(2);
        let event = loop {
            if let Some(event) = self.adapter.poll() {
                break event;
            }
            assert!(
                Instant::now() < deadline,
                "no bounded adapter reply: {request:?}"
            );
            thread::sleep(Duration::from_millis(5));
        };
        let reply = match &event {
            RtcEvent::Reply { reply, .. } => reply,
            RtcEvent::Unknown { .. }
            | RtcEvent::NotSent { .. }
            | RtcEvent::ConnectionLost { .. } => {
                let observation = format!("{request:?} => {event:?}");
                eprintln!(
                    "RTC live: {}",
                    observation.chars().take(2048).collect::<String>()
                );
                self.model.apply(event.clone());
                panic!("RTC command outcome unknown; no mutation retry: {event:?}");
            }
        };
        let observation = format!("{request:?} => {reply:?}");
        eprintln!(
            "RTC live: {}",
            observation.chars().take(2048).collect::<String>()
        );
        if let RtcEvent::Reply { generation, .. } = &event {
            assert_eq!(*generation, request.generation);
        }
        assert_eq!(reply.id, request.id);
        let snapshotless_failure = validate_reply_identity(reply, &mut self.session);
        let reply = reply.clone();
        self.model.apply(event);
        let snapshot = self.model.snapshot();
        assert!(snapshot.pending.is_none());
        if !snapshotless_failure {
            assert_eq!(snapshot.session_id, self.session);
        }
        if reply.accepted != Some(false) {
            assert_eq!(snapshot.state, reply.state);
        }
        if snapshotless_failure {
            assert!(!snapshot.fresh_status);
            assert!(snapshot.session_id.is_none() && snapshot.state.is_none());
        }
        assert!(matches!(
            snapshot.last,
            Some(RtcLastOutcome::Accepted { .. } | RtcLastOutcome::Rejected { .. })
        ));
        reply
    }

    fn accepted(&mut self, command: RtcCommand, outcome: RtcOutcome) -> RtcResult {
        let (observed, result) = self.exchange(command).response.unwrap();
        assert_eq!(observed, outcome);
        result
    }

    fn status(&mut self, state: RtcState) -> (u64, u64) {
        let result = self.accepted(RtcCommand::Status, RtcOutcome::Observed);
        let RtcResult::Status {
            lifecycle_state,
            running,
            owned_nodes,
            owned_links,
            ..
        } = result
        else {
            panic!("expected owner status");
        };
        assert_eq!(lifecycle_state, state);
        assert_eq!(running, state == RtcState::Running);
        // The session can own links between nodes managed by other processes.
        assert!(owned_links > 0);
        assert!(self.model.snapshot().fresh_status);
        (owned_nodes, owned_links)
    }

    fn generation(&mut self, command: RtcCommand) -> RtcGeneration {
        match self.accepted(command, RtcOutcome::Observed) {
            RtcResult::PropertyGeneration { generation, .. }
            | RtcResult::ParameterGeneration { generation, .. } => generation,
            result => panic!("expected owner generation: {result:?}"),
        }
    }

    fn await_adoption(&mut self, command: RtcCommand, previous: RtcGeneration) -> RtcGeneration {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            let generation = self.generation(command.clone());
            if generation.requested > previous.requested
                && generation.active == Some(generation.requested)
                && generation.active > previous.active
            {
                return generation;
            }
            assert!(
                Instant::now() < deadline,
                "active adoption was not observed"
            );
            thread::sleep(Duration::from_millis(50));
        }
    }

    fn group(&mut self, fixture: &Fixture, state: RtcGroupState) {
        let RtcResult::Groups(groups) = self.accepted(RtcCommand::Groups, RtcOutcome::Observed)
        else {
            panic!("expected execution groups");
        };
        assert_eq!(groups.get(&fixture.group), Some(&state));
        assert_eq!(self.model.snapshot().groups, Some(groups));
    }

    fn scalar_value(&mut self, fixture: &Fixture, value: f32) {
        let RtcResult::Properties { values, .. } = self.accepted(
            RtcCommand::Properties {
                graph: fixture.graph.clone(),
            },
            RtcOutcome::Observed,
        ) else {
            panic!("expected declared properties");
        };
        assert_eq!(
            values.get(&fixture.scalar_property),
            Some(&RtcScalar::Float(value))
        );
        assert_eq!(
            self.model.snapshot().properties.get(&fixture.graph),
            Some(&values)
        );
    }
}

#[test]
#[ignore = "legacy coordinator fixture manifest; not qualified for WirePlumber"]
fn isolated_systemd_rtc_updates_and_reconnect() {
    let fixture = Fixture::read();
    let mut client = Client::new(&fixture);
    assert!(client.model.request(RtcCommand::SessionStop).is_err());
    let counts = client.status(RtcState::Running);
    client.group(&fixture, RtcGroupState::Running);
    let initial_properties = client.accepted(
        RtcCommand::Properties {
            graph: fixture.graph.clone(),
        },
        RtcOutcome::Observed,
    );
    assert!(
        matches!(initial_properties, RtcResult::Properties { ref values, .. }
        if matches!(values.get(&fixture.scalar_property), Some(RtcScalar::Float(_))))
    );
    let property_before = client.generation(fixture.property_generation());
    let parameter_before = client.generation(fixture.parameter_generation());
    let mut before_rejection = client.model.snapshot();
    for command in [
        fixture.scalar(RtcScalar::Int(1)),
        RtcCommand::PropertiesSet {
            graph: fixture.graph.clone(),
            values: BTreeMap::from([("gui_test_unknown_node:gain".into(), RtcScalar::Float(1.0))]),
        },
        RtcCommand::Reset,
    ] {
        let reply = client.exchange(command);
        let rejection = reply.response.as_ref().unwrap_err();
        assert!(!rejection.field.is_empty() && !rejection.message.is_empty());
        let rejected = client.model.snapshot();
        match reply.accepted {
            Some(false) => {
                assert_eq!(rejected.state, before_rejection.state);
                assert_eq!(rejected.status, before_rejection.status);
                assert_eq!(rejected.groups, before_rejection.groups);
                assert_eq!(rejected.properties, before_rejection.properties);
                assert_eq!(
                    rejected.property_generations,
                    before_rejection.property_generations
                );
                assert_eq!(
                    rejected.parameter_generations,
                    before_rejection.parameter_generations
                );
                assert!(rejected.fresh_status);
            }
            Some(true) => {
                assert!(!rejected.fresh_status);
                assert!(client.model.request(RtcCommand::SessionStop).is_err());
                if reply.session_id.is_none() {
                    assert!(reply.state.is_some());
                    assert!(rejected.session_id.is_none() && rejected.state.is_none());
                    assert!(rejected.properties.is_empty());
                    assert!(rejected.property_generations.is_empty());
                    assert!(rejected.parameter_generations.is_empty());
                } else {
                    assert_eq!(
                        rejected.session_id.as_ref(),
                        client.session.as_ref(),
                        "failed completion with a session status retains owner identity"
                    );
                    assert_eq!(rejected.properties, before_rejection.properties);
                    assert_eq!(
                        rejected.property_generations,
                        before_rejection.property_generations
                    );
                    assert_eq!(
                        rejected.parameter_generations,
                        before_rejection.parameter_generations
                    );
                }

                assert_eq!(client.status(RtcState::Running), counts);
                client.group(&fixture, RtcGroupState::Running);
                assert_eq!(
                    client.accepted(
                        RtcCommand::Properties {
                            graph: fixture.graph.clone(),
                        },
                        RtcOutcome::Observed,
                    ),
                    initial_properties
                );
                assert_eq!(
                    client.generation(fixture.property_generation()),
                    property_before
                );
                assert_eq!(
                    client.generation(fixture.parameter_generation()),
                    parameter_before
                );
                before_rejection = client.model.snapshot();
            }
            other => panic!("unexpected RTC acceptance for rejection probe: {other:?}"),
        }
    }
    assert_eq!(
        client.generation(fixture.property_generation()),
        property_before
    );
    assert_eq!(
        client.generation(fixture.parameter_generation()),
        parameter_before
    );
    assert_eq!(
        client.accepted(
            RtcCommand::Properties {
                graph: fixture.graph.clone()
            },
            RtcOutcome::Observed,
        ),
        initial_properties
    );
    assert_eq!(client.status(RtcState::Running), counts);

    let scalar = client.accepted(
        fixture.scalar(RtcScalar::Float(fixture.scalar_value)),
        RtcOutcome::Active,
    );
    assert!(matches!(scalar, RtcResult::PropertiesSet {
        ref generations, active_adoption_observed: true, ..
    } if generations.get(&fixture.node).is_some_and(|generation|
        generation.is_some_and(|value| value.requested > property_before.requested
            && value.active == Some(value.requested)))));
    let property_active = client.generation(fixture.property_generation());
    assert!(property_active.requested > property_before.requested);
    assert_eq!(property_active.active, Some(property_active.requested));
    client.scalar_value(&fixture, fixture.scalar_value);

    let publication = client.accepted(
        RtcCommand::Parameter {
            graph: fixture.graph.clone(),
            parameter: fixture.parameter.clone(),
            element_type: fixture.element_type.clone(),
            dimensions: fixture.dimensions.clone(),
            schema: fixture.schema.clone(),
            path: fixture.parameter_path.to_str().unwrap().to_owned(),
        },
        RtcOutcome::Submitted,
    );
    assert!(matches!(
        publication,
        RtcResult::Parameter {
            active_adoption_observed: false,
            ..
        }
    ));
    client.await_adoption(fixture.parameter_generation(), parameter_before);

    // A second independent GUI client may observe the same owner. Neither
    // adapter destruction nor client-model reconnection owns RTC lifecycle.
    let mut second = Client::new(&fixture);
    assert_eq!(second.status(RtcState::Running), counts);
    assert_eq!(second.session, client.session);
    let old_generation = client.model.snapshot().generation;
    drop(client.adapter);
    client.model.disconnect();
    let disconnected = client.model.snapshot();
    assert!(!disconnected.connected && !disconnected.fresh_status);
    assert!(disconnected.session_id.is_none() && disconnected.status.is_none());
    assert!(client.model.request(RtcCommand::SessionStop).is_err());
    assert_eq!(second.status(RtcState::Running), counts);
    client.model.connect();
    assert!(client.model.snapshot().generation > old_generation);
    assert!(client.model.request(RtcCommand::SessionStop).is_err());
    let deadline = Instant::now() + REQUEST_TIMEOUT + Duration::from_secs(2);
    while ACTIVE_WORKERS.load(Ordering::Acquire) > 1 {
        assert!(Instant::now() < deadline, "detached worker did not retire");
        thread::sleep(POLL_INTERVAL);
    }
    client.adapter = selected_adapter(&fixture.supervisor_uuid, Some(&fixture.locator));
    assert_eq!(client.status(RtcState::Running), counts);
    client.group(&fixture, RtcGroupState::Running);
    client.scalar_value(&fixture, fixture.scalar_value);
    assert_eq!(second.status(RtcState::Running), counts);
    eprintln!("RTC live: updates/reconnect passed; owner remains Running for harness cleanup");
}

#[test]
#[ignore = "legacy coordinator fixture manifest; not qualified for WirePlumber"]
fn isolated_systemd_rtc_lifecycle() {
    let fixture = Fixture::read();
    let mut client = Client::new(&fixture);
    let counts = client.status(RtcState::Running);
    client.group(&fixture, RtcGroupState::Running);

    for (command, state) in [
        (
            RtcCommand::StopGroup {
                group: fixture.group.clone(),
            },
            RtcGroupState::Stopped,
        ),
        (
            RtcCommand::StartGroup {
                group: fixture.group.clone(),
            },
            RtcGroupState::Running,
        ),
    ] {
        assert_eq!(client.status(RtcState::Running), counts);
        let result = client.accepted(command, RtcOutcome::Requested);
        assert!(
            matches!(result, RtcResult::Group { requested, observed: Some(observed), .. }
            if requested == state && observed == state)
        );
        assert!(!client.model.snapshot().fresh_status);
        assert_eq!(client.status(RtcState::Running), counts);
        client.group(&fixture, state);
    }

    assert_eq!(
        client.accepted(RtcCommand::SessionStop, RtcOutcome::Completed),
        RtcResult::Session {
            state: RtcState::Ready
        }
    );
    assert_eq!(client.status(RtcState::Ready), counts);
    assert_eq!(
        client.accepted(RtcCommand::Reset, RtcOutcome::Completed),
        RtcResult::Session {
            state: RtcState::Ready
        }
    );
    assert_eq!(client.status(RtcState::Ready), counts);
    let stopped_before = client.generation(fixture.property_generation());
    let stopped_value = fixture.scalar_value * 0.5;
    let stopped = client.accepted(
        fixture.scalar(RtcScalar::Float(stopped_value)),
        RtcOutcome::Submitted,
    );
    assert!(matches!(
        stopped,
        RtcResult::PropertiesSet {
            active_adoption_observed: false,
            ..
        }
    ));
    assert_eq!(client.status(RtcState::Ready), counts);
    assert_eq!(
        client.accepted(RtcCommand::SessionStart, RtcOutcome::Completed),
        RtcResult::Session {
            state: RtcState::Running
        }
    );
    assert_eq!(client.status(RtcState::Running), counts);
    client.await_adoption(fixture.property_generation(), stopped_before);
    client.scalar_value(&fixture, stopped_value);

    eprintln!("RTC live: lifecycle passed; owner remains Running for harness cleanup");
}

/// Two independently owned installed sessions, one explicitly stopped by the
/// harness. This observer only verifies identities, queries Status and renders.
#[test]
#[ignore = "requires two exact harness-owned installed sessions with duplicate labels, one stopped"]
fn native_session_duplicate_labels_and_distinct_states() {
    use pipewireao_gui::rtc::RtcSessionLifecycle;
    use pipewireao_gui::view_panel::{RtcPanel, RtcSessionPicker, RtcSessionPickerView};
    let primary = std::env::var("PIPEWIREAO_GUI_NATIVE_SESSION_UUID").unwrap();
    let peer = std::env::var("PIPEWIREAO_GUI_NATIVE_PEER_UUID").unwrap();
    assert_ne!(primary, peer);
    let records = session_records();
    assert_eq!(
        records.len(),
        2,
        "private registry must contain only the two owned sessions"
    );
    let first = records.get(&primary).expect("primary exact published UUID");
    let second = records.get(&peer).expect("peer exact published UUID");
    assert_eq!(first.label, second.label);
    assert_ne!(first.owner_pid, second.owner_pid);
    assert_ne!(first.remote, second.remote);
    let entries: Vec<_> = [first, second]
        .into_iter()
        .map(|record| {
            entry_dto(discovery::DiscoveryEntry::new(
                Some(record.clone()),
                discovery::Verification::Unverified,
                "actual installed owner publication",
            ))
        })
        .collect();
    let mut identities = Vec::new();
    for (uuid, lifecycle, state) in [
        (&primary, RtcSessionLifecycle::Running, RtcState::Running),
        (&peer, RtcSessionLifecycle::SessionReady, RtcState::Ready),
    ] {
        let adapter = RtcAdapter::select(record_dto(records[uuid].clone()), 1).unwrap();
        let deadline = Instant::now() + REQUEST_TIMEOUT + Duration::from_secs(2);
        let selected = loop {
            if let Some(result) = adapter.poll_session() {
                break result.unwrap();
            }
            assert!(Instant::now() < deadline, "two-session selection timed out");
            thread::sleep(POLL_INTERVAL);
        };
        assert_eq!(selected.record, record_dto(records[uuid].clone()));
        assert_eq!(selected.lifecycle, lifecycle);
        assert!(selected.global_id > 0 && selected.object_serial > 0 && selected.query_token > 0);
        let mut model = RtcModel::new();
        model.connect();
        adapter
            .submit(model.request(RtcCommand::Status).unwrap())
            .unwrap();
        let event = loop {
            if let Some(event) = adapter.poll() {
                break event;
            }
            assert!(Instant::now() < deadline, "two-session Status timed out");
            thread::sleep(POLL_INTERVAL);
        };
        assert!(matches!(event, RtcEvent::Reply { .. }));
        model.apply(event);
        let snapshot = model.snapshot();
        assert!(snapshot.fresh_status && snapshot.state.is_some());
        assert_eq!(snapshot.state, Some(state));
        let context = egui::Context::default();
        let mut picker = RtcSessionPicker;
        let mut panel = RtcPanel::default();
        let mut actions = Vec::new();
        let output = context.run_test_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1024.0, 900.0),
                )),
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    assert!(
                        picker
                            .show(
                                ui,
                                RtcSessionPickerView {
                                    entries: &entries,
                                    refreshing: false,
                                    selecting_session: None,
                                    selected: Some(&selected),
                                    fresh_status: snapshot.fresh_status,
                                    fresh_state: snapshot.state,
                                    error: None,
                                },
                            )
                            .is_none()
                    );
                    panel.show(ui, &snapshot, &mut actions);
                });
            },
        );
        assert!(
            actions.is_empty(),
            "passive two-entry picker emitted controls"
        );
        fn text(shape: &egui::Shape, result: &mut String) {
            match shape {
                egui::Shape::Text(value) => result.push_str(value.galley.text()),
                egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| text(shape, result)),
                _ => {}
            }
        }
        let mut rendered_text = String::new();
        for shape in &output.shapes {
            text(&shape.shape, &mut rendered_text);
        }
        assert!(rendered_text.contains(&primary) && rendered_text.contains(&peer));
        assert!(
            !context
                .tessellate(output.shapes, output.pixels_per_point)
                .is_empty()
        );
        identities.push(serde_json::json!({
            "uuid": selected.record.session_id, "owner_pid": selected.record.owner_pid,
            "incarnation": selected.record.incarnation, "remote": selected.record.remote,
            "label": selected.record.label, "global_id": selected.global_id,
            "serial": selected.object_serial, "query_token": selected.query_token,
            "lifecycle": format!("{:?}", selected.lifecycle), "session_state": format!("{:?}", snapshot.state),
        }));
        drop(adapter);
    }
    let evidence = std::env::var_os("PIPEWIREAO_GUI_DUPLICATE_EVIDENCE").unwrap();
    let evidence = PathBuf::from(evidence);
    assert!(!evidence.exists());
    std::fs::write(
        evidence,
        serde_json::to_vec_pretty(&serde_json::json!({
            "scope": "two actual installed native owner identities and production picker rendered offscreen; only read-only Status",
            "selected": identities,
        }))
        .unwrap(),
    )
    .unwrap();
    eprintln!("RTC_DUPLICATE_SELECTION verified=2 stopped=1 rendered=2 read_only=true");
}
