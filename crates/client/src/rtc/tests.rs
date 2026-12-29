use super::*;

#[test]
fn fresh_direct_session_status_establishes_exact_identity_and_lifecycle() {
    let mut model = RtcModel::new();
    let generation = model.connect();
    let request = model.request(RtcCommand::Status).unwrap();
    model.apply(RtcEvent::Reply {
        generation,
        reply: RtcReply {
            accepted: Some(true),
            id: request.id,
            session_id: Some("native-session".into()),
            state: Some(RtcState::Configuring),
            response: Ok((
                RtcOutcome::Observed,
                RtcResult::Status {
                    lifecycle_state: RtcState::Configuring,
                    running: false,
                    owned_nodes: 0,
                    owned_links: 0,
                    discarded_buffers: 0,
                },
            )),
        },
    });
    let snapshot = model.snapshot();
    assert!(snapshot.connected && snapshot.fresh_status);
    assert_eq!(snapshot.session_id.as_deref(), Some("native-session"));
    assert_eq!(snapshot.state, Some(RtcState::Configuring));
    assert_eq!(snapshot.session_status(), "Configuring");
    assert_eq!(snapshot.session_rows().len(), 4);
    let mut stale = snapshot.clone();
    stale.fresh_status = false;
    assert_eq!(stale.session_status(), "Status stale · Refresh required");
    assert_eq!(
        stale.session_rows(),
        [("Session", "native-session".to_owned())]
    );
    stale.connected = false;
    assert_eq!(stale.session_status(), "Disconnected");
    assert_eq!(stale.session_rows().len(), 1);
    assert!(model.request(RtcCommand::SessionStart).is_ok());
}

#[test]
fn request_outcome_uses_exact_request_and_falls_back_to_history() {
    let mut model = RtcModel::new();
    let generation = model.connect();
    let retained = model.request(RtcCommand::Status).unwrap();
    model.apply(status(retained.id.clone(), generation, "runner"));
    let latest = model.request_observation(RtcCommand::Status).unwrap();
    model.apply(status(latest.id.clone(), generation, "runner"));

    let snapshot = model.snapshot_ref();
    assert_eq!(snapshot.request_outcome(&retained), snapshot.history.last());
    assert_eq!(snapshot.request_outcome(&latest), snapshot.last.as_ref());
    for different in [
        RtcRequest {
            generation: generation + 1,
            ..latest.clone()
        },
        RtcRequest {
            session_id: Some("another".into()),
            ..latest.clone()
        },
        RtcRequest {
            command: RtcCommand::Groups,
            ..latest.clone()
        },
        RtcRequest {
            id: "another".into(),
            ..latest
        },
    ] {
        assert!(snapshot.request_outcome(&different).is_none());
    }
}

#[test]
fn native_rejection_preserves_observations_and_failed_mutation_requires_refresh() {
    let mut model = RtcModel::new();
    let generation = model.connect();
    let query = model.request(RtcCommand::Status).unwrap();
    model.apply(status(query.id, generation, "runner"));
    let before = model.snapshot();
    let rejected = model.request(RtcCommand::SessionStart).unwrap();
    model.apply(RtcEvent::Reply {
        generation,
        reply: RtcReply {
            accepted: Some(false),
            id: rejected.id,
            session_id: None,
            state: None,
            response: Err(RtcRejection {
                field: "admission".into(),
                message: "no effects".into(),
            }),
        },
    });
    assert_eq!(model.snapshot().state, before.state);
    assert_eq!(model.snapshot().status, before.status);
    assert_eq!(model.snapshot().session_id, before.session_id);
    assert!(model.snapshot().fresh_status);
    let start = model.request(RtcCommand::SessionStart).unwrap();
    model.apply(RtcEvent::Reply {
        generation,
        reply: RtcReply {
            accepted: Some(true),
            id: start.id,
            session_id: Some("runner".into()),
            state: Some(RtcState::Running),
            response: Err(RtcRejection {
                field: "Source.state".into(),
                message: "resume rejected".into(),
            }),
        },
    });
    assert_eq!(model.snapshot().state, Some(RtcState::Running));
    assert!(!model.snapshot().fresh_status);
    assert_eq!(model.snapshot().session_id.as_deref(), Some("runner"));
    assert!(model.request(RtcCommand::SessionStop).is_err());
    assert!(matches!(
        model.snapshot().last,
        Some(RtcLastOutcome::Rejected { accepted: true, .. })
    ));
    let query = model.request(RtcCommand::Status).unwrap();
    model.apply(status(query.id, generation, "runner"));
    assert!(model.snapshot().fresh_status);
    assert!(
        model
            .snapshot()
            .history
            .iter()
            .any(|last| matches!(last, RtcLastOutcome::Rejected { accepted: true, .. }))
    );
}

