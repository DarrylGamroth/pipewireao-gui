use super::*;

fn native(command: RtcCommand) -> RtcRequest {
    RtcRequest {
        id: "request".into(),
        generation: u64::MAX,
        session_id: Some("session".into()),
        command,
    }
}
fn wire(action: Action) -> Request {
    Request {
        generation: u64::MAX,
        id: (i64::MAX as u64) + 1,
        action,
    }
}
fn reply_result(result: RtcResult) -> Response {
    Response {
        generation: u64::MAX,
        id: u64::MAX,
        event: Event::Rtc(RtcEvent::Reply {
            generation: u64::MAX,
            reply: RtcReply {
                accepted: Some(true),
                id: "request".into(),
                session_id: Some("session".into()),
                state: Some(RtcState::Running),
                response: Ok((RtcOutcome::Observed, result)),
            },
        }),
    }
}
fn roundtrip(request: Request) {
    assert_eq!(
        decode_request(&encode_request(&request).unwrap()).unwrap(),
        request
    );
}
fn response_roundtrip(response: Response) {
    assert_eq!(
        decode_response(&encode_response(&response).unwrap()).unwrap(),
        response
    );
}
fn parameters() -> RtcCommand {
    RtcCommand::Parameter {
        graph: "g".into(),
        parameter: "offset".into(),
        element_type: "float32".into(),
        dimensions: vec![2],
        schema: "schema".into(),
        path: String::new(),
    }
}
fn dm(values: Vec<f32>) -> Request {
    wire(Action::DmOffset {
        settings: None,
        request: native(parameters()),
        view_id: "mirror".into(),
        source: NodeIdentity::with_object_serial(
            ConnectionGeneration(u64::MAX),
            u64::MAX,
            Some(u64::MAX),
        ),
        values,
    })
}
#[test]
fn dm_peer_settings_roundtrip_is_bound_to_offset_source_and_session() {
    let mut r = dm(vec![0.01, 0.02]);
    if let Action::DmOffset { settings, .. } = &mut r.action {
        let json = r#"{"session":"session","serial":18446744073709551615,"binding":"test","manual":[0.01,0.02],"coefficients":[],"fourier":[]}"#;
        *settings = Some(Box::new(
            crate::dm_control::ShapeSettings::decode(json).unwrap(),
        ));
    }
    roundtrip(r.clone());
    if let Action::DmOffset { source, .. } = &mut r.action {
        source.object_serial = Some(10);
    }
    assert!(encode_request(&r).is_err());
}
#[test]
fn request_widths_commands_and_identity_roundtrip() {
    let values = BTreeMap::from([
        ("bool".into(), RtcScalar::Bool(true)),
        ("int".into(), RtcScalar::Int(i32::MIN)),
        ("long".into(), RtcScalar::Long(i64::MIN)),
        ("float".into(), RtcScalar::Float(f32::MAX)),
        ("double".into(), RtcScalar::Double(f64::MAX)),
        ("id".into(), RtcScalar::Id(u32::MAX)),
        ("string".into(), RtcScalar::String("µ".into())),
    ]);
    for command in [
        RtcCommand::Status,
        RtcCommand::Groups,
        RtcCommand::Properties { graph: "g".into() },
        RtcCommand::PropertyGeneration {
            graph: "g".into(),
            node: "n".into(),
        },
        RtcCommand::ParameterGeneration {
            graph: "g".into(),
            node: "n".into(),
        },
        RtcCommand::PropertiesSet {
            guard: None,
            graph: "g".into(),
            values: values.clone(),
        },
    ] {
        roundtrip(wire(Action::Command(native(command))));
    }
    roundtrip(wire(Action::Enable(true)));
    roundtrip(dm(vec![-f32::MAX, 0., f32::MAX]));
    response_roundtrip(reply_result(RtcResult::Properties {
        graph: "g".into(),
        values,
    }));
}
#[test]
fn results_outcomes_and_optional_generations_roundtrip() {
    let g = RtcGeneration {
        requested: u64::MAX,
        active: Some((i64::MAX as u64) + 1),
    };
    let results = vec![
        RtcResult::Status {
            lifecycle_state: RtcState::Fault,
            running: false,
            owned_nodes: u64::MAX,
            owned_links: u64::MAX,
            discarded_buffers: u64::MAX,
        },
        RtcResult::Groups(BTreeMap::from([
            ("a".into(), RtcGroupState::Stopped),
            ("b".into(), RtcGroupState::Running),
        ])),
        RtcResult::PropertyGeneration {
            graph: "g".into(),
            node: "n".into(),
            generation: g,
        },
        RtcResult::ParameterGeneration {
            graph: "g".into(),
            node: "n".into(),
            generation: RtcGeneration {
                requested: 0,
                active: None,
            },
        },
        RtcResult::PropertiesSet {
            graph: "g".into(),
            generations: BTreeMap::from([("a".into(), Some(g)), ("b".into(), None)]),
            active_adoption_observed: false,
        },
        RtcResult::Parameter {
            graph: "g".into(),
            parameter: "p".into(),
            generation: Some(g),
            active_adoption_observed: true,
        },
        RtcResult::Parameter {
            graph: "g".into(),
            parameter: "p".into(),
            generation: None,
            active_adoption_observed: false,
        },
    ];
    for result in results {
        for outcome in [
            RtcOutcome::Observed,
            RtcOutcome::Requested,
            RtcOutcome::Completed,
            RtcOutcome::Submitted,
            RtcOutcome::Active,
        ] {
            let mut r = reply_result(result.clone());
            if let Event::Rtc(RtcEvent::Reply { reply, .. }) = &mut r.event {
                reply.response = Ok((outcome, result.clone()));
            }
            response_roundtrip(r);
        }
    }
}
#[test]
fn selected_and_known_unknown_rejected_lost_events_preserve_fields() {
    for lifecycle in [
        RtcSessionLifecycle::Offline,
        RtcSessionLifecycle::Configuring,
        RtcSessionLifecycle::SessionReady,
        RtcSessionLifecycle::Running,
        RtcSessionLifecycle::Fault,
    ] {
        response_roundtrip(Response {
            generation: u64::MAX,
            id: 0,
            event: Event::Selected(RtcSelectedSession {
                record: RtcSessionRecord {
                    label: "label".into(),
                    session_id: "uuid".into(),
                    owner_pid: u32::MAX,
                    incarnation: i64::MIN,
                    remote: "remote".into(),
                    node_name: "name".into(),
                },
                global_id: u32::MAX,
                object_serial: u64::MAX,
                query_token: i64::MAX,
                lifecycle,
            }),
        });
    }
    for accepted in [None, Some(false), Some(true)] {
        response_roundtrip(Response {
            generation: u64::MAX,
            id: 1,
            event: Event::Rtc(RtcEvent::Reply {
                generation: u64::MAX,
                reply: RtcReply {
                    accepted,
                    id: "id".into(),
                    session_id: None,
                    state: None,
                    response: Err(RtcRejection {
                        field: "admission".into(),
                        message: "denied".into(),
                    }),
                },
            }),
        });
    }
    for event in [
        RtcEvent::Unknown {
            generation: u64::MAX,
            id: "id".into(),
            detail: "unknown".into(),
        },
        RtcEvent::NotSent {
            generation: u64::MAX,
            id: "id".into(),
            detail: "not sent".into(),
        },
        RtcEvent::ConnectionLost {
            generation: u64::MAX,
            detail: "lost".into(),
        },
    ] {
        response_roundtrip(Response {
            generation: u64::MAX,
            id: 1,
            event: Event::Rtc(event),
        });
    }
    response_roundtrip(Response {
        generation: 1,
        id: 1,
        event: Event::Rejected("denied".into()),
    });
    response_roundtrip(Response {
        generation: 1,
        id: 1,
        event: Event::Enabled(false),
    });
}
#[test]
fn lifecycle_and_arbitrary_paths_are_denied() {
    for command in [
        RtcCommand::SessionStart,
        RtcCommand::SessionStop,
        RtcCommand::Reset,
        RtcCommand::StartGroup { group: "g".into() },
        RtcCommand::StopGroup { group: "g".into() },
        parameters(),
    ] {
        assert!(encode_request(&wire(Action::Command(native(command)))).is_err());
    }
    let mut r = dm(vec![1.]);
    if let Action::DmOffset { request, .. } = &mut r.action
        && let RtcCommand::Parameter { path, .. } = &mut request.command
    {
        *path = "/tmp/client-path".into();
    }
    assert!(encode_request(&r).is_err());
    let mut raw = Fields::new(bridge_pod::decode(&encode_request(&dm(vec![1.])).unwrap()).unwrap())
        .unwrap()
        .0
        .collect::<Vec<_>>();
    if let Value::Struct(req) = &mut raw[3]
        && let Value::Struct(cmd) = &mut req[3]
    {
        cmd[6] = t("/tmp/untrusted");
    }
    assert!(decode_request(&bridge_pod::encode(&s(raw)).unwrap()).is_err());
    for result in [
        RtcResult::Session {
            state: RtcState::Running,
        },
        RtcResult::Group {
            group: "g".into(),
            requested: RtcGroupState::Running,
            observed: None,
        },
    ] {
        assert!(encode_response(&reply_result(result)).is_err());
    }
}
#[test]
fn malformed_missing_extra_fields_and_duplicate_maps_fail() {
    let valid = encode_request(&wire(Action::Enable(true))).unwrap();
    for end in 0..valid.len() {
        assert!(decode_request(&valid[..end]).is_err());
    }
    let mut trailing = valid.clone();
    trailing.extend_from_slice(&[0; 8]);
    assert!(decode_request(&trailing).is_err());
    for value in [
        s(vec![u(1), u(2), tag(999)]),
        s(vec![u(1), u(2), tag(1), Value::Bool(true), tag(1)]),
        s(vec![u(1), u(2), tag(1), Value::Int(1)]),
    ] {
        assert!(decode_request(&bridge_pod::encode(&value).unwrap()).is_err());
    }
    let req = s(vec![
        t("id"),
        u(1),
        Value::None,
        s(vec![
            tag(6),
            t("g"),
            s(vec![
                s(vec![t("duplicate"), Value::Int(1)]),
                s(vec![t("duplicate"), Value::Int(2)]),
            ]),
        ]),
    ]);
    assert!(
        decode_request(&bridge_pod::encode(&s(vec![u(1), u(2), tag(2), req])).unwrap()).is_err()
    );
    assert!(decode_response(&vec![0; MAX_MESSAGE + 1]).is_err());
}
#[test]
fn bounds_and_nonfinite_values_are_enforced() {
    roundtrip(dm(vec![0.; MAX_VALUES]));
    assert!(encode_request(&dm(vec![0.; MAX_VALUES + 1])).is_err());
    for value in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        assert!(encode_request(&dm(vec![value])).is_err());
    }
    for scalar in [RtcScalar::Float(f32::NAN), RtcScalar::Double(f64::INFINITY)] {
        assert!(
            encode_request(&wire(Action::Command(native(RtcCommand::PropertiesSet {
                guard: None,
                graph: "g".into(),
                values: BTreeMap::from([("key".into(), scalar)])
            }))))
            .is_err()
        );
    }
    for length in [MAX_TEXT, MAX_TEXT + 1] {
        let r = wire(Action::Command(native(RtcCommand::Properties {
            graph: "x".repeat(length),
        })));
        assert_eq!(encode_request(&r).is_ok(), length == MAX_TEXT);
    }
    assert!(
        encode_request(&wire(Action::Command(native(RtcCommand::Properties {
            graph: "a\0b".into()
        }))))
        .is_err()
    );
    for count in [MAX_MAP, MAX_MAP + 1] {
        let values = (0..count)
            .map(|i| (i.to_string(), RtcScalar::Bool(true)))
            .collect();
        assert_eq!(
            encode_request(&wire(Action::Command(native(RtcCommand::PropertiesSet {
                guard: None,
                graph: "g".into(),
                values
            }))))
            .is_ok(),
            count == MAX_MAP
        );
    }
}

