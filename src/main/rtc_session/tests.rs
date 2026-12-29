use super::*;
use pipewireao_gui::{
    artifact::{ArrayLayout, ParameterBinding},
    dm_control::ShapeControlBinding,
    operator_view::{
        DeformableMirrorActuatorMapView, NativeDeformableMirrorDemand, OperatorViewSpec,
        SessionBinding, SourceBinding,
    },
    rtc::{RtcLastOutcome, RtcOutcome, RtcReply, RtcResult, RtcSelectedSession, RtcState},
    view_panel::ViewPanel,
};
use std::{
    path::PathBuf,
    process::Command,
    time::{Duration, Instant},
};

fn offset_source() -> pipewireao_gui::client::NodeIdentity {
    pipewireao_gui::client::NodeIdentity::new(pipewireao_gui::client::ConnectionGeneration(1), 10)
}

fn ready_app() -> (PipeWireAoApp, ParameterBinding) {
    let mut app = PipeWireAoApp::new(crate::tests::example_config(), None, false);
    app.rtc_auto_select = false;
    let binding = ParameterBinding {
        title: "Engineering offset".into(),
        graph: "fixture".into(),
        parameter: "sum-offset:engineering_offset".into(),
        shape: vec![3],
        layout: ArrayLayout::RowMajor,
        schema: crate::schemas::PDM_ENGINEERING_OFFSET_V1.into(),
        units: Some("µm OPD".into()),
    };
    let layout = pipewireao_gui::actuator_layout::ActuatorLayout::parse(
        r#"schema_version: 1
name: "Declared owner map"
command_order: "Owner order"
axis_labels: ["column", "row"]
grid_shape: [3, 1]
command_positions: [[1, 1], [2, 1], [3, 1]]
"#,
    )
    .unwrap();
    let product = |name: &str, schema: &str| {
        Box::new(NativeDeformableMirrorDemand {
            source: SourceBinding {
                optical_classification: None,
                trigger_state: None,
                node_name: name.into(),
                media_name: name.into(),
            },
            expected_schema: schema.into(),
            units: "µm OPD".into(),
            layout: layout.clone(),
            pupil_coordinates: None,
            pupil_registration: None,
            pupil: None,
            clear_aperture: None,
            limiter: None,
        })
    };
    app.views = vec![ViewPanel::new(
        OperatorViewSpec::DeformableMirrorActuatorMap(DeformableMirrorActuatorMapView {
            instrument: None,
            instrument_bindings: None,
            id: "dm".into(),
            title: "Mirror".into(),
            group: None,
            native_demanded: Some(product("demanded", crate::schemas::DEMANDED_PDM_COMMAND_V1)),
            native_applied: None,
            native_residual: None,
            native_engineering_offset: Some(product(
                "offset",
                crate::schemas::PDM_ENGINEERING_OFFSET_V1,
            )),
            native_feedback: None,
            native_shape_control: Some(Box::new(ShapeControlBinding {
                controlled_actuators: None,
                parameter: binding.clone(),
                bases: vec![pipewireao_gui::dm_control::Basis {
                    id: "basis".into(),
                    name: "Owner basis".into(),
                    units: "µm OPD".into(),
                    coefficient_limit: 1.0,
                    normalization: "supplied".into(),
                    definition: pipewireao_gui::dm_control::BasisDefinition::Sampled {
                        artifact_sha256: "a".repeat(64),
                        modes: vec![pipewireao_gui::dm_control::ShapeMode {
                            name: "Piston".into(),
                            values: vec![1.0; 3],
                        }],
                    },
                }],
            })),
            layout: None,
            demanded: None,
            applied: None,
            engineering_offset: None,
            egui: None,
        }),
    )];
    app.session_binding = Some(SessionBinding {
        instrument: None,
        correction_loops: vec![],
        label: "fixture".into(),
        graphs: vec!["fixture".into()],
    });
    app.rtc_selected_session = Some(RtcSelectedSession {
        record: RtcSessionRecord {
            label: "fixture".into(),
            session_id: "session-a".into(),
            owner_pid: 42,
            incarnation: 1,
            remote: "test-owned".into(),
            node_name: "endpoint".into(),
        },
        global_id: 10,
        object_serial: 20,
        query_token: 1,
        lifecycle: RtcSessionLifecycle::Running,
    });
    let generation = app.rtc_model.connect();
    let request = app.rtc_model.request(RtcCommand::Status).unwrap();
    app.rtc_model.apply(RtcEvent::Reply {
        generation,
        reply: RtcReply {
            accepted: Some(true),
            id: request.id,
            session_id: Some("session-a".into()),
            state: Some(RtcState::Running),
            response: Ok((
                RtcOutcome::Observed,
                RtcResult::Status {
                    lifecycle_state: RtcState::Running,
                    running: true,
                    owned_nodes: 0,
                    owned_links: 0,
                    discarded_buffers: 0,
                },
            )),
        },
    });
    use pipewireao_gui::client::{
        AdapterEvent, ClientIntent, ConnectionGeneration, GraphSnapshot, NdArrayElementType,
        NdArrayFrameSnapshot, NdArrayLayout, NodeSnapshot, ObservationId, ObservationKind,
        SampleBytes, SampleSnapshot, ViewBinding,
    };
    let source = offset_source();
    app.client_model.reduce_event(AdapterEvent::Graph {
        generation: ConnectionGeneration(1),
        revision: 1,
        snapshot: GraphSnapshot {
            connection_status: pipewireao_gui::client::ConnectionStatus::Connected,
            nodes: vec![NodeSnapshot {
                identity: Some(source),
                name: "offset".into(),
                media_name: "offset".into(),
                media_class: "Data/Source".into(),
                ..Default::default()
            }],
            ..Default::default()
        },
    });
    app.client_model
        .reduce_intent(ClientIntent::RequestObservation {
            observation: ObservationId::new("dm", ViewBinding::EngineeringOffset),
            kind: ObservationKind::NdArray,
            source,
        });
    app.client_model.reduce_event(AdapterEvent::Sample {
        generation: ConnectionGeneration(1),
        sample: SampleSnapshot::NdArray(NdArrayFrameSnapshot {
            metadata_records: Vec::new(),
            trigger_classification: None,
            optical_classification: None,
            acquisition: None,
            source,
            sample_revision: 1,
            header: None,
            native_shape: vec![3],
            native_rank: 1,
            rows: 1,
            columns: 3,
            element_type: NdArrayElementType::F32Le,
            layout: NdArrayLayout::RowMajor,
            schema: binding.schema.clone(),
            bytes: std::sync::Arc::new(SampleBytes::new(vec![0; 12])),
        }),
    });
    app.views[0].update(app.client_model.snapshot());
    app.rtc_selected_status_fresh = true;
    (app, binding)
}