fn status(id: String, generation: u64, session: &str) -> RtcEvent {
    RtcEvent::Reply {
        generation,
        reply: RtcReply {
            accepted: None,
            id,
            session_id: Some(session.into()),
            state: Some(RtcState::Ready),
            response: Ok((
                RtcOutcome::Observed,
                RtcResult::Status {
                    lifecycle_state: RtcState::Ready,
                    running: false,
                    owned_nodes: 1,
                    owned_links: 0,
                    discarded_buffers: 0,
                },
            )),
        },
    }
}

#[test]
fn accepted_failure_without_inner_result_requires_fresh_status() {
    let mut model = RtcModel::new();
    let generation = model.connect();
    let query = model.request(RtcCommand::Status).unwrap();
    model.apply(status(query.id, generation, "runner"));
    let start = model.request(RtcCommand::SessionStart).unwrap();
    model.apply(RtcEvent::Reply {
        generation,
        reply: RtcReply {
            accepted: Some(true),
            id: start.id,
            session_id: Some("runner".into()),
            state: Some(RtcState::Ready),
            response: Err(RtcRejection {
                field: "Source.state".into(),
                message: "pause failed before runner operation".into(),
            }),
        },
    });
    assert!(!model.snapshot().fresh_status);
    assert!(model.snapshot().status.is_none());
    assert!(model.request(RtcCommand::SessionStart).is_err());
    assert!(matches!(
        model.snapshot().last,
        Some(RtcLastOutcome::Rejected { accepted: true, .. })
    ));
    let query = model.request(RtcCommand::Status).unwrap();
    model.apply(status(query.id, generation, "runner"));
    assert!(model.request(RtcCommand::SessionStart).is_ok());
}

#[test]
fn mutations_require_status_and_detect_session_replacement() {
    let mut model = RtcModel::new();
    let generation = model.connect();
    assert!(model.request(RtcCommand::SessionStart).is_err());
    let request = model.request(RtcCommand::Status).unwrap();
    model.apply(status(request.id, generation, "first"));
    assert!(model.snapshot().fresh_status);
    let start = model.request(RtcCommand::SessionStart).unwrap();
    model.apply(RtcEvent::Reply {
        generation,
        reply: RtcReply {
            accepted: None,
            id: start.id,
            session_id: Some("second".into()),
            state: Some(RtcState::Ready),
            response: Err(RtcRejection {
                field: "source.state".into(),
                message: "rejected".into(),
            }),
        },
    });
    assert!(!model.snapshot().fresh_status);
    assert_eq!(model.snapshot().session_id.as_deref(), Some("second"));
    assert!(model.request(RtcCommand::SessionStart).is_err());
}

#[test]
fn pending_disconnect_and_old_reply_never_replay() {
    let mut model = RtcModel::new();
    let first = model.connect();
    let request = model.request(RtcCommand::Status).unwrap();
    model.disconnect();
    assert!(matches!(
        model.snapshot().last,
        Some(RtcLastOutcome::Unknown { .. })
    ));
    let second = model.connect();
    model.apply(status(request.id, first, "old"));
    assert!(!model.snapshot().fresh_status);
    assert_ne!(first, second);
}

#[test]
fn unknown_mutation_survives_later_status_and_missing_session_is_unknown() {
    let mut model = RtcModel::new();
    let generation = model.connect();
    let first = model.request(RtcCommand::Status).unwrap();
    model.apply(status(first.id, generation, "session"));
    let mutation = model.request(RtcCommand::SessionStart).unwrap();
    model.apply(RtcEvent::Unknown {
        generation,
        id: mutation.id.clone(),
        detail: "lost response".into(),
    });
    assert!(!model.snapshot().fresh_status);
    assert!(!model.snapshot().connected);
    assert!(model.request(RtcCommand::Status).is_err());
    let generation = model.connect(); // Explicit selection/reconnect, never an automatic retry.
    let refresh = model.request(RtcCommand::Status).unwrap();
    model.apply(status(refresh.id, generation, "session"));
    assert!(model.snapshot().fresh_status);
    assert!(model.snapshot().history.iter().any(|outcome| matches!(outcome, RtcLastOutcome::Unknown { request, .. } if request.id == mutation.id)));
    let next = model.request(RtcCommand::SessionStop).unwrap();
    model.apply(RtcEvent::Reply {
        generation,
        reply: RtcReply {
            accepted: None,
            id: next.id,
            session_id: None,
            state: None,
            response: Err(RtcRejection {
                field: "protocol.request".into(),
                message: "malformed".into(),
            }),
        },
    });
    assert!(matches!(
        model.snapshot().last,
        Some(RtcLastOutcome::Unknown { .. })
    ));
    assert!(!model.snapshot().fresh_status);
}