#[test]
fn observed_properties_preserve_nonfinite_values() {
    let nan_f32 = 0x7fc0_1234;
    let nan_f64 = 0x7ff8_0000_0000_5678;
    let response = reply_result(RtcResult::Properties {
        graph: "g".into(),
        values: BTreeMap::from([
            (
                "tweeter:fraction".into(),
                RtcScalar::Float(f32::from_bits(nan_f32)),
            ),
            (
                "woofer:fraction".into(),
                RtcScalar::Double(f64::from_bits(nan_f64)),
            ),
            ("limit".into(), RtcScalar::Double(f64::INFINITY)),
            ("gain".into(), RtcScalar::Float(0.25)),
        ]),
    });
    for profile in [Profile::Restricted, Profile::Full] {
        let bytes = encode_response_for(profile, &response).unwrap();
        let Event::Rtc(RtcEvent::Reply { reply, .. }) =
            decode_response_for(profile, &bytes).unwrap().event
        else {
            panic!("expected a Properties reply");
        };
        let Ok((RtcOutcome::Observed, RtcResult::Properties { graph, values })) = reply.response
        else {
            panic!("expected observed properties");
        };
        assert_eq!(graph, "g");
        assert_eq!(values.len(), 4);
        assert!(
            matches!(values["tweeter:fraction"], RtcScalar::Float(v) if v.to_bits() == nan_f32)
        );
        assert!(
            matches!(values["woofer:fraction"], RtcScalar::Double(v) if v.to_bits() == nan_f64)
        );
        assert_eq!(values["limit"], RtcScalar::Double(f64::INFINITY));
        assert_eq!(values["gain"], RtcScalar::Float(0.25));
    }
}
#[test]
fn rejected_acceptance_cannot_carry_success() {
    let mut r = reply_result(RtcResult::Groups(BTreeMap::new()));
    if let Event::Rtc(RtcEvent::Reply { reply, .. }) = &mut r.event {
        reply.accepted = Some(false);
    }
    assert!(encode_response(&r).is_err());
}

