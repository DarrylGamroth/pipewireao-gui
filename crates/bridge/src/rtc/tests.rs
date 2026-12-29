use super::*;
use pipewireao_gui::{
    client::{FloatConstraint, FloatStorage, PropertyRole, PropertyShape},
    operator_view::parse_and_validate,
};
use std::{
    collections::BTreeMap,
    sync::atomic::AtomicUsize,
    time::{Duration, Instant},
};

fn configured() -> OperatorViewDocument {
    parse_and_validate(
        "schema_version: 11\nsession: { label: configured, graphs: [graph] }\nview: []\n",
        ConfigLimits::DEFAULT,
    )
    .unwrap()
}

fn fake_attachment() -> (
    Attachment,
    std::sync::mpsc::Receiver<Instant>,
    std::sync::mpsc::SyncSender<()>,
    Arc<AtomicUsize>,
) {
    let (adapter, arrival, release, commands) = RtcAdapter::bridge_test_adapter();
    let mut model = RtcModel::new();
    model.connect_generation(7);
    let mut attachment = Attachment {
        control: Arc::new(Control {
            profile: rtc_bridge::Profile::Restricted,
            registry: None,
            selected_record: None,
            remote: "/tmp/private/core".into(),
            document: configured(),
            busy: Arc::new(AtomicBool::new(false)),
            workers: WorkerBudget::new(MAX_RTC_CLIENTS),
        }),
        generation: 7,
        adapter: Some(adapter),
        model,
        selected: None,
        resolved: None,
        graph: GraphSnapshot {
            generation: 44,
            connection_status: ConnectionStatus::Connected,
            ..Default::default()
        },
        enabled: false,
        last_id: 0,
        last_native_id: 0,
        pending: None,
        response: None,
        context_response: None,
        last_context: None,
        loops: CorrectionLoops::default(),
        properties_graphs: BTreeMap::new(),
    };
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        if let Some(response) = attachment.poll() {
            assert!(matches!(response.event, Event::Selected(_)));
            break;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(2));
    }
    (attachment, arrival, release, commands)
}

fn browser(id: u64, command: RtcCommand) -> rtc_bridge::Request {
    rtc_bridge::Request {
        generation: 7,
        id,
        action: Action::Command(RtcRequest {
            id: format!("gui-7-{id}"),
            generation: 7,
            session_id: Some("12345678-1234-1234-1234-123456789abc".into()),
            command,
        }),
    }
}

fn fresh(attachment: &mut Attachment) {
    let request = attachment.model.request(RtcCommand::Status).unwrap();
    attachment.model.apply(RtcEvent::Reply {
        generation: 7,
        reply: RtcReply {
            id: request.id,
            accepted: Some(true),
            session_id: attachment
                .selected
                .as_ref()
                .map(|s| s.record.session_id.clone()),
            state: Some(RtcState::Running),
            response: Ok((
                RtcOutcome::Observed,
                RtcResult::Status {
                    lifecycle_state: RtcState::Running,
                    running: true,
                    owned_nodes: 1,
                    owned_links: 1,
                    discarded_buffers: 0,
                },
            )),
        },
    });
}

#[test]
fn rejected_stale_disabled_and_forbidden_requests_have_no_native_effects() {
    let _lock = crate::rtc_adapter::WORKER_TEST.lock().unwrap();
    let (mut attachment, _, _, commands) = fake_attachment();
    let mut stale = browser(1, RtcCommand::Status);
    stale.generation = 6;
    assert!(attachment.request(stale).is_err());
    assert!(
        attachment
            .request(browser(1, RtcCommand::SessionStop))
            .is_err()
    );
    fresh(&mut attachment);
    let mutation = RtcCommand::PropertiesSet {
        guard: None,
        graph: "graph".into(),
        values: BTreeMap::from([("gain".into(), RtcScalar::Float(0.5))]),
    };
    assert!(attachment.request(browser(2, mutation)).is_err());
    assert!(
        attachment
            .request(browser(
                3,
                RtcCommand::Properties {
                    graph: "other".into()
                }
            ))
            .is_err()
    );
    let mut wrong = browser(4, RtcCommand::Status);
    if let Action::Command(request) = &mut wrong.action {
        request.session_id = Some("other-session".into());
    }
    assert!(attachment.request(wrong).is_err());
    assert_eq!(commands.load(Ordering::Acquire), 0);
}