#[test]
fn parameter_receipt_replaces_or_clears_the_previous_node_generation() {
    for reported in [
        Some(RtcGeneration {
            requested: 3,
            active: Some(2),
        }),
        None,
    ] {
        let mut model = RtcModel::new();
        let generation = model.connect();
        let first = model.request(RtcCommand::Status).unwrap();
        model.apply(status(first.id, generation, "session"));
        let query = model
            .request(RtcCommand::ParameterGeneration {
                graph: "g".into(),
                node: "n".into(),
            })
            .unwrap();
        model.apply(RtcEvent::Reply {
            generation,
            reply: RtcReply {
                accepted: None,
                id: query.id,
                session_id: Some("session".into()),
                state: Some(RtcState::Ready),
                response: Ok((
                    RtcOutcome::Observed,
                    RtcResult::ParameterGeneration {
                        graph: "g".into(),
                        node: "n".into(),
                        generation: RtcGeneration {
                            requested: 2,
                            active: Some(2),
                        },
                    },
                )),
            },
        });
        assert_eq!(model.snapshot().parameter_generations.len(), 1);
        let mutation = model
            .request(RtcCommand::Parameter {
                graph: "g".into(),
                parameter: "n:p".into(),
                element_type: "F32_LE".into(),
                dimensions: vec![1],
                schema: "s".into(),
                path: "/tmp/p".into(),
            })
            .unwrap();
        assert_eq!(
            request_history::operation_label(&mutation.command),
            "Parameter update"
        );
        assert_eq!(
            request_history::command_target(&mutation.command),
            "g / n:p"
        );
        assert_eq!(
            request_history::request_values(&mutation.command),
            ["g / n:p", "F32_LE [1] · s", "/tmp/p"]
        );
        model.apply(RtcEvent::Reply {
            generation,
            reply: RtcReply {
                accepted: None,
                id: mutation.id,
                session_id: Some("session".into()),
                state: Some(RtcState::Ready),
                response: Ok((
                    RtcOutcome::Submitted,
                    RtcResult::Parameter {
                        graph: "g".into(),
                        parameter: "n:p".into(),
                        generation: reported,
                        active_adoption_observed: false,
                    },
                )),
            },
        });
        let generations = &model.snapshot_ref().parameter_generations;
        assert_eq!(generations.len(), usize::from(reported.is_some()));
        assert_eq!(
            generations.get(&("g".into(), "n".into())).copied(),
            reported
        );
    }
}

#[test]
fn group_admission_requires_new_status_even_after_a_positive_readback() {
    let mut model = RtcModel::new();
    let generation = model.connect();
    let request = model.request(RtcCommand::Status).unwrap();
    model.apply(status(request.id, generation, "session"));
    let reply = |id, result| RtcEvent::Reply {
        generation,
        reply: RtcReply {
            accepted: Some(true),
            id,
            session_id: Some("session".into()),
            state: Some(RtcState::Ready),
            response: Ok((RtcOutcome::Observed, result)),
        },
    };
    let query = model.request(RtcCommand::Groups).unwrap();
    model.apply(reply(
        query.id,
        RtcResult::Groups([("science".into(), RtcGroupState::Stopped)].into()),
    ));
    assert_eq!(
        model.snapshot_ref().groups.as_ref().unwrap()["science"],
        RtcGroupState::Stopped
    );
    let start = model
        .request(RtcCommand::StartGroup {
            group: "science".into(),
        })
        .unwrap();
    model.apply(reply(
        start.id,
        RtcResult::Group {
            group: "science".into(),
            requested: RtcGroupState::Running,
            observed: Some(RtcGroupState::Running),
        },
    ));
    let snapshot = model.snapshot_ref();
    assert!(!snapshot.fresh_status && snapshot.groups.is_none());
    assert!(matches!(
        &snapshot.last,
        Some(RtcLastOutcome::Accepted {
            result: RtcResult::Group {
                observed: Some(RtcGroupState::Running),
                ..
            },
            ..
        })
    ));
    assert!(
        model
            .request(RtcCommand::StopGroup {
                group: "science".into()
            })
            .is_err()
    );
}