#[test]
fn raw_control_strings_cannot_hide_suffixes_after_nul() {
    // The observation POD decoder intentionally preserves native C-string
    // semantics. Control strings instead reject bytes following an early NUL.
    let mut bytes = bridge_pod::encode(&s(vec![u(1), u(1), tag(4), t("abcdef")])).unwrap();
    let offset = bytes.windows(7).position(|v| v == b"abcdef\0").unwrap();
    bytes[offset + 2] = 0;
    assert!(decode_response(&bytes).is_err());
}

#[test]
fn full_lifecycle_requests_and_results_cannot_enter_restricted_profile() {
    assert_eq!(Profile::default().protocol(), "pipewireao-rtc-bridge.v1");
    assert_eq!(Profile::Full.protocol(), "pipewireao-rtc-bridge.full.v1");
    for command in [
        RtcCommand::SessionStart,
        RtcCommand::SessionStop,
        RtcCommand::Reset,
        RtcCommand::StartGroup {
            group: "process".into(),
        },
        RtcCommand::StopGroup {
            group: "process".into(),
        },
    ] {
        let request = wire(Action::Command(native(command)));
        assert!(encode_request(&request).is_err());
        let bytes = encode_request_for(Profile::Full, &request).unwrap();
        assert_eq!(decode_request_for(Profile::Full, &bytes).unwrap(), request);
        assert!(decode_request(&bytes).is_err());
    }
    for result in [
        RtcResult::Session {
            state: RtcState::Running,
        },
        RtcResult::Group {
            group: "process".into(),
            requested: RtcGroupState::Running,
            observed: Some(RtcGroupState::Stopped),
        },
    ] {
        let response = reply_result(result);
        assert!(encode_response(&response).is_err());
        let bytes = encode_response_for(Profile::Full, &response).unwrap();
        assert_eq!(
            decode_response_for(Profile::Full, &bytes).unwrap(),
            response
        );
        assert!(decode_response(&bytes).is_err());
    }
}