#[test]
fn scalar_admission_requires_current_graph_readback_and_native_constraints() {
    let _lock = crate::rtc_adapter::WORKER_TEST.lock().unwrap();
    let (mut attachment, arrival, release, commands) = fake_attachment();
    let control = Arc::get_mut(&mut attachment.control).unwrap();
    control.profile = rtc_bridge::Profile::Full;
    control.document = parse_and_validate("schema_version: 11\nsession: {label: configured, graphs: [graph], correction_loops: [{id: correction, title: Correction, graph: graph, property: 'controller:closed'}]}\nview: []\n", ConfigLimits::DEFAULT).unwrap();
    fresh(&mut attachment);
    attachment.enabled = true;
    // Native metadata must be present independently of browser assertions.
    assert!(
        attachment
            .validate_command(&RtcCommand::PropertiesSet {
                guard: None,
                graph: "graph".into(),
                values: BTreeMap::from([("gain".into(), RtcScalar::Float(0.5))])
            })
            .is_err()
    );
    let info = pipewireao_gui::client::PropInfoSnapshot {
        key: PropertyKey::Name("gain".into()),
        name: "gain".into(),
        display_name: None,
        description: None,
        group: None,
        visibility: None,
        shape: PropertyShape::Float {
            storage: FloatStorage::Float,
            constraint: FloatConstraint {
                default: 0.5,
                minimum: Some(0.0),
                maximum: Some(1.0),
                step: Some(0.25),
            },
        },
        writable: true,
        role: PropertyRole::Value,
    };
    let observed = RtcScalar::Float(0.5);
    assert!(validate_rtc_scalar(&info, &observed, &RtcScalar::Float(0.75)).is_ok());
    for value in [
        RtcScalar::Float(2.0),
        RtcScalar::Float(0.6),
        RtcScalar::Double(0.5),
        RtcScalar::Float(f32::NAN),
    ] {
        assert!(validate_rtc_scalar(&info, &observed, &value).is_err());
    }
    assert_eq!(commands.load(Ordering::Acquire), 0);
    use pipewire::spa::{
        self,
        pod::{ChoiceValue, Object, Property, Value, serialize::PodSerializer},
        utils::{Choice, ChoiceEnum, ChoiceFlags},
    };
    let raw = PodSerializer::serialize(
        std::io::Cursor::new(Vec::new()),
        &Value::Object(Object {
            type_: spa::sys::SPA_TYPE_OBJECT_PropInfo,
            id: spa::sys::SPA_PARAM_PropInfo,
            properties: vec![
                Property::new(spa::sys::SPA_PROP_INFO_name, Value::String("gain".into())),
                Property::new(spa::sys::SPA_PROP_INFO_params, Value::Bool(true)),
                Property::new(
                    spa::sys::SPA_PROP_INFO_type,
                    Value::Choice(ChoiceValue::Float(Choice(
                        ChoiceFlags::empty(),
                        ChoiceEnum::Range {
                            default: 0.5,
                            min: 0.0,
                            max: 1.0,
                        },
                    ))),
                ),
            ],
        }),
    )
    .unwrap()
    .0
    .into_inner();
    let closed = PodSerializer::serialize(
        std::io::Cursor::new(Vec::new()),
        &Value::Object(Object {
            type_: spa::sys::SPA_TYPE_OBJECT_PropInfo,
            id: spa::sys::SPA_PARAM_PropInfo,
            properties: vec![
                Property::new(
                    spa::sys::SPA_PROP_INFO_name,
                    Value::String("controller:closed".into()),
                ),
                Property::new(spa::sys::SPA_PROP_INFO_params, Value::Bool(true)),
                Property::new(spa::sys::SPA_PROP_INFO_type, Value::Bool(false)),
            ],
        }),
    )
    .unwrap()
    .0
    .into_inner();
    attachment.graph.nodes.push(NodeSnapshot {
        id: 33,
        object_serial: Some(50),
        name: "graph".into(),
        prop_info: Arc::new(vec![(0, raw), (1, closed)]),
        ..Default::default()
    });
    let (adapter, peer) = RtcAdapter::test_peer(7);
    let dispatch_adapter = attachment.adapter.replace(adapter).unwrap();
    let queue_properties = |attachment: &mut Attachment, id| {
        attachment
            .request(browser(
                id,
                RtcCommand::Properties {
                    graph: "graph".into(),
                },
            ))
            .unwrap();
        let request = peer.take_request().expect("forwarded Properties read");
        peer.send(RtcEvent::Reply {
            generation: request.generation,
            reply: RtcReply {
                id: request.id,
                accepted: Some(true),
                session_id: request.session_id,
                state: Some(RtcState::Running),
                response: Ok((
                    RtcOutcome::Observed,
                    RtcResult::Properties {
                        graph: "graph".into(),
                        values: [
                            ("gain".into(), RtcScalar::Float(0.5)),
                            ("controller:closed".into(), RtcScalar::Bool(false)),
                        ]
                        .into(),
                    },
                )),
            },
        });
    };
    let poll_properties = |attachment: &mut Attachment, id| {
        let reply = attachment.poll().expect("queued Properties reply");
        assert_eq!(reply.id, id);
        assert!(matches!(reply.event, Event::Rtc(RtcEvent::Reply { .. })));
        assert!(matches!(attachment.poll().unwrap().event, Event::Loops(_)));
    };
    let command = RtcCommand::PropertiesSet {
        guard: None,
        graph: "graph".into(),
        values: [
            ("gain".into(), RtcScalar::Float(0.75)),
            ("controller:closed".into(), RtcScalar::Bool(true)),
        ]
        .into(),
    };
    queue_properties(&mut attachment, 1);
    poll_properties(&mut attachment, 1);
    assert!(attachment.validate_command(&command).is_ok());

    let mut replacement = attachment.graph.clone();
    replacement.nodes[0].object_serial = Some(51);
    attachment.update_graph(&replacement);
    assert_eq!(
        attachment.request(browser(2, command.clone())).unwrap_err(),
        "Fresh owner Properties are required",
    );
    assert!(peer.take_request().is_none());

    queue_properties(&mut attachment, 3);
    replacement.generation += 1;
    attachment.update_graph(&replacement);
    poll_properties(&mut attachment, 3);
    assert_eq!(
        attachment.request(browser(4, command.clone())).unwrap_err(),
        "Fresh owner Properties are required",
    );
    assert!(peer.take_request().is_none());

    queue_properties(&mut attachment, 5);
    poll_properties(&mut attachment, 5);
    attachment.adapter = Some(dispatch_adapter);
    attachment.request(browser(6, command)).unwrap();
    arrival.recv_timeout(Duration::from_secs(2)).unwrap();
    assert_eq!(commands.load(Ordering::Acquire), 1);
    release.send(()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        if let Some(response) = attachment.poll() {
            assert!(
                matches!(response.event, Event::Rtc(RtcEvent::Unknown { id, .. }) if id == "gui-7-6")
            );
            assert!(!attachment.enabled);
            break;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn one_global_operation_is_dispatched_and_busy_peers_never_queue() {
    let _lock = crate::rtc_adapter::WORKER_TEST.lock().unwrap();
    let (mut first, arrival, release, commands) = fake_attachment();
    let (mut second, _, _, second_commands) = fake_attachment();
    // Ordinary verified reads and mutations retain the original immediate
    // admission rule. Only the first Status can wait before native submission.
    fresh(&mut first);
    fresh(&mut second);
    Arc::get_mut(&mut first.control).unwrap().profile = rtc_bridge::Profile::Full;
    second.control = Arc::clone(&first.control);
    second.enabled = true;
    first.request(browser(1, RtcCommand::Status)).unwrap();
    arrival.recv_timeout(Duration::from_secs(2)).unwrap();
    assert_eq!(
        second
            .request(browser(1, RtcCommand::SessionStop))
            .unwrap_err(),
        "RTC operation is busy"
    );
    assert!(second.request(browser(2, RtcCommand::Status)).is_err());
    assert_eq!(commands.load(Ordering::Acquire), 1);
    assert_eq!(second_commands.load(Ordering::Acquire), 0);
    drop(first);
    assert!(
        second.request(browser(3, RtcCommand::Status)).is_err(),
        "retiring operation retains admission"
    );
    release.send(()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    while second.control.busy.load(Ordering::Acquire) {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn dm_document() -> OperatorViewDocument {
    use sha2::{Digest, Sha256};
    let text = r#"
schema_version: 11
session: { label: configured, graphs: [graph] }
view:
- kind: deformable_mirror_actuator_map
  id: mirror
  title: Mirror
  instrument: mirror
  native_demanded:
    expected_schema: demanded
    units: µm OPD
    source: { node_name: demanded, media_name: demanded-vector }
  native_engineering_offset:
    expected_schema: pipewireao/dm-offset-opd-um-f32/1
    units: µm OPD
    source: { node_name: offset, media_name: offset-vector }
  native_shape_control:
    parameter:
      title: Offset
      graph: graph
      parameter: sum:offset
      shape: [2]
      layout: row-major
      schema: pipewireao/dm-offset-opd-um-f32/1
      units: µm OPD
"#;
    let metadata = serde_json::json!({
        "schema_version": 2, "id": "instrument", "calibration_identity": format!("sha256:{}", "a".repeat(64)), "scientific_identity": format!("sha256:{}", "b".repeat(64)),
        "deformable_mirrors": { "mirror": {
            "layout": { "schema_version": 1, "name": "Grid", "command_order": "Owner", "axis_labels": ["column", "row"], "grid_shape": [2,1], "command_positions": [[1,1],[2,1]] },
            "units": "µm OPD", "command_scale_m": 1e-6, "limiter": {"kind": "amplitude", "lower": [-1.0,-1.0], "upper": [1.0,1.0]},
            "shape_control": {"bases": [{"id": "piston", "name": "Piston", "units": "µm OPD", "coefficient_limit": 0.1, "normalization": "supplied", "definition": {"kind": "sampled", "modes": [{"name": "Piston", "values": [1.0,1.0]}], "artifact_sha256": "a".repeat(64)}}]}
        }}, "wavefront_sensors": {}
    }).to_string();
    let definition = pipewireao_gui::operator_view::instrument::InstrumentDefinition::parse(
        &metadata,
        &format!("{:x}", Sha256::digest(metadata.as_bytes())),
    )
    .unwrap();
    parse_and_validate(text, ConfigLimits::DEFAULT)
        .unwrap()
        .resolve_instrument(&definition, ConfigLimits::DEFAULT)
        .unwrap()
}

#[test]
fn dm_vector_requires_verified_view_exact_parameter_and_current_native_queue_identity() {
    // The cache lock and retained files belong to this bridge alone.
    const CHILD: &str = "PIPEWIREAO_DM_BRIDGE_TEST";
    if std::env::var_os(CHILD).is_none() {
        let cache = tempfile::tempdir().unwrap();
        let thread = std::thread::current();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", thread.name().unwrap()])
            .env(CHILD, "1")
            .env("XDG_CACHE_HOME", cache.path())
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("1 passed"),
            "{stdout}\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }
    let _lock = crate::rtc_adapter::WORKER_TEST.lock().unwrap();
    let (mut attachment, _, _, commands) = fake_attachment();
    attachment.resolved = Some(dm_document());
    attachment.graph.nodes.push(NodeSnapshot {
        id: 88,
        object_serial: Some(u64::MAX),
        name: "offset".into(),
        media_name: "offset-vector".into(),
        device_api: "pipewireao.queue".into(),
        queue_id: "offset-queue".into(),
        media_class: "Stream/Source".into(),
        ..Default::default()
    });
    let source = NodeIdentity::with_object_serial(
        pipewireao_gui::client::ConnectionGeneration(9),
        88,
        Some(u64::MAX),
    );
    let parameter = RtcCommand::Parameter {
        graph: "graph".into(),
        parameter: "sum:offset".into(),
        element_type: "F32_LE".into(),
        dimensions: vec![2],
        schema: pipewireao_gui::schemas::PDM_ENGINEERING_OFFSET_V1.into(),
        path: String::new(),
    };
    assert!(
        attachment
            .dm_binding(&parameter, "mirror", source, &[0.1, -0.2])
            .is_ok()
    );
    for values in [
        vec![0.1],
        vec![f32::NAN, 0.0],
        vec![0.0; rtc_bridge::MAX_VALUES + 1],
    ] {
        assert!(
            attachment
                .dm_binding(&parameter, "mirror", source, &values)
                .is_err()
        );
    }
    let mut wrong_source = source;
    wrong_source.object_serial = Some(1);
    assert!(
        attachment
            .dm_binding(&parameter, "mirror", wrong_source, &[0.0; 2])
            .is_err()
    );
    assert!(
        attachment
            .dm_binding(&parameter, "other", source, &[0.0; 2])
            .is_err()
    );
    let mut path = parameter.clone();
    if let RtcCommand::Parameter { path, .. } = &mut path {
        *path = "/browser/path".into();
    }
    assert!(
        attachment
            .dm_binding(&path, "mirror", source, &[0.0; 2])
            .is_err()
    );
    let (adapter, peer) = RtcAdapter::test_peer(7);
    attachment.adapter = Some(adapter);
    fresh(&mut attachment);
    attachment.enabled = true;
    let offset = |id, source| {
        let mut envelope = browser(id, parameter.clone());
        let Action::Command(request) = envelope.action else {
            unreachable!()
        };
        envelope.action = Action::DmOffset {
            settings: None,
            request,
            source,
            view_id: "mirror".into(),
            values: vec![0.1, -0.2],
        };
        envelope
    };
    let cache = std::path::PathBuf::from(std::env::var_os("XDG_CACHE_HOME").unwrap());
    assert!(
        attachment
            .request(offset(1, wrong_source))
            .unwrap_err()
            .contains("current native queue")
    );
    let busy = OperationPermit::reserve(Arc::clone(&attachment.control.busy)).unwrap();
    assert!(attachment.request(offset(2, source)).is_err());
    assert!(peer.take_request().is_none());
    assert!(std::fs::read_dir(&cache).unwrap().next().is_none());
    drop(busy);
    attachment.request(offset(3, source)).unwrap();
    assert!(
        attachment
            .request(offset(4, source))
            .unwrap_err()
            .contains("pending")
    );
    let file = std::fs::read_dir(cache.join("pipewireao-gui-artifacts"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|p| p.file_name().unwrap() != ".lock")
        .unwrap();
    assert_eq!(
        std::fs::read(&file).unwrap(),
        [0.1_f32.to_le_bytes(), (-0.2_f32).to_le_bytes()].concat()
    );
    let sent = peer.take_request().unwrap();
    assert!(
        matches!(sent.command, RtcCommand::Parameter{path, ..} if std::path::Path::new(&path)==file)
    );
    assert!(!file.exists() && peer.take_request().is_none());

    attachment.resolved = None;
    assert!(
        attachment
            .dm_binding(&parameter, "mirror", source, &[0.0; 2])
            .is_err()
    );
    assert_eq!(commands.load(Ordering::Acquire), 0);
}

#[test]
fn browser_owner_rejection_disables_writes_and_transport_loss_keeps_its_identity() {
    let _lock = crate::rtc_adapter::WORKER_TEST.lock().unwrap();
    let (mut attachment, _, _, _) = fake_attachment();
    let (adapter, peer) = RtcAdapter::test_peer(7);
    attachment.adapter = Some(adapter);
    Arc::get_mut(&mut attachment.control).unwrap().profile = rtc_bridge::Profile::Full;
    fresh(&mut attachment);
    let enable = |id| rtc_bridge::Request {
        generation: 7,
        id,
        action: Action::Enable(true),
    };
    attachment.request(enable(1)).unwrap();
    assert!(
        attachment
            .request(browser(2, RtcCommand::SessionStop))
            .is_err()
    );
    assert!(peer.take_request().is_none());
    assert!(matches!(
        attachment.poll().unwrap().event,
        Event::Enabled(true)
    ));
    attachment
        .request(browser(3, RtcCommand::SessionStop))
        .unwrap();
    let sent = peer.take_request().unwrap();
    assert_eq!(sent.command, RtcCommand::SessionStop);
    peer.send(RtcEvent::Reply {
        generation: 7,
        reply: RtcReply {
            id: sent.id,
            session_id: sent.session_id,
            accepted: Some(false),
            state: Some(RtcState::Running),
            response: Err(RtcRejection {
                field: "state".into(),
                message: "busy".into(),
            }),
        },
    });
    assert!(
        matches!(attachment.poll().unwrap(),Response {id:3,event:Event::Rtc(RtcEvent::Reply{reply,..}),..} if reply.id=="gui-7-3" && reply.accepted==Some(false))
    );
    assert!(!attachment.enabled);
    assert!(matches!(
        attachment.poll().unwrap(),
        Response {
            id: 0,
            event: Event::Loops(_),
            ..
        }
    ));
    assert!(
        attachment
            .request(browser(4, RtcCommand::SessionStop))
            .is_err()
    );
    assert!(peer.take_request().is_none());
    attachment.request(browser(5, RtcCommand::Status)).unwrap();
    assert_eq!(peer.take_request().unwrap().command, RtcCommand::Status);
    peer.send(RtcEvent::ConnectionLost {
        generation: 7,
        detail: "removed".into(),
    });
    assert!(matches!(
        attachment.poll().unwrap(),
        Response {
            id: 0,
            event: Event::Rtc(RtcEvent::ConnectionLost { generation: 7, .. }),
            ..
        }
    ));
    assert!(attachment.adapter.is_none() && attachment.pending.is_none());
    assert!(attachment.request(enable(6)).is_err());
    assert!(peer.take_request().is_none());
}

#[test]
fn local_transport_refusal_retires_attachment_and_releases_admission() {
    let _lock = crate::rtc_adapter::WORKER_TEST.lock().unwrap();
    let (mut attachment, _, _, _) = fake_attachment();
    let (adapter, peer) = RtcAdapter::test_peer(7);
    attachment.adapter = Some(adapter);
    drop(peer);
    fresh(&mut attachment);
    assert!(attachment.request(browser(1, RtcCommand::Status)).is_err());
    assert!(attachment.adapter.is_none() && attachment.pending.is_none());
    assert!(!attachment.control.busy.load(Ordering::Acquire));
    assert!(matches!(
        attachment.model.snapshot_ref().last.as_ref(),
        Some(RtcLastOutcome::Rejected {
            accepted: false,
            ..
        })
    ));
}

#[test]
fn full_lifecycle_still_requires_enablement_fresh_status_and_native_state() {
    let _lock = crate::rtc_adapter::WORKER_TEST.lock().unwrap();
    let (mut attachment, _, _, _) = fake_attachment();
    Arc::get_mut(&mut attachment.control).unwrap().profile = rtc_bridge::Profile::Full;
    assert!(
        attachment
            .validate_command(&RtcCommand::SessionStop)
            .is_err()
    );
    fresh(&mut attachment);
    assert!(
        attachment
            .validate_command(&RtcCommand::SessionStop)
            .is_err()
    );
    attachment.enabled = true;
    assert!(
        attachment
            .validate_command(&RtcCommand::SessionStop)
            .is_ok()
    );
    assert!(
        attachment
            .validate_command(&RtcCommand::SessionStart)
            .is_err()
    );
    assert!(attachment.validate_command(&RtcCommand::Reset).is_err());
    assert!(
        attachment
            .validate_command(&RtcCommand::StartGroup {
                group: "undeclared".into()
            })
            .is_err()
    );
    Arc::get_mut(&mut attachment.control).unwrap().profile = rtc_bridge::Profile::Restricted;
    assert!(
        attachment
            .validate_command(&RtcCommand::SessionStop)
            .is_err()
    );
}

#[test]
fn prepared_parameter_only_crosses_the_bridge_after_admission_and_consumes_its_token() {
    use crate::management::{
        PreparedRegistry,
        tests::{command, document, insert},
    };
    let _lock = crate::rtc_adapter::WORKER_TEST.lock().unwrap();
    let (mut attachment, _, _, _) = fake_attachment();
    let (adapter, peer) = RtcAdapter::test_peer(7);
    attachment.adapter = Some(adapter);
    let registry = Arc::new(PreparedRegistry::new());
    let doc = document();
    let binding = doc.parameters()[0].clone();
    let selected = attachment.selected.as_mut().unwrap();
    selected.record.label = "configured".into();
    registry
        .update(7, selected, &doc, &BTreeMap::from([("graph".into(), 50)]))
        .unwrap();
    let fence = registry.capability(7).unwrap().0;
    let token = insert(&registry, &fence, binding.clone());
    let control = Arc::get_mut(&mut attachment.control).unwrap();
    control.registry = Some(Arc::clone(&registry));
    control.document = doc;
    let request = |id, command| {
        let mut envelope = browser(id, command);
        let Action::Command(request) = envelope.action else {
            unreachable!()
        };
        envelope.action = Action::PreparedParameter { request, token };
        envelope
    };
    let parameter = command(&binding);
    fresh(&mut attachment);
    attachment.graph.nodes.push(NodeSnapshot {
        id: 33,
        object_serial: Some(51),
        name: "graph".into(),
        ..Default::default()
    });
    assert!(
        attachment
            .request(request(1, parameter.clone()))
            .unwrap_err()
            .contains("full profile")
    );
    Arc::get_mut(&mut attachment.control).unwrap().profile = rtc_bridge::Profile::Full;
    assert!(
        attachment
            .request(request(2, parameter.clone()))
            .unwrap_err()
            .contains("read-only")
    );
    attachment.enabled = true;
    assert!(
        attachment
            .request(request(3, RtcCommand::Status))
            .unwrap_err()
            .contains("requires parameter")
    );
    assert!(attachment.request(request(4, parameter.clone())).is_err());
    attachment.graph.nodes[0].object_serial = Some(50);
    assert!(peer.take_request().is_none());
    let (expected, lease) = registry.resolve(token, &fence, 50, &parameter).unwrap();
    assert_ne!(expected, parameter);
    attachment.request(request(5, parameter.clone())).unwrap();
    assert_eq!(peer.take_request().unwrap().command, expected);
    assert!(registry.resolve(token, &fence, 50, &parameter).is_err());
    assert!(
        attachment
            .request(request(6, parameter))
            .unwrap_err()
            .contains("pending")
    );
    assert!(peer.take_request().is_none());
    assert!(lease.path().exists());
}

#[test]
fn full_loop_intent_never_rebinds_to_replacement_graph_serial() {
    let _lock = crate::rtc_adapter::WORKER_TEST.lock().unwrap();
    let (mut attachment, _, _, commands) = fake_attachment();
    let control = Arc::get_mut(&mut attachment.control).unwrap();
    control.profile = rtc_bridge::Profile::Full;
    control.document = parse_and_validate("schema_version: 11\nsession: {label: configured, graphs: [graph], correction_loops: [{id: correction, title: Correction, graph: graph, property: 'controller:closed'}]}\nview: []\n", ConfigLimits::DEFAULT).unwrap();
    fresh(&mut attachment);
    attachment.enabled = true;
    attachment.graph.nodes.push(NodeSnapshot {
        id: 33,
        object_serial: Some(51),
        name: "graph".into(),
        ..Default::default()
    });
    attachment.properties_graphs.insert(
        "graph".into(),
        NodeIdentity::with_object_serial(ConnectionGeneration(44), 33, Some(50)),
    );
    let mut request = browser(
        1,
        RtcCommand::PropertiesSet {
            guard: None,
            graph: "graph".into(),
            values: [("controller:closed".into(), RtcScalar::Bool(false))].into(),
        },
    );
    let Action::Command(native) = request.action else {
        unreachable!()
    };
    request.action = Action::Loop {
        request: native,
        loop_id: "correction".into(),
        graph_serial: 50,
        intent: rtc_bridge::LoopIntent::Set(false),
    };
    assert!(
        attachment
            .request(request)
            .unwrap_err()
            .contains("graph changed")
    );
    assert_eq!(commands.load(Ordering::Acquire), 0);
    attachment.update_graph(&attachment.graph.clone());
    assert!(!attachment.properties_graphs.contains_key("graph"));
}

#[test]
fn full_loop_controls_require_a_read_on_the_current_graph_identity() {
    let _lock = crate::rtc_adapter::WORKER_TEST.lock().unwrap();
    for (generation, object_id, serial) in [(44, 33, 51), (45, 33, 50), (44, 34, 50)] {
        let (mut attachment, _, _, _) = fake_attachment();
        let control = Arc::get_mut(&mut attachment.control).unwrap();
        control.profile = rtc_bridge::Profile::Full;
        control.document = parse_and_validate(
            "schema_version: 11\nsession: {label: configured, graphs: [graph], correction_loops: [{id: correction, title: Correction, graph: graph, property: 'controller:closed'}]}\nview: []\n",
            ConfigLimits::DEFAULT,
        ).unwrap();
        fresh(&mut attachment);
        attachment.enabled = true;
        attachment.graph.nodes.push(NodeSnapshot {
            id: 33,
            object_serial: Some(50),
            name: "graph".into(),
            ..Default::default()
        });
        let queue_read = |attachment: &mut Attachment, browser_id, closed| {
            // This adapter admits one request and lets the fixture queue its native reply.
            let mut adapter = RtcAdapter::pending_test_adapter(7);
            adapter.join_on_drop();
            attachment.adapter = Some(adapter);
            attachment
                .request(browser(
                    browser_id,
                    RtcCommand::Properties {
                        graph: "graph".into(),
                    },
                ))
                .unwrap();
            let pending = attachment.model.snapshot().pending.unwrap();
            attachment
                .adapter
                .as_mut()
                .unwrap()
                .queue_test_event(RtcEvent::Reply {
                    generation: pending.generation,
                    reply: RtcReply {
                        accepted: Some(true),
                        id: pending.id,
                        session_id: pending.session_id,
                        state: Some(RtcState::Running),
                        response: Ok((
                            RtcOutcome::Observed,
                            RtcResult::Properties {
                                graph: "graph".into(),
                                values: [("controller:closed".into(), RtcScalar::Bool(closed))]
                                    .into(),
                            },
                        )),
                    },
                });
        };
        let poll_choices = |attachment: &mut Attachment, browser_id| {
            let reply = attachment.poll().unwrap();
            assert_eq!(reply.id, browser_id);
            assert!(matches!(reply.event, Event::Rtc(RtcEvent::Reply { .. })));
            let Event::Loops(controls) = attachment.poll().unwrap().event else {
                panic!("loop controls were not published");
            };
            assert_eq!(controls.len(), 1);
            controls.into_iter().next().unwrap().choices
        };

        queue_read(&mut attachment, 1, true);
        let mut replacement = attachment.graph.clone();
        replacement.generation = generation;
        replacement.nodes[0].id = object_id;
        replacement.nodes[0].object_serial = Some(serial);
        attachment.update_graph(&replacement);
        assert!(poll_choices(&mut attachment, 1).is_empty());
        assert!(!attachment.properties_graphs.contains_key("graph"));

        queue_read(&mut attachment, 2, false);
        let choices = poll_choices(&mut attachment, 2);
        assert_eq!(choices.len(), 1);
        assert_eq!(choices[0].intent, LoopIntent::Set(true));
        assert_eq!(choices[0].graph_serial, Some(serial));

        let (adapter, peer) = RtcAdapter::test_peer(7);
        attachment.adapter = Some(adapter);
        let intent = |id, value| {
            let mut envelope = browser(
                id,
                RtcCommand::PropertiesSet {
                    guard: None,
                    graph: "graph".into(),
                    values: [("controller:closed".into(), RtcScalar::Bool(value))].into(),
                },
            );
            let Action::Command(request) = envelope.action else {
                unreachable!()
            };
            envelope.action = Action::Loop {
                request,
                loop_id: "correction".into(),
                graph_serial: serial,
                intent: choices[0].intent.clone(),
            };
            envelope
        };
        assert!(
            attachment
                .request(intent(3, false))
                .unwrap_err()
                .contains("command changed")
        );
        assert!(peer.take_request().is_none());
        attachment.request(intent(4, true)).unwrap();
        assert!(matches!(peer.take_request().unwrap().command,
            RtcCommand::PropertiesSet { graph, values, .. }
            if graph=="graph" && values.get("controller:closed")==Some(&RtcScalar::Bool(true))));
        assert!(peer.take_request().is_none());
    }
}

#[test]
fn profiles_and_selected_contexts_share_the_bridge_worker_budget() {
    let directory = tempfile::tempdir().unwrap();
    let remote = directory.path().join("core").to_string_lossy().into_owned();
    let workers = WorkerBudget::new(MAX_RTC_CLIENTS);
    let restricted = Control::with_profile(
        remote.clone(),
        configured(),
        rtc_bridge::Profile::Restricted,
        Arc::clone(&workers),
    )
    .unwrap();
    let full = Control::with_profile(
        remote.clone(),
        configured(),
        rtc_bridge::Profile::Full,
        Arc::clone(&workers),
    )
    .unwrap();
    assert!(Arc::ptr_eq(&restricted.workers, &full.workers));
    let selected = Control::with_registry_selected(
        remote.clone(),
        configured(),
        Arc::new(crate::management::PreparedRegistry::new()),
        RtcSessionRecord {
            label: "configured".into(),
            session_id: "selected".into(),
            owner_pid: 123,
            incarnation: 1,
            remote: remote.clone(),
            node_name: "session".into(),
        },
        Arc::clone(&workers),
    )
    .unwrap();
    assert!(Arc::ptr_eq(&selected.workers, &full.workers));
}

#[test]
fn initial_status_waits_for_a_peer_without_enabling_or_replaying() {
    let _lock = crate::rtc_adapter::WORKER_TEST.lock().unwrap();
    let (mut attachment, arrival, release, commands) = fake_attachment();
    let occupied = OperationPermit::reserve(Arc::clone(&attachment.control.busy)).unwrap();
    assert!(!attachment.model.snapshot().fresh_status);
    let admitted = attachment.request(browser(1, RtcCommand::Status));
    assert!(
        admitted.is_ok(),
        "initial Status must wait before native send: {admitted:?}"
    );
    assert!(arrival.recv_timeout(Duration::from_millis(40)).is_err());
    assert_eq!(commands.load(Ordering::Acquire), 0);
    assert!(attachment.pending.is_some());
    assert!(!attachment.enabled);
    drop(occupied);
    arrival.recv_timeout(Duration::from_secs(2)).unwrap();
    assert_eq!(commands.load(Ordering::Acquire), 1);
    release.send(()).unwrap();
    let end = Instant::now() + Duration::from_secs(2);
    loop {
        if let Some(response) = attachment.poll() {
            assert!(matches!(
                response.event,
                Event::Rtc(RtcEvent::Unknown { .. })
            ));
            break;
        }
        assert!(Instant::now() < end);
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(!attachment.enabled);
    assert_eq!(
        commands.load(Ordering::Acquire),
        1,
        "unknown read must not be replayed"
    );
}