#[test]
fn lifecycle_completion_requires_status_refresh() {
    let mut model = RtcModel::new();
    let generation = model.connect();
    let first = model.request(RtcCommand::Status).unwrap();
    model.apply(status(first.id, generation, "session"));
    let mutation = model.request(RtcCommand::SessionStart).unwrap();
    model.apply(RtcEvent::Reply {
        generation,
        reply: RtcReply {
            accepted: None,
            id: mutation.id,
            session_id: Some("session".into()),
            state: Some(RtcState::Running),
            response: Ok((
                RtcOutcome::Completed,
                RtcResult::Session {
                    state: RtcState::Running,
                },
            )),
        },
    });
    assert_eq!(model.snapshot().state, Some(RtcState::Running));
    assert!(model.snapshot().status.is_none());
    assert!(!model.snapshot().fresh_status);
    assert!(model.request(RtcCommand::SessionStop).is_err());
}

#[test]
fn pending_identity_and_query_cache_remain_bounded() {
    let mut model = RtcModel::new();
    let generation = model.connect();
    let pending = model.request(RtcCommand::Groups).unwrap();
    assert!(model.request(RtcCommand::Status).is_err());
    model.apply(RtcEvent::Reply {
        generation,
        reply: RtcReply {
            accepted: None,
            id: "wrong".into(),
            session_id: Some("s".into()),
            state: Some(RtcState::Ready),
            response: Ok((RtcOutcome::Observed, RtcResult::Groups(BTreeMap::new()))),
        },
    });
    assert_eq!(
        model.snapshot().pending.as_ref().map(|request| &request.id),
        Some(&pending.id)
    );
    model.apply(RtcEvent::Reply {
        generation,
        reply: RtcReply {
            accepted: None,
            id: pending.id,
            session_id: Some("s".into()),
            state: Some(RtcState::Ready),
            response: Ok((RtcOutcome::Observed, RtcResult::Groups(BTreeMap::new()))),
        },
    });
    for n in 0..25 {
        let graph = format!("g{n}");
        let query = model
            .request(RtcCommand::Properties {
                graph: graph.clone(),
            })
            .unwrap();
        model.apply(RtcEvent::Reply {
            generation,
            reply: RtcReply {
                accepted: None,
                id: query.id,
                session_id: Some("s".into()),
                state: Some(RtcState::Ready),
                response: Ok((
                    RtcOutcome::Observed,
                    RtcResult::Properties {
                        graph,
                        values: BTreeMap::new(),
                    },
                )),
            },
        });
    }
    let snapshot = model.snapshot();
    assert_eq!(snapshot.properties.len(), 16);
    assert_eq!(snapshot.history.len(), 8);
    assert!(snapshot.retired_outcomes > 0);
}

#[test]
fn idle_connection_loss_clears_status_without_fabricating_a_command_or_stopped_state() {
    let mut model = RtcModel::new();
    let generation = model.connect();
    let query = model.request(RtcCommand::Status).unwrap();
    model.apply(status(query.id, generation, "runner"));
    let last = model.snapshot().last;
    model.apply(RtcEvent::ConnectionLost {
        generation,
        detail: "owner removed".into(),
    });
    let snapshot = model.snapshot();
    assert!(!snapshot.connected && !snapshot.fresh_status);
    assert!(snapshot.state.is_none() && snapshot.status.is_none() && snapshot.session_id.is_none());
    assert_eq!(snapshot.last, last);
    assert!(snapshot.pending.is_none());
    assert!(model.request(RtcCommand::SessionStart).is_err());
    let next = model.connect();
    let query = model.request(RtcCommand::Status).unwrap();
    model.apply(status(query.id, next, "replacement"));
    let current = model.snapshot();
    model.apply(RtcEvent::ConnectionLost {
        generation,
        detail: "late previous owner removal".into(),
    });
    assert_eq!(model.snapshot(), current);
}