#[test]
fn full_loop_intents_preserve_proofs_and_do_not_expand_restricted_profile() {
    let command = RtcCommand::PropertiesSet {
        guard: None,
        graph: "rtc".into(),
        values: [("controller:closed".into(), RtcScalar::Bool(false))].into(),
    };
    let intent = LoopIntent::Reconcile {
        owner: i64::MAX,
        token: 7,
        native: u64::MAX,
        recovery: 8,
        controller: 9,
    };
    for proof in [
        intent.clone(),
        LoopIntent::Set(false),
        LoopIntent::Restore {
            owner: i64::MAX,
            token: 8,
        },
        LoopIntent::Release {
            owner: i64::MAX,
            token: 9,
        },
    ] {
        let request = wire(Action::Loop {
            request: native(command.clone()),
            loop_id: "correction".into(),
            graph_serial: u64::MAX,
            intent: proof,
        });
        assert!(encode_request(&request).is_err());
        let bytes = encode_request_for(Profile::Full, &request).unwrap();
        assert_eq!(decode_request_for(Profile::Full, &bytes).unwrap(), request);
        assert!(decode_request(&bytes).is_err());
    }
    let response = Response {
        generation: 7,
        id: 0,
        event: Event::Loops(vec![LoopControl {
            id: "correction".into(),
            detail: "Waiting for reference".into(),
            choices: vec![LoopChoice {
                label: "Reconcile".into(),
                intent,
                command,
                graph_serial: Some(u64::MAX),
            }],
        }]),
    };
    let bytes = encode_response_for(Profile::Full, &response).unwrap();
    assert_eq!(
        decode_response_for(Profile::Full, &bytes).unwrap(),
        response
    );
    assert!(decode_response(&bytes).is_err());
}