#[test]
fn graph_property_edits_require_the_same_verified_session_and_pipewire_remote() {
    let (mut app, _) = ready_app();
    app.remote = "test-owned".into();
    app.rtc_graph_remote = Some("test-owned".into());
    assert!(app.graph_session_matches());

    // A pending edit disables widgets, but does not replace the session identity
    // or discard unrelated staged transaction drafts.
    app.rtc_model
        .request(RtcCommand::PropertiesSet {
            guard: None,
            graph: "fixture".into(),
            values: Default::default(),
        })
        .unwrap();
    app.rtc_selected_status_fresh = false;
    assert!(app.graph_session_matches());

    app.remote = "another-pipewire".into();
    assert!(!app.graph_session_matches());
    app.remote = "test-owned".into();
    app.rtc_graph_remote = Some("another-pipewire".into());
    assert!(!app.graph_session_matches());
    app.rtc_graph_remote = Some("test-owned".into());
    app.session_binding.as_mut().unwrap().label = "another-profile".into();
    assert!(!app.graph_session_matches());
    app.session_binding.as_mut().unwrap().label = "fixture".into();
    app.rtc_selected_session.as_mut().unwrap().record.session_id = "session-b".into();
    assert!(!app.graph_session_matches());
    app.rtc_selected_session.as_mut().unwrap().record.session_id = "session-a".into();
    assert!(app.graph_session_matches());
    app.rtc_model.disconnect();
    assert!(!app.graph_session_matches());
}