#[test]
fn background_queries_preserve_bounded_mutation_history_without_retrying() {
    let mut model = RtcModel::new();
    let mut generation = model.connect();
    let query = model.request(RtcCommand::Status).unwrap();
    model.apply(status(query.id, generation, "session"));
    let mut significant = Vec::new();
    for index in 0..8 {
        let request = model
            .request(RtcCommand::PropertiesSet {
                guard: None,
                graph: "graph".into(),
                values: BTreeMap::from([("node:gain".into(), RtcScalar::Float(0.1))]),
            })
            .unwrap();
        let event = match index % 3 {
            0 => RtcEvent::Unknown {
                generation,
                id: request.id,
                detail: "response lost; no retry".into(),
            },
            kind => RtcEvent::Reply {
                generation,
                reply: RtcReply {
                    accepted: Some(kind == 2),
                    id: request.id,
                    session_id: Some("session".into()),
                    state: Some(RtcState::Ready),
                    response: if kind == 1 {
                        Err(RtcRejection {
                            field: "gain".into(),
                            message: "rejected".into(),
                        })
                    } else {
                        Ok((
                            RtcOutcome::Requested,
                            RtcResult::PropertiesSet {
                                graph: "graph".into(),
                                generations: BTreeMap::new(),
                                active_adoption_observed: false,
                            },
                        ))
                    },
                },
            },
        };
        model.apply(event);
        significant.push(model.snapshot().last.unwrap());
        if !model.snapshot().connected {
            // A deliberate reconnect restores reads, never the unknown mutation.
            generation = model.connect();
            let query = model.request(RtcCommand::Status).unwrap();
            model.apply(status(query.id, generation, "session"));
        }
    }
    assert_eq!(model.snapshot().history, significant);
    let retired_before = model.snapshot().retired_outcomes;
    for index in 0..40 {
        let query = model
            .request(RtcCommand::Properties {
                graph: "graph".into(),
            })
            .unwrap();
        model.apply(RtcEvent::Reply {
            generation,
            reply: RtcReply {
                accepted: Some(true),
                id: query.id,
                session_id: Some("session".into()),
                state: Some(RtcState::Ready),
                response: Ok((
                    RtcOutcome::Observed,
                    RtcResult::Properties {
                        graph: "graph".into(),
                        values: BTreeMap::from([("node:gain".into(), RtcScalar::Int(index))]),
                    },
                )),
            },
        });
        let snapshot = model.snapshot();
        assert_eq!(snapshot.history, significant);
        assert!(snapshot.pending.is_none());
        assert!(
            matches!(snapshot.last, Some(RtcLastOutcome::Accepted { request, .. })
            if matches!(request.command, RtcCommand::Properties { .. }))
        );
    }
    let snapshot = model.snapshot();
    assert_eq!(
        snapshot.properties["graph"]["node:gain"],
        RtcScalar::Int(39)
    );
    assert_eq!(snapshot.retired_outcomes, retired_before + 40);
    // A failed read is significant and still replaces the oldest retained outcome.
    let query = model
        .request(RtcCommand::Properties {
            graph: "graph".into(),
        })
        .unwrap();
    model.apply(RtcEvent::Reply {
        generation,
        reply: RtcReply {
            accepted: Some(false),
            id: query.id,
            session_id: Some("session".into()),
            state: Some(RtcState::Ready),
            response: Err(RtcRejection {
                field: "graph".into(),
                message: "unavailable".into(),
            }),
        },
    });
    let snapshot = model.snapshot();
    assert_eq!(&snapshot.history[..7], &significant[1..]);
    assert_eq!(snapshot.history.last(), snapshot.last.as_ref());
    assert_eq!(snapshot.retired_outcomes, retired_before + 41);
}

#[test]
fn connection_loss_resolves_an_admitted_pending_mutation_as_unknown() {
    let mut model = RtcModel::new();
    let generation = model.connect();
    let query = model.request(RtcCommand::Status).unwrap();
    model.apply(status(query.id, generation, "runner"));
    let pending = model.request(RtcCommand::SessionStart).unwrap();
    model.apply(RtcEvent::ConnectionLost {
        generation,
        detail: "core disconnected".into(),
    });
    assert!(
        matches!(model.snapshot().last, Some(RtcLastOutcome::Unknown { request, detail }) if request == pending && detail == "core disconnected")
    );
    assert!(!model.snapshot().connected);
}