#[test]
fn malformed_and_oversized_loop_controls_cannot_become_operator_choices() {
    let control = LoopControl {
        id: "correction".into(),
        detail: String::new(),
        choices: vec![],
    };
    let limit = vec![control.clone(); 64];
    assert_eq!(read_loops(loops(&limit).unwrap()).unwrap(), limit);
    assert!(loops(&vec![control; 65]).is_err());
    let bad_choice = |intent| {
        s(vec![
            t("Close"),
            intent,
            command(&RtcCommand::Status).unwrap(),
            Value::None,
        ])
    };
    let one_loop = |choices| s(vec![s(vec![t("correction"), t(""), choices])]);
    for invalid in [
        Value::None,
        s(vec![Value::None; 65]),
        one_loop(t("wrong type")),
        one_loop(s(vec![Value::None; 6])),
        one_loop(s(vec![bad_choice(s(vec![tag(99)]))])),
        one_loop(s(vec![bad_choice(s(vec![tag(1), u(1)]))])),
        one_loop(s(vec![bad_choice(s(vec![tag(4), u(5)]))])),
    ] {
        assert!(read_loops(invalid).is_err());
    }
}

#[test]
fn prepared_token_has_no_path_and_requires_full_profile() {
    let request = wire(Action::PreparedParameter {
        request: native(RtcCommand::Parameter {
            graph: "graph".into(),
            parameter: "node:matrix".into(),
            element_type: "F32_LE".into(),
            dimensions: vec![1],
            schema: "matrix/1".into(),
            path: String::new(),
        }),
        token: u64::MAX,
    });
    assert!(encode_request(&request).is_err());
    let bytes = encode_request_for(Profile::Full, &request).unwrap();
    assert_eq!(decode_request_for(Profile::Full, &bytes).unwrap(), request);
    assert!(decode_request(&bytes).is_err());
    let mut invalid = request;
    if let Action::PreparedParameter { request, .. } = &mut invalid.action
        && let RtcCommand::Parameter { path, .. } = &mut request.command
    {
        *path = "/host/path".into();
    }
    assert!(encode_request_for(Profile::Full, &invalid).is_err());
}

#[test]
fn management_capability_is_full_only_and_fenced_by_owning_rtc_generation() {
    let response = Response {
        generation: 7,
        id: 0,
        event: Event::ManagementContext {
            fence: crate::simulator_settings::SessionFence {
                generation: 7,
                session_id: "owner".into(),
            },
            capability: "01".repeat(24),
        },
    };
    assert!(encode_response(&response).is_err());
    let bytes = encode_response_for(Profile::Full, &response).unwrap();
    assert_eq!(
        decode_response_for(Profile::Full, &bytes).unwrap(),
        response
    );
    assert!(decode_response(&bytes).is_err());
    let mut stale = response;
    if let Event::ManagementContext { fence, .. } = &mut stale.event {
        fence.generation = 8;
    }
    assert!(encode_response_for(Profile::Full, &stale).is_err());
}

#[test]
fn guarded_close_bridge_rejects_excess_or_incomplete_proof() {
    let mut proof = RecoveryClose {
        owner_instance: 17,
        request_token: 7,
        recovery_generation: 3,
        release_generation: 5,
        controllers: (1..=16).map(|id| (format!("loop{id}"), i64::MAX)).collect(),
    };
    assert_eq!(*read_close_proof(close_proof(&proof)).unwrap(), proof);
    proof.controllers.push(("extra".into(), 0));
    assert!(read_close_proof(close_proof(&proof)).is_err());
    proof.controllers.truncate(1);
    proof.release_generation = 0;
    assert!(read_close_proof(close_proof(&proof)).is_err());
}