#[test]
fn offset_action_revalidates_binding_session_and_generation_before_staging_or_submission() {
    const CHILD: &str = "PIPEWIREAO_OFFSET_ACTION_TEST_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let directory = tempfile::tempdir().unwrap();
        let (_, module) = module_path!().split_once("::").unwrap();
        let name = format!(
            "{module}::offset_action_revalidates_binding_session_and_generation_before_staging_or_submission"
        );
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", &name, "--nocapture"])
            .env(CHILD, "1")
            .env("XDG_CACHE_HOME", directory.path())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(status) = child.try_wait().unwrap() {
                assert!(status.success());
                return;
            }
            if Instant::now() >= deadline {
                child.kill().unwrap();
                child.wait().unwrap();
                panic!("owned action test exceeded deadline");
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    let cache =
        PathBuf::from(std::env::var_os("XDG_CACHE_HOME").unwrap()).join("pipewireao-gui-artifacts");
    for case in 0..15 {
        let (mut app, mut binding) = ready_app();
        let mut view_id = "dm".to_owned();
        let mut generation = app.rtc_model.snapshot().generation;
        let mut session_id = "session-a".to_owned();
        let mut values = vec![1.0, 2.0, 3.0];
        match case {
            0 => view_id = "unconfigured".into(),
            1 => binding.parameter = "other:inlet".into(),
            2 => binding.units = Some("different units".into()),
            3 => session_id = "replacement".into(),
            4 => generation += 1,
            5 => app.rtc_selected_status_fresh = false,
            6 => app.rtc_model.disconnect(),
            7 => {
                app.rtc_model.request(RtcCommand::Status).unwrap();
            }
            8 => app.rtc_selected_session.as_mut().unwrap().record.label = "other-session".into(),
            9 => {
                app.rtc_selected_session.as_mut().unwrap().record.session_id = "replacement".into()
            }
            10 => {
                values.pop();
            }
            11 => values[1] = f32::NAN,
            12 => {
                let request = app.rtc_model.request(RtcCommand::Status).unwrap();
                app.rtc_model.apply(RtcEvent::Reply {
                    generation: request.generation,
                    reply: RtcReply {
                        accepted: Some(true),
                        id: request.id,
                        session_id: None,
                        state: Some(RtcState::Running),
                        response: Ok((
                            RtcOutcome::Observed,
                            RtcResult::Status {
                                lifecycle_state: RtcState::Running,
                                running: true,
                                owned_nodes: 0,
                                owned_links: 0,
                                discarded_buffers: 0,
                            },
                        )),
                    },
                });
                assert!(!app.rtc_model.snapshot().fresh_status);
                assert!(app.rtc_selected_status_fresh);
            }
            13 => app.panel_preview = true,
            _ => app.session_binding = None,
        }
        let before = app.rtc_model.snapshot();
        app.process_rtc_actions(vec![RtcPanelAction::ApplyDmOffset {
            view_id,
            source: offset_source(),
            binding,
            values,
            generation,
            session_id,
        }]);
        assert_eq!(
            app.rtc_model.snapshot(),
            before,
            "case {case}: rejection must not submit"
        );
        assert!(app.rtc_session.active.is_none());
        assert!(!cache.exists(), "case {case}: rejection must not stage");
    }
    let (mut app, binding) = ready_app();
    let generation = app.rtc_model.snapshot().generation;
    let action = || RtcPanelAction::ApplyDmOffset {
        view_id: "dm".into(),
        source: offset_source(),
        binding: binding.clone(),
        values: vec![1.0, 2.0, 3.0],
        generation,
        session_id: "session-a".into(),
    };
    app.process_rtc_actions(vec![action()]);
    let snapshot = app.rtc_model.snapshot();
    let Some(RtcLastOutcome::Rejected {
        accepted: false,
        request,
        rejection,
    }) = &snapshot.last
    else {
        panic!("disconnected native adapter must report not sent")
    };
    assert_eq!(rejection.field, "control.before_send");
    assert_eq!(rejection.message, "RTC adapter is disconnected");
    let RtcCommand::Parameter {
        graph,
        parameter,
        element_type,
        dimensions,
        schema,
        path,
    } = &request.command
    else {
        panic!("expected native parameter command")
    };
    assert_eq!(graph, "fixture");
    assert_eq!(parameter, "sum-offset:engineering_offset");
    assert_eq!(element_type, "F32_LE");
    assert_eq!(dimensions, &[3]);
    assert_eq!(schema, crate::schemas::PDM_ENGINEERING_OFFSET_V1);
    assert!(
        !PathBuf::from(path).exists(),
        "not-sent outcome releases staged file"
    );
    app.process_rtc_actions(vec![action()]);
    assert_eq!(
        app.rtc_model.snapshot(),
        snapshot,
        "a stale session must not retry the submitted draft"
    );
    assert_eq!(
        std::fs::read_dir(cache).unwrap().count(),
        1,
        "only the cache lock remains"
    );
}

#[test]
fn admitted_live_offset_preserves_verified_edit_access_while_native_request_is_pending() {
    let (mut app, binding) = ready_app();
    app.rtc_session.active = Some(crate::rtc_adapter::RtcAdapter::pending_test_adapter(
        app.rtc_model.snapshot().generation,
    ));
    let generation = app.rtc_model.snapshot().generation;
    app.process_rtc_actions(vec![RtcPanelAction::ApplyDmOffset {
        view_id: "dm".into(),
        binding,
        values: vec![0.001; 3],
        generation,
        session_id: "session-a".into(),
        source: offset_source(),
    }]);
    for _ in 0..3 {
        app.poll_rtc(&super::super::egui::Context::default());
        let rtc = app.rtc_model.snapshot();
        assert!(rtc.pending.is_some());
        assert!(super::super::workspace::shape_session_matches(
            app.session_binding.as_ref(),
            app.rtc_selected_session.as_ref(),
            &rtc,
            app.rtc_selected_status_fresh
        ));
    }
    app.disconnect_rtc();
    assert!(!app.rtc_model.snapshot().connected);
}

#[test]
fn observation_disconnect_preserves_independent_selected_rtc_status() {
    use pipewireao_gui::client::{AdapterEvent, ConnectionGeneration, ConnectionStatus};
    let (mut app, _) = ready_app();
    app.rtc_queries.clear();
    let before = app.rtc_model.snapshot();
    assert_eq!(before.state, Some(RtcState::Running));
    assert!(
        app.client_model
            .reduce_event(AdapterEvent::Disconnected {
                generation: ConnectionGeneration(1),
                diagnostic: Some("independent observation client detached".into()),
            })
            .is_empty()
    );
    assert_eq!(
        app.client_model.snapshot().connection_status,
        ConnectionStatus::Disconnected
    );
    app.poll_rtc(&super::super::egui::Context::default());
    assert_eq!(app.rtc_model.snapshot(), before);
}

#[test]
fn rtc_reverification_keeps_only_the_same_healthy_observer_and_fences_old_writes() {
    use crate::rtc_adapter::RtcAdapter;
    use pipewireao_gui::client::ConnectionStatus;

    for changed in [None, Some("incarnation"), Some("remote"), Some("endpoint")] {
        let (mut app, _) = ready_app();
        let context = egui::Context::default();
        let sockets = tempfile::tempdir().unwrap();
        let remote = |name| sockets.path().join(name).display().to_string();
        app.remote = remote("observed-remote");
        let observer = std::mem::take(&mut app.client_model);
        app.connect(&context);
        app.client_model = observer;
        app.rtc_graph_remote = Some(app.remote.clone());
        let previous = app.rtc_selected_session.as_mut().unwrap();
        previous.record.remote.clone_from(&app.remote);
        app.last_rtc_session = Some(previous.record.clone());
        let mut next = previous.clone();
        next.query_token += 1;
        match changed {
            Some("incarnation") => next.record.incarnation += 1,
            Some("remote") => next.record.remote = remote("replacement-remote"),
            Some("endpoint") => next.object_serial += 1,
            _ => {}
        }

        app.direct_engineering_access = true;
        let generation = app.rtc_model.snapshot_ref().generation;
        let (old_adapter, old_peer) = RtcAdapter::test_peer(generation);
        app.rtc_session.active = Some(old_adapter);
        app.process_rtc_actions(vec![RtcPanelAction::Command(RtcCommand::SessionStop)]);
        let old_write = old_peer.take_request().expect("old attachment sent Stop");
        app.apply_rtc_event(RtcEvent::ConnectionLost {
            generation,
            detail: "fixture control transport lost".into(),
        });
        let observer_generation = app.client_model.snapshot().connection_generation;
        let observer_revision = app.client_model.snapshot().revision;
        let (mut candidate, new_peer) = RtcAdapter::test_peer(generation + 1);
        candidate.queue_test_selection(next.clone());
        app.stage_rtc_selection(Ok(candidate), Some(next.record.clone()));
        app.poll_rtc(&context);
        app.connect_pending_session_graph(&context);

        let status = new_peer
            .take_request()
            .expect("new attachment starts with Status");
        assert_eq!(status.command, RtcCommand::Status);
        assert_eq!(status.generation, generation + 1);
        assert!(!app.rtc_model.snapshot_ref().fresh_status);
        assert!(!app.graph_session_matches());
        assert!(!app.direct_engineering_access);
        let preserve = changed.is_none();
        assert_eq!(app.adapter.is_some(), preserve, "{changed:?}");
        if preserve {
            assert_eq!(
                app.client_model.snapshot().connection_generation,
                observer_generation
            );
            assert_eq!(app.client_model.snapshot().revision, observer_revision);
        } else {
            assert!(app.rtc_graph_remote.is_none());
            assert!(app.client_model.snapshot().nodes.is_empty());
        }

        app.apply_rtc_event(RtcEvent::Reply {
            generation,
            reply: RtcReply {
                id: old_write.id.clone(),
                accepted: Some(true),
                session_id: Some(next.record.session_id.clone()),
                state: Some(RtcState::Ready),
                response: Ok((
                    RtcOutcome::Completed,
                    RtcResult::Session {
                        state: RtcState::Ready,
                    },
                )),
            },
        });
        assert_eq!(app.rtc_model.snapshot_ref().pending.as_ref(), Some(&status));
        assert!(matches!(
            app.rtc_model.snapshot_ref().request_outcome(&old_write),
            Some(RtcLastOutcome::Unknown { .. })
        ));
        new_peer.send(RtcEvent::Reply {
            generation: status.generation,
            reply: RtcReply {
                id: status.id,
                accepted: Some(true),
                session_id: Some(next.record.session_id.clone()),
                state: Some(RtcState::Running),
                response: Ok((
                    RtcOutcome::Observed,
                    RtcResult::Status {
                        lifecycle_state: RtcState::Running,
                        running: true,
                        owned_nodes: 0,
                        owned_links: 0,
                        discarded_buffers: 0,
                    },
                )),
            },
        });
        app.poll_rtc(&context);
        app.connect_pending_session_graph(&context);
        assert_eq!(
            app.rtc_graph_remote.as_deref(),
            Some(next.record.remote.as_str())
        );
        assert!(app.rtc_model.snapshot_ref().fresh_status);
        assert!(app.adapter.is_some());
        assert_eq!(app.graph_session_matches(), preserve);
        if preserve {
            assert_eq!(
                app.client_model.snapshot().connection_status,
                ConnectionStatus::Connected
            );
            assert_eq!(app.client_model.snapshot().revision, observer_revision);
        } else {
            assert_ne!(
                app.client_model.snapshot().connection_generation,
                observer_generation
            );
        }
        let read = new_peer
            .take_request()
            .expect("fresh attachment reads its configured graph");
        assert_eq!(
            read.command,
            RtcCommand::Properties {
                graph: "fixture".into()
            }
        );
        assert_eq!(read.generation, status.generation);
        assert!(new_peer.take_request().is_none());
    }
}

#[test]
fn native_session_dispatch_requires_an_operator_gesture_in_the_verified_attachment() {
    use crate::rtc_adapter::RtcAdapter;
    use egui_kittest::{Harness, kittest::Queryable as _};
    use pipewireao_gui::view_panel::PanelContent;

    let (mut app, _) = ready_app();
    let render = |app: &mut PipeWireAoApp, click: bool| {
        let mut ui = Harness::builder()
            .with_size(egui::vec2(900.0, 600.0))
            .with_accessibility_check(false)
            .build_ui(|ui| {
                let mut actions = Vec::new();
                app.rtc_panel.show_content(
                    ui,
                    app.rtc_model.snapshot_ref(),
                    PanelContent::Display,
                    &mut actions,
                );
                app.process_rtc_actions(actions);
            });
        if click {
            ui.get_by_role_and_label(egui::accesskit::Role::Button, "Stop")
                .click();
        }
        ui.run();
    };
    let (adapter, first) = RtcAdapter::test_peer(app.rtc_model.snapshot_ref().generation);
    app.rtc_session.active = Some(adapter);
    render(&mut app, false);
    assert!(first.take_request().is_none());
    render(&mut app, true);
    assert_eq!(
        first.take_request().unwrap().command,
        RtcCommand::SessionStop
    );
    assert!(first.take_request().is_none());

    app.disconnect_rtc();
    let generation = app.rtc_model.connect();
    let (adapter, replacement) = RtcAdapter::test_peer(generation);
    app.rtc_session.active = Some(adapter);
    app.process_rtc_actions(vec![RtcPanelAction::Command(RtcCommand::SessionStop)]);
    assert!(
        replacement.take_request().is_none(),
        "fresh Status is required"
    );
    app.submit_rtc_observation(RtcCommand::Status);
    let status = replacement.take_request().unwrap();
    assert_eq!(status.command, RtcCommand::Status);
    replacement.send(RtcEvent::Reply {
        generation,
        reply: RtcReply {
            id: status.id,
            accepted: Some(true),
            session_id: Some("session-b".into()),
            state: Some(RtcState::Running),
            response: Ok((
                RtcOutcome::Observed,
                RtcResult::Status {
                    lifecycle_state: RtcState::Running,
                    running: true,
                    owned_nodes: 0,
                    owned_links: 0,
                    discarded_buffers: 0,
                },
            )),
        },
    });
    for event in app.rtc_session.poll(generation) {
        app.apply_rtc_event(event);
    }
    assert!(app.rtc_model.snapshot_ref().fresh_status);
    app.submit_rtc_observation(RtcCommand::SessionStop);
    render(&mut app, false);
    assert!(
        replacement.take_request().is_none(),
        "observing and reconnecting never replay Stop"
    );
    render(&mut app, true);
    let request = replacement.take_request().unwrap();
    assert_eq!(request.command, RtcCommand::SessionStop);
    assert_eq!(request.session_id.as_deref(), Some("session-b"));
    assert!(replacement.take_request().is_none());
}

#[test]
fn reveal_transaction_from_workspace_without_contacting_rtc() {
    let mut app = PipeWireAoApp::new(crate::tests::example_config(), None, false);
    app.enable_tiles_preview();
    let tab = crate::workspace::PanelTab::RtcTransaction;
    assert!(!app.panel_visible(&tab));
    let before = app.rtc_model.snapshot();
    app.reveal_panel(tab.clone());
    assert!(app.panel_visible(&tab));
    assert_eq!(app.active_settings_target(), Some(tab.clone()));
    assert!(!tab.has_settings());
    assert!(app.rtc_session.active.is_none());
    assert_eq!(app.rtc_model.snapshot(), before);
}

impl PipeWireAoApp {
    fn correction_loop_command(
        &mut self,
        binding: &pipewireao_gui::operator_view::CorrectionLoopBinding,
        closed: bool,
        generation: u64,
        session_id: &str,
    ) -> Result<RtcCommand, String> {
        self.recovery_command(
            &RtcPanelAction::SetCorrectionLoop {
                binding: binding.clone(),
                closed,
                generation,
                session_id: session_id.into(),
                guard: None,
            },
            recovery_clock_ns(),
        )
    }
}

#[test]
fn correction_loop_intent_rechecks_declaration_identity_observation_and_busy_fences() {
    let (mut app, _) = ready_app();
    let binding = pipewireao_gui::operator_view::CorrectionLoopBinding {
        id: "correction".into(),
        title: "Correction".into(),
        graph: "fixture".into(),
        property: "controller:closed".into(),
    };
    app.session_binding
        .as_mut()
        .unwrap()
        .correction_loops
        .push(binding.clone());
    let snapshot = app.rtc_model.snapshot();
    let generation = snapshot.generation;
    let command =
        |app: &mut PipeWireAoApp,
         binding: &pipewireao_gui::operator_view::CorrectionLoopBinding,
         generation,
         session| app.correction_loop_command(binding, false, generation, session);
    assert!(
        command(&mut app, &binding, generation, "session-a").is_err(),
        "missing Bool owner observation"
    );
    let request = app
        .rtc_model
        .request(RtcCommand::Properties {
            graph: "fixture".into(),
        })
        .unwrap();
    app.rtc_model.apply(RtcEvent::Reply {
        generation,
        reply: RtcReply {
            accepted: Some(true),
            id: request.id,
            session_id: Some("session-a".into()),
            state: Some(RtcState::Running),
            response: Ok((
                RtcOutcome::Observed,
                RtcResult::Properties {
                    graph: "fixture".into(),
                    values: [(
                        binding.property.clone(),
                        pipewireao_gui::rtc::RtcScalar::Bool(true),
                    )]
                    .into(),
                },
            )),
        },
    });
    assert_eq!(
        command(&mut app, &binding, generation, "session-a").unwrap(),
        RtcCommand::PropertiesSet {
            guard: None,
            graph: "fixture".into(),
            values: [(
                binding.property.clone(),
                pipewireao_gui::rtc::RtcScalar::Bool(false)
            )]
            .into(),
        }
    );
    assert!(command(&mut app, &binding, generation + 1, "session-a").is_err());
    assert!(command(&mut app, &binding, generation, "session-b").is_err());
    let mut replaced = binding.clone();
    replaced.property = "other:closed".into();
    assert!(command(&mut app, &replaced, generation, "session-a").is_err());
    app.session_binding.as_mut().unwrap().label = "another-session".into();
    assert!(command(&mut app, &binding, generation, "session-a").is_err());
    app.session_binding.as_mut().unwrap().label = "fixture".into();
    app.rtc_selected_status_fresh = false;
    assert!(command(&mut app, &binding, generation, "session-a").is_err());
    app.rtc_selected_status_fresh = true;
    app.panel_preview = true;
    assert!(command(&mut app, &binding, generation, "session-a").is_err());
    app.panel_preview = false;
    let request = app.rtc_model.request(RtcCommand::Status).unwrap();
    assert!(command(&mut app, &binding, generation, "session-a").is_err());
    app.rtc_model.apply(RtcEvent::Unknown {
        generation,
        id: request.id,
        detail: "lost response".into(),
    });
    assert!(command(&mut app, &binding, generation, "session-a").is_err());
}

#[test]
fn malformed_recovery_capability_blocks_close_and_cannot_bypass_native_dispatch() {
    let (mut app, _) = ready_app();
    let binding = pipewireao_gui::operator_view::CorrectionLoopBinding {
        id: "correction".into(),
        title: "Correction".into(),
        graph: "fixture".into(),
        property: "controller:closed".into(),
    };
    app.session_binding
        .as_mut()
        .unwrap()
        .correction_loops
        .push(binding.clone());
    let request = app
        .rtc_model
        .request(RtcCommand::Properties {
            graph: "fixture".into(),
        })
        .unwrap();
    let generation = request.generation;
    app.rtc_model.apply(RtcEvent::Reply {
        generation,
        reply: RtcReply {
            accepted: Some(true),
            id: request.id,
            session_id: Some("session-a".into()),
            state: Some(RtcState::Running),
            response: Ok((
                RtcOutcome::Observed,
                RtcResult::Properties {
                    graph: "fixture".into(),
                    values: [
                        (
                            binding.property.clone(),
                            pipewireao_gui::rtc::RtcScalar::Bool(false),
                        ),
                        (
                            "pipewireao-recovery:version".into(),
                            pipewireao_gui::rtc::RtcScalar::Int(1),
                        ),
                    ]
                    .into(),
                },
            )),
        },
    });
    app.update_rtc_panels();
    assert!(
        app.correction_loop_command(&binding, false, generation, "session-a")
            .is_ok(),
        "ordinary hold keeps its contract"
    );
    assert!(
        app.correction_loop_command(&binding, true, generation, "session-a")
            .is_err(),
        "incomplete recovery evidence cannot permit close"
    );
    for action in [
        RtcPanelAction::ReconcileRecovery {
            binding: binding.clone(),
            generation,
            session_id: "session-a".into(),
            owner_instance: 501,
            request_token: 8,
            native_generation: 9,
            recovery_generation: 3,
            loop_generation: 4,
        },
        RtcPanelAction::RestoreReference {
            binding: binding.clone(),
            generation,
            session_id: "session-a".into(),
            owner_instance: 501,
            request_token: 8,
        },
        RtcPanelAction::AllowCorrectionClose {
            binding: binding.clone(),
            generation,
            session_id: "session-a".into(),
            owner_instance: 501,
            request_token: 8,
        },
    ] {
        assert!(app.recovery_command(&action, Some(1_000_000_000)).is_err());
        app.session_binding
            .as_mut()
            .unwrap()
            .correction_loops
            .clear();
        assert!(
            app.recovery_command(&action, recovery_clock_ns()).is_err(),
            "dispatch rechecks declaration"
        );
        app.session_binding
            .as_mut()
            .unwrap()
            .correction_loops
            .push(binding.clone());
    }
    assert!(recovery_clock_ns().is_some_and(|now| now > 0));
    assert!(
        app.rtc_model.snapshot().pending.is_none(),
        "validation never sends a command"
    );
}

#[test]
fn prepared_batch_and_stale_status_preserve_recovery_proof() {
    use pipewireao_gui::rtc::RtcScalar::{Bool, Int, Long, String as Text};
    for reconciled in [false, true] {
        let (mut app, _) = ready_app();
        app.remote = "test-owned".into();
        app.rtc_graph_remote = Some("test-owned".into());
        let binding = pipewireao_gui::operator_view::CorrectionLoopBinding {
            id: "correction".into(),
            title: "Correction".into(),
            graph: "fixture".into(),
            property: "controller:closed".into(),
        };
        app.session_binding
            .as_mut()
            .unwrap()
            .correction_loops
            .push(binding.clone());
        let prefix = "pipewireao-recovery:";
        let mut values: std::collections::BTreeMap<_, _> = [
            ("version", Int(1)),
            ("controller", Text("controller".into())),
            ("state", Text("applied".into())),
            ("request-token", Long(8)),
            ("release-token", Long(0)),
            ("requested-generation", Long(9)),
            ("active-generation", Long(9)),
            ("recovery-generation", Long(3)),
            ("closure-inhibited", Bool(true)),
            ("close-guarded", Bool(false)),
            ("reference-reached", Bool(true)),
            ("observation-sequence", Long(42)),
            (
                "observation-monotonic-nanoseconds",
                Long(recovery_clock_ns().unwrap() as i64),
            ),
            ("reference-timeout-ms", Int(10_000)),
        ]
        .into_iter()
        .map(|(key, value)| (format!("{prefix}{key}"), value))
        .collect();
        values.extend([
            ("pipewireao.correction-control.version".into(), Int(1)),
            (
                "pipewireao.correction-control.owner-instance".into(),
                Long(501),
            ),
            (
                "pipewireao.correction-control.controller:closed.state".into(),
                Text("Open".into()),
            ),
            (
                "pipewireao.correction-control.controller:closed.fault".into(),
                Text(String::new()),
            ),
            (
                "pipewireao.correction-control.controller:closed.requested".into(),
                Bool(false),
            ),
            (
                "pipewireao.run-control.actual-state".into(),
                Text("running".into()),
            ),
            ("controller:closed".into(), Bool(false)),
            ("controller:requested-generation".into(), Long(4)),
            ("controller:active-generation".into(), Long(4)),
        ]);
        let read = |app: &mut PipeWireAoApp, values| {
            let request = app
                .rtc_model
                .request(RtcCommand::Properties {
                    graph: "fixture".into(),
                })
                .unwrap();
            app.rtc_model.apply(RtcEvent::Reply {
                generation: request.generation,
                reply: RtcReply {
                    accepted: Some(true),
                    id: request.id,
                    session_id: Some("session-a".into()),
                    state: Some(RtcState::Running),
                    response: Ok((
                        RtcOutcome::Observed,
                        RtcResult::Properties {
                            graph: "fixture".into(),
                            values,
                        },
                    )),
                },
            });
            app.update_rtc_panels();
        };
        let generation = app.rtc_model.snapshot().generation;
        if reconciled {
            read(&mut app, values.clone());
            let reconcile = RtcPanelAction::ReconcileRecovery {
                binding: binding.clone(),
                generation,
                session_id: "session-a".into(),
                owner_instance: 501,
                request_token: 8,
                native_generation: 9,
                recovery_generation: 3,
                loop_generation: 4,
            };
            assert!(matches!(
                app.recovery_command(&reconcile, recovery_clock_ns())
                    .unwrap(),
                RtcCommand::Properties { .. }
            ));
        } else {
            let mut idle = values.clone();
            for (key, value) in [
                ("state", Text("idle".into())),
                ("request-token", Long(7)),
                ("requested-generation", Long(8)),
                ("active-generation", Long(8)),
                ("recovery-generation", Long(2)),
                ("closure-inhibited", Bool(false)),
            ] {
                idle.insert(format!("{prefix}{key}"), value);
            }
            idle.insert("controller:requested-generation".into(), Long(3));
            idle.insert("controller:active-generation".into(), Long(3));
            read(&mut app, idle);
            let action = RtcPanelAction::RestoreReference {
                binding: binding.clone(),
                generation,
                session_id: "session-a".into(),
                owner_instance: 501,
                request_token: 8,
            };
            let command = app.recovery_command(&action, recovery_clock_ns()).unwrap();
            let request = app.rtc_model.request(command).unwrap();
            app.rtc_model.apply(RtcEvent::Reply {
                generation,
                reply: RtcReply {
                    accepted: Some(true),
                    id: request.id,
                    session_id: Some("session-a".into()),
                    state: Some(RtcState::Running),
                    response: Ok((
                        RtcOutcome::Observed,
                        RtcResult::PropertiesSet {
                            graph: "fixture".into(),
                            generations: [(
                                "pipewireao-recovery".into(),
                                Some(pipewireao_gui::rtc::RtcGeneration {
                                    requested: 9,
                                    active: Some(8),
                                }),
                            )]
                            .into(),
                            active_adoption_observed: false,
                        },
                    )),
                },
            });
            app.update_rtc_panels();
        }
        for sequence in [43, 44] {
            values.insert(format!("{prefix}observation-sequence"), Long(sequence));
            values.insert(
                format!("{prefix}observation-monotonic-nanoseconds"),
                Long(recovery_clock_ns().unwrap() as i64),
            );
            read(&mut app, values.clone());
        }
        let release = RtcPanelAction::AllowCorrectionClose {
            binding: binding.clone(),
            generation,
            session_id: "session-a".into(),
            owner_instance: 501,
            request_token: 8,
        };
        let update = RtcCommand::PropertiesSet {
            guard: None,
            graph: "fixture".into(),
            values: [("unrelated:gain".into(), Int(1))].into(),
        };
        app.update_batch = Some(app.prepare_updates(Some(update), vec![]).unwrap());
        app.update_rtc_panels();
        assert!(
            app.recovery_command(&release, recovery_clock_ns()).is_err(),
            "batch blocks release dispatch"
        );
        assert!(
            app.correction_loop_command(&binding, false, generation, "session-a")
                .is_err(),
            "batch blocks loop writes"
        );
        assert!(
            app.rtc_model.snapshot().pending.is_none(),
            "checks never submit actions"
        );
        app.update_batch = None;
        app.update_rtc_panels();
        let command = app
            .recovery_command(&release, recovery_clock_ns())
            .expect("the same verified hold survives temporary batch admission loss");
        let request = app.rtc_model.request(command).unwrap();
        app.rtc_model.apply(RtcEvent::Reply {
            generation,
            reply: RtcReply {
                accepted: Some(true),
                id: request.id,
                session_id: Some("session-a".into()),
                state: Some(RtcState::Running),
                response: Ok((
                    RtcOutcome::Observed,
                    RtcResult::PropertiesSet {
                        graph: "fixture".into(),
                        generations: [(
                            "pipewireao-recovery".into(),
                            Some(pipewireao_gui::rtc::RtcGeneration {
                                requested: 10,
                                active: Some(9),
                            }),
                        )]
                        .into(),
                        active_adoption_observed: false,
                    },
                )),
            },
        });
        app.update_rtc_panels();
        for (key, value) in [
            ("state", Text("released".into())),
            ("release-token", Long(3)),
            ("requested-generation", Long(10)),
            ("active-generation", Long(10)),
            ("closure-inhibited", Bool(false)),
            ("close-guarded", Bool(true)),
            ("observation-sequence", Long(45)),
            (
                "observation-monotonic-nanoseconds",
                Long(recovery_clock_ns().unwrap() as i64),
            ),
        ] {
            values.insert(format!("{prefix}{key}"), value);
        }
        read(&mut app, values.clone());
        let close = RtcPanelAction::SetCorrectionLoop {
            binding: binding.clone(),
            generation,
            session_id: "session-a".into(),
            closed: true,
            guard: Some(Box::new(pipewireao_gui::rtc::RecoveryClose {
                owner_instance: 501,
                request_token: 8,
                recovery_generation: 3,
                release_generation: 10,
                controllers: vec![("controller".into(), 4)],
            })),
        };
        assert!(
            app.correction_loop_command(&binding, true, generation, "session-a")
                .is_err()
        );
        assert!(app.recovery_command(&close, recovery_clock_ns()).is_ok());
        let request = app
            .rtc_model
            .request(RtcCommand::PropertiesSet {
                guard: None,
                graph: "fixture".into(),
                values: [("unrelated:gain".into(), Int(1))].into(),
            })
            .unwrap();
        app.rtc_model.apply(RtcEvent::Reply {
            generation,
            reply: RtcReply {
                accepted: Some(true),
                id: request.id,
                session_id: Some("session-a".into()),
                state: Some(RtcState::Running),
                response: Err(pipewireao_gui::rtc::RtcRejection {
                    field: "control".into(),
                    message: "accepted manual update failed".into(),
                }),
            },
        });
        app.reconcile_selected_status();
        app.update_rtc_panels();
        assert!(!app.rtc_model.snapshot().fresh_status);
        assert!(
            app.recovery_command(&close, recovery_clock_ns()).is_err(),
            "stale status blocks Close even with retained proof"
        );
        let request = app.rtc_model.request(RtcCommand::Status).unwrap();
        app.rtc_model.apply(RtcEvent::Reply {
            generation,
            reply: RtcReply {
                accepted: Some(true),
                id: request.id,
                session_id: Some("session-a".into()),
                state: Some(RtcState::Running),
                response: Ok((
                    RtcOutcome::Observed,
                    RtcResult::Status {
                        lifecycle_state: RtcState::Running,
                        running: true,
                        owned_nodes: 0,
                        owned_links: 0,
                        discarded_buffers: 0,
                    },
                )),
            },
        });
        app.reconcile_selected_status();
        app.update_rtc_panels();
        read(&mut app, values);
        assert!(
            app.recovery_command(&close, recovery_clock_ns()).is_ok(),
            "same UUID, owner and binding restore readiness without discarding release proof"
        );
        assert!(
            app.rtc_model.snapshot().pending.is_none(),
            "qualification never submits Close"
        );
    }
}

#[test]
fn explicit_disconnect_and_session_switch_resolve_only_queued_replies() {
    use super::super::rtc_updates::{PreparedUpdate, UpdateBatch};
    use egui_kittest::{Harness, kittest::Queryable as _};
    use pipewireao_gui::{rtc::UpdateProgress, view_panel::PanelContent};

    for switch in [false, true] {
        for receipt in ["missing", "rejected", "accepted", "final"] {
            let (mut app, _) = ready_app();
            let command = RtcCommand::PropertiesSet {
                guard: None,
                graph: "fixture".into(),
                values: [("gain".into(), pipewireao_gui::rtc::RtcScalar::Float(0.1))].into(),
            };
            let mut batch = UpdateBatch::new(
                &app.rtc_model.snapshot(),
                (0..2)
                    .map(|_| PreparedUpdate {
                        command: command.clone(),
                        file: None,
                        binding: None,
                    })
                    .collect(),
            )
            .unwrap();
            assert_eq!(
                batch.observe(&app.rtc_model.snapshot()),
                UpdateProgress::Ready
            );
            let accepted = |request: &pipewireao_gui::rtc::RtcRequest| RtcEvent::Reply {
                generation: request.generation,
                reply: RtcReply {
                    accepted: Some(true),
                    id: request.id.clone(),
                    session_id: request.session_id.clone(),
                    state: Some(RtcState::Running),
                    response: Ok((
                        RtcOutcome::Active,
                        RtcResult::PropertiesSet {
                            graph: "fixture".into(),
                            generations: Default::default(),
                            active_adoption_observed: true,
                        },
                    )),
                },
            };
            let mut request = app.rtc_model.request(command.clone()).unwrap();
            batch.mark_submitted(&request).unwrap();
            if receipt == "final" {
                app.rtc_model.apply(accepted(&request));
                assert_eq!(
                    batch.observe(&app.rtc_model.snapshot()),
                    UpdateProgress::Ready
                );
                request = app.rtc_model.request(command).unwrap();
                batch.mark_submitted(&request).unwrap();
            }
            app.update_batch = Some(batch);
            let mut adapter =
                super::super::rtc_adapter::RtcAdapter::pending_test_adapter(request.generation);
            if receipt != "missing" {
                let mut event = accepted(&request);
                if receipt == "rejected"
                    && let RtcEvent::Reply { reply, .. } = &mut event
                {
                    reply.accepted = Some(false);
                    reply.response = Err(pipewireao_gui::rtc::RtcRejection {
                        field: "gain".into(),
                        message: "Owner rejected gain".into(),
                    });
                }
                adapter.queue_test_event(event);
            }
            app.rtc_session.active = Some(adapter);
            if switch {
                let mut next = app.rtc_selected_session.clone().unwrap();
                next.record.session_id = "87654321-4321-4321-4321-cba987654321".into();
                let mut candidate =
                    crate::rtc_adapter::RtcAdapter::pending_test_adapter(request.generation + 1);
                candidate.queue_test_selection(next.clone());
                app.stage_rtc_selection(Ok(candidate), Some(next.record.clone()));
                assert_eq!(
                    app.rtc_model.snapshot_ref().pending.as_ref(),
                    Some(&request)
                );
                let previous_tab = app.tiles_workspace.as_ref().unwrap().selected_target();
                app.poll_pending_rtc_selection();
                assert_eq!(app.rtc_selected_session.as_ref(), Some(&next));
                assert_eq!(
                    app.tiles_workspace.as_ref().unwrap().selected_target(),
                    previous_tab
                );
            } else {
                app.disconnect();
                assert!(app.rtc_session.active.is_none());
            }
            let snapshot = app.rtc_model.snapshot();
            assert!(!snapshot.fresh_status);
            if switch {
                let status = snapshot.pending.as_ref().expect("initial verification");
                assert_eq!(status.command, RtcCommand::Status);
                assert_ne!(status.generation, request.generation);
                assert!(snapshot.connected);
            } else {
                assert!(snapshot.pending.is_none());
                assert!(!snapshot.connected);
                assert!(app.rtc_queries.is_empty());
            }
            match snapshot.last {
                Some(RtcLastOutcome::Accepted {
                    request: completed, ..
                }) if matches!(receipt, "accepted" | "final") => assert_eq!(completed, request),
                Some(RtcLastOutcome::Unknown {
                    request: unresolved,
                    ..
                }) if receipt == "missing" => assert_eq!(unresolved, request),
                Some(RtcLastOutcome::Rejected {
                    request: rejected, ..
                }) if receipt == "rejected" => assert_eq!(rejected, request),
                other => panic!("switch={switch}, receipt={receipt}: {other:?}"),
            }
            assert!(app.update_batch.is_none());
            let expected = match receipt {
                "accepted" => "1 of 2 operations acknowledged; 1 not sent",
                "final" => "All 2 operations acknowledged",
                _ => "0 of 2 operations acknowledged; 1 not sent",
            };
            let harness = Harness::builder()
                .with_size(egui::vec2(1000.0, 700.0))
                .with_accessibility_check(false)
                .build_ui(|ui| {
                    app.rtc_graph_controls_panel.show_transaction_content(
                        ui,
                        &app.rtc_model.snapshot(),
                        PanelContent::Display,
                        &mut Vec::new(),
                    )
                });
            harness.get_by_label_contains(expected);
        }
    }
}

#[test]
fn failed_candidate_preserves_active_session_and_pending_request() {
    let mut app = PipeWireAoApp::new(crate::tests::example_config(), None, false);
    app.rtc_model.connect_generation(7);
    app.rtc_session.active = Some(crate::rtc_adapter::RtcAdapter::pending_test_adapter(7));
    let request = app.rtc_model.request(RtcCommand::Status).unwrap();
    let before = app.rtc_model.snapshot();
    app.stage_rtc_selection(crate::rtc_adapter::RtcAdapter::start("\0".into(), 8), None);
    assert!(app.rtc_session.selecting());
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(4);
    while app.rtc_session.selecting() {
        app.poll_pending_rtc_selection();
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert_eq!(app.rtc_model.snapshot(), before);
    assert_eq!(
        app.rtc_model.snapshot_ref().pending.as_ref(),
        Some(&request)
    );
    assert!(app.rtc_session.active.is_some());
    assert!(app.rtc_discovery_error.is_some());
}