#[test]
fn generic_session_graph_proof_does_not_require_instrument_json() {
    use crate::client::{
        ConnectionGeneration, ConnectionStatus, GraphSnapshot, NodeIdentity, NodeSnapshot,
    };
    use std::{collections::BTreeMap, sync::Arc};
    let record = RtcSessionRecord {
        label: "generic".into(),
        session_id: "verified-owner-uuid".into(),
        owner_pid: 123,
        incarnation: 5,
        remote: "/private/pipewire".into(),
        node_name: "rtc-session".into(),
    };
    let serial = u64::MAX - 1;
    let properties = BTreeMap::from([
        ("node.name".into(), record.node_name.clone()),
        ("object.serial".into(), serial.to_string()),
        (
            "pipewireao.rtc-control.protocol".into(),
            "pipewireao.rtc-control/1".into(),
        ),
        (
            "pipewireao.rtc-control.profile".into(),
            "pipewireao.rtc.session/1".into(),
        ),
        (
            "pipewireao.rtc-control.owner-pid".into(),
            record.owner_pid.to_string(),
        ),
        (
            "pipewireao.rtc-control.instance".into(),
            record.incarnation.to_string(),
        ),
        (
            "pipewireao.rtc.session.session-uuid".into(),
            record.session_id.clone(),
        ),
    ]);
    let graph = GraphSnapshot {
        connection_status: ConnectionStatus::Connected,
        nodes: vec![NodeSnapshot {
            identity: Some(NodeIdentity::with_object_serial(
                ConnectionGeneration(7),
                42,
                Some(serial),
            )),
            name: record.node_name.clone(),
            info_properties: Arc::new(properties.clone()),
            ..Default::default()
        }],
        ..Default::default()
    };
    let verify = |graph: &GraphSnapshot| {
        record
            .graph_endpoint(graph, ConnectionGeneration(7), "generic", 42, serial, 9)
            .is_ok()
    };
    assert!(
        verify(&graph),
        "generic endpoint has no optional instrument publication"
    );
    for key in [
        "pipewireao.rtc.session.session-uuid",
        "object.serial",
        "pipewireao.rtc-control.owner-pid",
        "pipewireao.rtc-control.instance",
        "pipewireao.rtc-control.protocol",
        "pipewireao.rtc-control.profile",
        "node.name",
    ] {
        let mut changed = graph.clone();
        Arc::make_mut(&mut changed.nodes[0].info_properties).insert(key.into(), "wrong".into());
        assert!(!verify(&changed), "must reject changed {key}");
        Arc::make_mut(&mut changed.nodes[0].info_properties).remove(key);
        assert!(!verify(&changed), "must reject missing {key}");
    }
    let mut replaced = graph.clone();
    replaced.nodes[0].identity.as_mut().unwrap().object_serial = Some(1);
    assert!(!verify(&replaced));
    let mut duplicate = graph.clone();
    duplicate.nodes.push(duplicate.nodes[0].clone());
    assert!(!verify(&duplicate));
    assert!(
        record
            .graph_endpoint(&graph, ConnectionGeneration(8), "generic", 42, serial, 9)
            .is_err()
    );
    assert!(
        record
            .graph_endpoint(&graph, ConnectionGeneration(7), "other", 42, serial, 9)
            .is_err()
    );
    // Native Status verification, unlike a discovery row alone, supplies this token.
    assert!(
        record
            .graph_endpoint(&graph, ConnectionGeneration(7), "generic", 42, serial, 0)
            .is_err()
    );
}

#[test]
fn automatic_observations_update_state_without_churning_operator_history() {
    let mut model = RtcModel::new();
    let generation = model.connect();
    let explicit = model.request(RtcCommand::Status).unwrap();
    model.apply(status(explicit.id, generation, "runner"));
    let history = model.snapshot().history;
    for _ in 0..32 {
        let request = model.request_observation(RtcCommand::Status).unwrap();
        assert!(model.snapshot().pending_observation);
        // An unrelated event must not consume the pending observation marker.
        model.apply(status("stale".into(), generation, "runner"));
        assert!(model.snapshot().pending_observation);
        model.apply(status(request.id.clone(), generation, "runner"));
        let snapshot = model.snapshot();
        assert!(snapshot.fresh_status && snapshot.status.is_some());
        assert!(!snapshot.pending_observation && snapshot.pending.is_none());
        assert_eq!(snapshot.history, history);
        assert_eq!(snapshot.retired_outcomes, 0);
        assert!(
            matches!(snapshot.last, Some(RtcLastOutcome::Accepted { request: observed, .. }) if observed.id == request.id)
        );
    }
    let explicit = model.request(RtcCommand::Status).unwrap();
    assert!(!model.snapshot().pending_observation);
    model.apply(status(explicit.id, generation, "runner"));
    assert_eq!(model.snapshot().history.len(), 2);
    assert!(model.request_observation(RtcCommand::Reset).is_err());
    assert!(model.snapshot().pending.is_none());
}

