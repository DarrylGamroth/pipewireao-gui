//! Resolve cold scientific metadata only behind the existing native session fence.
use super::PipeWireAoApp;
use pipewireao_gui::{operator_view::ConfigLimits, view_panel::ViewPanel};

impl PipeWireAoApp {
    pub(super) fn reconcile_instrument_views(&mut self) {
        if !self.view_document.requires_instrument() {
            return;
        }
        let rtc = self.rtc_model.snapshot_ref();
        let verified = !self.panel_preview
            && rtc.connected
            // Resolve new metadata only after fresh status. Once verified, the
            // immutable geometry remains usable for this exact connection even
            // when a failed operation requires refreshing mutation authority.
            && ((rtc.fresh_status && self.rtc_selected_status_fresh)
                || self.instrument_generation == Some(rtc.generation))
            && self.rtc_session.active.as_ref().is_some_and(|a| a.is_verified())
            && self.rtc_selected_session.as_ref().is_some_and(|selected| {
                rtc.session_id.as_deref() == Some(selected.record.session_id.as_str())
                    && self
                        .session_binding
                        .as_ref()
                        .is_some_and(|binding| binding.label == selected.record.label)
            });
        let generation = verified.then_some(rtc.generation);
        if generation == self.instrument_generation {
            return;
        }
        let requests = self.client_model.stop_observations_for_views(
            self.views
                .iter()
                .filter(|view| view.requires_instrument())
                .map(ViewPanel::id),
        );
        self.submit_requests(requests);
        let resolved = generation.map(|_| {
            self.rtc_session
                .active
                .as_ref()
                .and_then(|adapter| adapter.instrument_definition())
                .unwrap_or_else(|| {
                    Err("The verified RTC endpoint has no instrument definition".into())
                })
                .and_then(|definition| {
                    self.view_document
                        .resolve_instrument(&definition, ConfigLimits::DEFAULT)
                })
        });
        let (document, error) = match resolved {
            Some(Ok(document)) => (document, None),
            Some(Err(error)) => (self.view_document.clone(), Some(error)),
            None => (
                self.view_document.clone(),
                Some(
                    "The RTC session is disconnected or requires fresh native verification".into(),
                ),
            ),
        };
        for mut next in ViewPanel::from_document(&document) {
            if !next.requires_instrument() {
                continue;
            }
            next.set_instrument_error(error.clone());
            if let Some(current) = self.views.iter_mut().find(|view| view.id() == next.id()) {
                if let Some(presentation) = current.presentation() {
                    next.restore_presentation(&presentation);
                }
                *current = next;
            }
        }
        self.instrument_generation = generation;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pipewireao_gui::{
        operator_view::{instrument::InstrumentDefinition, parse_and_validate},
        rtc::*,
    };
    use sha2::{Digest, Sha256};

    fn configuration() -> super::super::view_config::ViewConfig {
        super::super::view_config::ViewConfig {
            document: parse_and_validate(
                r#"
schema_version: 11
session:
  label: "Test session"
  instrument: "owner"
  graphs: ["dm"]
view:
- kind: "deformable_mirror_actuator_map"
  id: "dm"
  title: "Mirror"
  instrument: "mirror"
  native_demanded:
    expected_schema: "demanded"
    units: "µm OPD"
    source:
      node_name: "dm"
      media_name: "demanded"
  native_engineering_offset:
    expected_schema: "pipewireao/dm-offset-opd-um-f32/1"
    units: "µm OPD"
    source:
      node_name: "dm"
      media_name: "offset"
  native_shape_control:
    parameter:
      title: "Offset"
      graph: "dm"
      parameter: "offset"
      shape: [1]
      layout: "column-major"
      schema: "pipewireao/dm-offset-opd-um-f32/1"
      units: "µm OPD"
- kind: time_series
  id: monitor
  title: Demand history
  expected_schema: demanded
  channels: [{index: 0, title: Demand}]
  units: µm OPD
  history_capacity: 64
  source: {node_name: dm, media_name: demanded}
- kind: video_source
  id: camera
  title: Camera
  source: {node_name: dm, media_name: video}
"#,
                ConfigLimits::DEFAULT,
            )
            .unwrap(),
            source: "test".into(),
            error: None,
        }
    }
    fn definition() -> InstrumentDefinition {
        let json = serde_json::json!({"schema_version":2,"id":"owner","calibration_identity":format!("sha256:{}", "a".repeat(64)),"scientific_identity":format!("sha256:{}", "b".repeat(64)),
        "deformable_mirrors":{"mirror":{"layout":{"schema_version":1,"name":"Owner layout","command_order":"Owner order","axis_labels":["column","row"],"grid_shape":[1,1],"command_positions":[[1,1]]},"units":"µm OPD","command_scale_m":1e-6,"limiter":{"kind":"amplitude","lower":[-1.0],"upper":[1.0]},"shape_control":{"bases":[{"id":"piston","name":"Piston","units":"µm OPD","coefficient_limit":0.05,"normalization":"supplied","definition":{"kind":"sampled","artifact_sha256":"a".repeat(64),"modes":[{"name":"Piston","values":[1.0]}]}}]}}},"wavefront_sensors":{}}).to_string();
        InstrumentDefinition::parse(&json, &format!("{:x}", Sha256::digest(json.as_bytes())))
            .unwrap()
    }
    fn verify(
        app: &mut PipeWireAoApp,
        session_id: &str,
        metadata: Option<Result<InstrumentDefinition, String>>,
    ) {
        let generation = app.rtc_model.connect();
        app.rtc_session.active = Some(crate::rtc_adapter::RtcAdapter::pending_test_adapter(
            app.rtc_model.snapshot().generation,
        ));
        app.rtc_session
            .active
            .as_ref()
            .unwrap()
            .set_test_instrument(metadata);
        app.rtc_selected_session = Some(RtcSelectedSession {
            record: RtcSessionRecord {
                label: "Test session".into(),
                session_id: session_id.into(),
                owner_pid: 42,
                incarnation: 1,
                remote: "test".into(),
                node_name: "endpoint".into(),
            },
            global_id: 10,
            object_serial: 20,
            query_token: 1,
            lifecycle: RtcSessionLifecycle::Running,
        });
        let request = app.rtc_model.request(RtcCommand::Status).unwrap();
        app.rtc_model.apply(RtcEvent::Reply {
            generation,
            reply: RtcReply {
                accepted: Some(true),
                id: request.id,
                session_id: Some(session_id.into()),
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
        app.rtc_selected_status_fresh = true;
    }

    #[test]
    fn instrument_replacement_preserves_video_and_chart_observations() {
        use pipewireao_gui::client::{
            AdapterEvent, AdapterRequest, ConnectionGeneration, ConnectionStatus, GraphSnapshot,
            NdArrayElementType, NdArrayFrameSnapshot, NdArrayLayout, NodeIdentity, NodeSnapshot,
            ObservationId, ObservationKind, ObservationState, SampleBytes, SampleSnapshot,
            ViewBinding,
        };

        let mut app = PipeWireAoApp::new(configuration(), None, false);
        verify(&mut app, "one", Some(Ok(definition())));
        app.reconcile_instrument_views();

        let generation = ConnectionGeneration(1);
        let demanded = NodeIdentity::new(generation, 10);
        let offset = NodeIdentity::new(generation, 11);
        let camera = NodeIdentity::new(generation, 12);
        app.client_model.reduce_event(AdapterEvent::Graph {
            generation,
            revision: 1,
            snapshot: GraphSnapshot {
                connection_status: ConnectionStatus::Connected,
                nodes: [
                    (demanded, "demanded"),
                    (offset, "offset"),
                    (camera, "video"),
                ]
                .map(|(source, name)| NodeSnapshot {
                    identity: Some(source),
                    name: "dm".into(),
                    media_name: name.into(),
                    media_class: if source == camera {
                        "Video/Source"
                    } else {
                        "Data/Source"
                    }
                    .into(),
                    ..Default::default()
                })
                .into(),
                ..Default::default()
            },
        });
        let mut intents = Vec::new();
        for view in &mut app.views {
            view.update(app.client_model.snapshot());
            view.request_observations(&mut intents);
        }
        for intent in intents {
            app.client_model.reduce_intent(intent);
        }

        let sample = |source, revision, value: f32| AdapterEvent::Sample {
            generation,
            sample: SampleSnapshot::NdArray(NdArrayFrameSnapshot {
                source,
                sample_revision: revision,
                metadata_records: vec![],
                trigger_classification: None,
                optical_classification: None,
                acquisition: None,
                header: None,
                native_shape: vec![1],
                native_rank: 1,
                rows: 1,
                columns: 1,
                element_type: NdArrayElementType::F32Le,
                layout: NdArrayLayout::ColumnMajor,
                schema: if source == offset {
                    "pipewireao/dm-offset-opd-um-f32/1"
                } else {
                    "demanded"
                }
                .into(),
                bytes: std::sync::Arc::new(SampleBytes::new(value.to_le_bytes().to_vec())),
            }),
        };
        let video = ObservationId::new("camera", ViewBinding::Source);
        app.client_model.reduce_event(AdapterEvent::Sample {
            generation,
            sample: SampleSnapshot::Video(pipewireao_gui::client::VideoFrameSnapshot {
                source: camera,
                sample_revision: 1,
                metadata_records: vec![],
                trigger_classification: None,
                optical_classification: None,
                acquisition: None,
                header: None,
                width: 1,
                height: 1,
                format: pipewireao_gui::client::VideoPixelFormat::Gray8,
                pixels: std::sync::Arc::new(SampleBytes::new(vec![7])),
            }),
        });
        let monitor = ObservationId::new("monitor", ViewBinding::Source);
        let mirror = ObservationId::new("dm", ViewBinding::Demanded);
        let pending = ObservationId::new("dm", ViewBinding::EngineeringOffset);
        let kind = ObservationKind::NdArray;
        app.client_model.reduce_event(sample(demanded, 1, 0.0));
        let before = app.client_model.snapshot();
        assert_eq!(
            before.observation(&monitor, kind).unwrap().state,
            ObservationState::Established
        );
        assert_eq!(
            before.observation(&mirror, kind).unwrap().state,
            ObservationState::Established
        );
        assert_eq!(
            before.observation(&pending, kind).unwrap().state,
            ObservationState::Requested
        );

        verify(&mut app, "two", Some(Ok(definition())));
        app.reconcile_instrument_views();
        let after = app.client_model.snapshot();
        assert_eq!(after.observations.len(), 2);
        assert_eq!(
            after
                .observation(&video, ObservationKind::Video)
                .unwrap()
                .state,
            ObservationState::Established
        );
        assert_eq!(
            after.observation(&monitor, kind).unwrap().state,
            ObservationState::Established
        );
        assert_eq!(after.ndarray_frame(demanded).unwrap().sample_revision, 1);

        // With no adapter attached, the model retains exactly the stops due for submission.
        let stops = app.client_model.reconcile_observations();
        assert_eq!(stops.len(), 2);
        for id in [&mirror, &pending] {
            assert!(stops.iter().any(|request| matches!(request,
                AdapterRequest::StopObservation { observation, kind: ObservationKind::NdArray }
                if observation == id
            )));
        }
        for stop in &stops {
            app.client_model.adapter_submission_succeeded(stop);
        }
        let dm = app.views.iter_mut().find(|view| view.id() == "dm").unwrap();
        dm.update(app.client_model.snapshot());
        let mut intents = Vec::new();
        dm.request_observations(&mut intents);
        for intent in intents {
            app.client_model.reduce_intent(intent);
        }
        let state = |model: &pipewireao_gui::client::ClientModel, id| {
            model.snapshot().observation(id, kind).unwrap().state
        };
        assert_eq!(
            state(&app.client_model, &mirror),
            ObservationState::Requested
        );
        assert_eq!(
            state(&app.client_model, &pending),
            ObservationState::Requested
        );
        app.client_model.reduce_event(sample(demanded, 2, 0.5));
        app.client_model.reduce_event(sample(offset, 3, 0.25));
        assert_eq!(
            state(&app.client_model, &mirror),
            ObservationState::Established
        );
        assert_eq!(
            state(&app.client_model, &pending),
            ObservationState::Established
        );
        let frame = app.client_model.snapshot().ndarray_frame(demanded).unwrap();
        assert_eq!(frame.sample_revision, 2);
        assert_eq!(frame.bytes[..], 0.5_f32.to_le_bytes());
        app.disconnect_rtc();
        assert!(
            app.client_model
                .snapshot()
                .observation(&video, ObservationKind::Video)
                .is_some()
        );
        assert!(
            app.client_model
                .snapshot()
                .observation(&monitor, kind)
                .is_some()
        );
        app.client_model.reduce_event(AdapterEvent::Disconnected {
            generation,
            diagnostic: None,
        });
        let snapshot = app.client_model.snapshot();
        assert!(snapshot.video_frame(camera).is_none());
        assert!(snapshot.ndarray_frame(demanded).is_none());
    }

    #[test]
    fn loop_property_write_preserves_instrument_panels_while_pending() {
        let mut app = PipeWireAoApp::new(configuration(), None, false);
        app.rtc_auto_select = false;
        verify(&mut app, "one", Some(Ok(definition())));
        app.reconcile_instrument_views();
        let generation = app.instrument_generation;
        assert!(app.views[0].dm_shape_control_binding().is_some());
        app.process_rtc_actions(vec![pipewireao_gui::view_panel::RtcPanelAction::Command(
            RtcCommand::PropertiesSet {
                graph: "dm".into(),
                values: [("controller:closed".into(), RtcScalar::Bool(false))].into(),
            },
        )]);
        assert!(app.rtc_model.snapshot().pending.is_some());
        app.reconcile_instrument_views();
        assert_eq!(app.instrument_generation, generation);
        assert!(app.views[0].dm_shape_control_binding().is_some());
        app.disconnect_rtc();
        assert!(app.views[0].dm_shape_control_binding().is_none());
    }

    #[test]
    fn failed_shape_update_retains_verified_geometry_but_requires_status_before_editing() {
        let mut app = PipeWireAoApp::new(configuration(), None, false);
        app.rtc_auto_select = false;
        verify(&mut app, "one", Some(Ok(definition())));
        app.reconcile_instrument_views();
        let generation = app.instrument_generation;
        let command = RtcCommand::Parameter {
            graph: "dm".into(),
            parameter: "offset".into(),
            element_type: "F32_LE".into(),
            dimensions: vec![4],
            schema: "pipewireao/dm-offset-opd-um-f32/1".into(),
            path: "/not-read-by-this-test".into(),
        };
        let request = app.rtc_model.request(command.clone()).unwrap();
        app.rtc_model.apply(RtcEvent::Reply {
            generation: request.generation,
            reply: RtcReply {
                accepted: Some(true),
                id: request.id,
                session_id: Some("one".into()),
                state: Some(RtcState::Running),
                response: Err(RtcRejection {
                    field: "session".into(),
                    message: "parameter action failed".into(),
                }),
            },
        });
        app.rtc_selected_status_fresh = app.rtc_model.snapshot().fresh_status;
        app.reconcile_instrument_views();
        assert_eq!(app.instrument_generation, generation);
        assert!(app.views[0].dm_shape_control_binding().is_some());
        assert!(!app.rtc_model.snapshot().fresh_status);
        assert!(app.rtc_model.request(command).is_err());
        assert!(
            app.views[0]
                .take_dm_control_action(&app.rtc_model.snapshot(), true, 0.0)
                .is_none()
        );
        app.disconnect_rtc();
        assert!(app.views[0].dm_shape_control_binding().is_none());
    }

    #[test]
    fn instrument_controls_require_verified_matching_session_and_drop_on_disconnect_or_replacement()
    {
        let mut app = PipeWireAoApp::new(configuration(), None, false);
        app.rtc_auto_select = false;
        let panel_ids = app
            .panel_choices()
            .into_iter()
            .map(|(id, _)| id)
            .collect::<Vec<_>>();
        assert!(panel_ids.contains(&crate::workspace::PanelTab::View("dm".into())));
        assert!(panel_ids.contains(&crate::workspace::PanelTab::DmOffset("dm".into())));
        assert!(panel_ids.contains(&crate::workspace::PanelTab::DmControl("dm".into())));
        assert!(!panel_ids.contains(&crate::workspace::PanelTab::DmApplied("dm".into())));
        assert!(app.views[0].dm_shape_control_binding().is_none());
        verify(&mut app, "one", Some(Ok(definition())));
        app.rtc_selected_status_fresh = false;
        app.reconcile_instrument_views();
        assert!(app.views[0].dm_shape_control_binding().is_none());
        app.rtc_selected_status_fresh = true;
        // Fresh status alone cannot resolve an owner from a different session label.
        app.rtc_selected_session.as_mut().unwrap().record.label = "different".into();
        app.reconcile_instrument_views();
        assert!(app.views[0].dm_shape_control_binding().is_none());
        app.rtc_selected_session.as_mut().unwrap().record.label = "Test session".into();
        app.reconcile_instrument_views();
        assert!(app.views[0].dm_shape_control_binding().is_some());
        assert_eq!(
            app.panel_choices()
                .into_iter()
                .map(|(id, _)| id)
                .collect::<Vec<_>>(),
            panel_ids
        );
        app.rtc_selected_status_fresh = false;
        app.reconcile_instrument_views();
        assert!(app.views[0].dm_shape_control_binding().is_some());
        app.rtc_selected_status_fresh = true;
        app.reconcile_instrument_views();
        assert!(app.views[0].dm_shape_control_binding().is_some());
        let presentation = app.views[0].presentation().unwrap();
        app.disconnect_rtc();
        assert!(app.views[0].dm_shape_control_binding().is_none());
        assert_eq!(app.views[0].presentation().unwrap(), presentation);
        assert!(
            app.views[0]
                .take_dm_control_action(&app.rtc_model.snapshot(), true, 0.0)
                .is_none()
        );
        verify(&mut app, "two", None);
        app.reconcile_instrument_views();
        assert!(app.views[0].dm_shape_control_binding().is_none());
        // Later metadata must not silently adopt into an already-bound session.
        app.rtc_session
            .active
            .as_ref()
            .unwrap()
            .set_test_instrument(Some(Ok(definition())));
        app.reconcile_instrument_views();
        assert!(app.views[0].dm_shape_control_binding().is_none());
        app.disconnect_rtc();
        verify(
            &mut app,
            "three",
            Some(Err("malformed owner definition".into())),
        );
        app.reconcile_instrument_views();
        assert!(app.views[0].dm_shape_control_binding().is_none());
        app.disconnect_rtc();
        verify(&mut app, "four", Some(Ok(definition())));
        app.reconcile_instrument_views();
        assert!(app.views[0].dm_shape_control_binding().is_some());
    }
}