#[test]
fn automatic_observation_failures_remain_in_operator_history() {
    let mut model = RtcModel::new();
    let generation = model.connect();
    let request = model.request_observation(RtcCommand::Status).unwrap();
    model.apply(RtcEvent::Reply {
        generation,
        reply: RtcReply {
            accepted: Some(false),
            id: request.id,
            session_id: None,
            state: None,
            response: Err(RtcRejection {
                field: "test".into(),
                message: "rejected".into(),
            }),
        },
    });
    assert!(!model.snapshot().pending_observation);
    assert!(matches!(
        model.snapshot().history.last(),
        Some(RtcLastOutcome::Rejected { .. })
    ));
    model.request_observation(RtcCommand::Status).unwrap();
    model.disconnect();
    assert!(!model.snapshot().pending_observation);
    assert!(matches!(
        model.snapshot().history.last(),
        Some(RtcLastOutcome::Unknown { .. })
    ));
}

#[test]
fn scalar_editing_round_trips_native_types_without_coercion_or_overflow() {
    for scalar in [
        RtcScalar::Bool(false),
        RtcScalar::Int(i32::MIN),
        RtcScalar::Long(i64::MAX),
        RtcScalar::Float(f32::MIN_POSITIVE),
        RtcScalar::Double(-1.25e-90),
        RtcScalar::Id(u32::MAX),
        RtcScalar::String("00012.30".into()),
    ] {
        assert_eq!(
            RtcScalar::parse(scalar.type_name(), &scalar.value_text()),
            Ok(scalar)
        );
    }
    for (kind, text) in [
        ("float", "1e40"),
        ("float", "NaN"),
        ("double", "inf"),
        ("int", "2147483648"),
        ("long", "9223372036854775808"),
        ("id", "-1"),
        ("bool", "2"),
        ("other", "0"),
    ] {
        assert!(
            RtcScalar::parse(kind, text).is_err(),
            "{kind} accepted {text}"
        );
    }
}

#[test]
fn stale_read_receipts_cannot_overwrite_newer_generation_evidence() {
    let mut model = RtcModel::new();
    let generation = model.connect();
    let query = model.request(RtcCommand::Status).unwrap();
    model.apply(status(query.id, generation, "owner"));
    let observed = RtcGeneration {
        requested: 3,
        active: Some(2),
    };
    let key = ("science".to_owned(), "controller".to_owned());
    let receipt = |id, outcome, result| RtcEvent::Reply {
        generation,
        reply: RtcReply {
            accepted: Some(true),
            id,
            session_id: Some("owner".into()),
            state: Some(RtcState::Ready),
            response: Ok((outcome, result)),
        },
    };
    let read = model
        .request(RtcCommand::PropertyGeneration {
            graph: key.0.clone(),
            node: key.1.clone(),
        })
        .unwrap();
    let old = receipt(
        read.id,
        RtcOutcome::Observed,
        RtcResult::PropertyGeneration {
            graph: key.0.clone(),
            node: key.1.clone(),
            generation: observed,
        },
    );
    model.apply(old.clone());
    assert_eq!(model.snapshot_ref().property_generations[&key], observed);
    let set = model
        .request(RtcCommand::PropertiesSet {
            guard: None,
            graph: key.0.clone(),
            values: [("controller:gain".into(), RtcScalar::Float(0.5))].into(),
        })
        .unwrap();
    model.apply(old.clone());
    assert_eq!(model.snapshot_ref().pending.as_ref(), Some(&set));
    let new = RtcGeneration {
        requested: 4,
        active: Some(2),
    };
    model.apply(receipt(
        set.id,
        RtcOutcome::Submitted,
        RtcResult::PropertiesSet {
            graph: key.0.clone(),
            generations: [(key.1.clone(), Some(new)), ("unavailable".into(), None)].into(),
            active_adoption_observed: false,
        },
    ));
    model.apply(old);
    assert_eq!(
        model.snapshot_ref().property_generations,
        [(key, new)].into()
    );
}
