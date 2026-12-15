use std::{collections::BTreeMap, sync::Arc};

use super::*;
use crate::operator_view::SourceBinding;

fn source(generation: u64, object: u64) -> NodeIdentity {
    NodeIdentity::new(ConnectionGeneration(generation), object)
}

fn observation(view_id: &str, binding: ViewBinding) -> ObservationId {
    ObservationId::new(view_id, binding)
}

fn exposure_info() -> PropInfoSnapshot {
    PropInfoSnapshot {
        key: PropertyKey::Name("genicam.ExposureTime".into()),
        name: "genicam.ExposureTime".into(),
        display_name: Some("ExposureTime".into()),
        description: None,
        group: None,
        visibility: None,
        shape: PropertyShape::Float {
            storage: FloatStorage::Double,
            constraint: FloatConstraint {
                default: 1000.0,
                minimum: Some(10.0),
                maximum: Some(10_000.0),
                step: Some(1.0),
            },
        },
        writable: true,
        role: PropertyRole::Value,
    }
}

pub(crate) fn graph(generation: u64, object: u64, props_revision: u64) -> AdapterEvent {
    let source = source(generation, object);
    AdapterEvent::Graph {
        generation: ConnectionGeneration(generation),
        revision: props_revision + 1,
        snapshot: GraphSnapshot {
            connection_status: ConnectionStatus::Connected,
            nodes: vec![NodeSnapshot {
                identity: Some(source),
                name: "video-source".into(),
                media_class: "Video/Source".into(),
                media_name: "raw-pixels".into(),
                has_controls: true,
                ..NodeSnapshot::default()
            }],
            controls: vec![SourceControlObservation {
                source,
                prop_info_revision: 1,
                properties: vec![exposure_info()],
                props: Some(PropsObservation {
                    revision: props_revision,
                    kind: PropsObservationKind::CompleteSnapshot,
                    values: BTreeMap::from([(
                        PropertyKey::Name("genicam.ExposureTime".into()),
                        PropertyValue::Float(1000.0),
                    )]),
                }),
                diagnostic: None,
            }],
            ..GraphSnapshot::default()
        },
    }
}

mod engineering;

#[test]
fn reconnect_invalidates_in_flight_work_and_reconciles_desired_observation() {
    let mut model = ClientModel::default();
    model.reduce_event(graph(1, 10, 1));
    let observation = model.reduce_intent(ClientIntent::RequestObservation {
        observation: observation("video", ViewBinding::Source),
        kind: ObservationKind::Video,
        source: source(1, 10),
    });
    assert_eq!(observation.len(), 1);
    let request = model.reduce_intent(ClientIntent::UpdatePropertyDraft {
        source: source(1, 10),
        prop_info_revision: 1,
        base_props_revision: 1,
        key: PropertyKey::Name("genicam.ExposureTime".into()),
        value: PropertyValue::Float(2000.0),
    });
    let request = request[0].request_id().unwrap();
    model.reduce_event(AdapterEvent::RequestStage {
        generation: ConnectionGeneration(1),
        request,
        stage: RequestStage::Submitted,
    });
    model.reduce_event(AdapterEvent::Disconnected {
        generation: ConnectionGeneration(1),
        diagnostic: Some("lost".into()),
    });

    let reconciled = model.reduce_event(graph(2, 20, 1));

    assert_eq!(reconciled.len(), 1);
    assert!(matches!(
        reconciled[0],
        AdapterRequest::RequestObservation {
            source: value, ..
        } if value == source(2, 20)
    ));
    assert!(matches!(
        model.snapshot().retired_requests.last().unwrap().stage,
        RequestStage::Indeterminate { .. }
    ));
}

#[test]
fn failed_observation_submissions_are_retried_deterministically() {
    let mut model = ClientModel::default();
    model.reduce_event(graph(1, 10, 1));
    let intent = ClientIntent::RequestObservation {
        observation: observation("video", ViewBinding::Source),
        kind: ObservationKind::Video,
        source: source(1, 10),
    };
    let first = model.reduce_intent(intent.clone()).pop().unwrap();
    model.adapter_submission_failed(&first, "bounded queue was full");
    assert_eq!(
        model
            .snapshot()
            .observation(
                &observation("video", ViewBinding::Source),
                ObservationKind::Video,
            )
            .unwrap()
            .state,
        ObservationState::Stale
    );
    let retry = model.reconcile_observations().pop().unwrap();
    model.adapter_submission_succeeded(&retry);

    let stop = model
        .reduce_intent(ClientIntent::ClearObservations)
        .pop()
        .unwrap();
    model.adapter_submission_failed(&stop, "bounded queue was full");
    let stop_retry = model.reconcile_observations().pop().unwrap();
    model.adapter_submission_succeeded(&stop_retry);
    assert!(model.reconcile_observations().is_empty());
}

#[test]
fn unavailable_replacement_does_not_abandon_an_established_observation() {
    let mut model = ClientModel::default();
    model.reduce_event(graph(1, 10, 1));
    let id = observation("video", ViewBinding::Source);
    let request = model
        .reduce_intent(ClientIntent::RequestObservation {
            observation: id.clone(),
            kind: ObservationKind::Video,
            source: source(1, 10),
        })
        .pop()
        .unwrap();
    model.adapter_submission_succeeded(&request);

    assert!(
        model
            .reduce_intent(ClientIntent::RequestObservation {
                observation: id.clone(),
                kind: ObservationKind::Video,
                source: source(1, 99),
            })
            .is_empty()
    );
    assert_eq!(
        model
            .snapshot()
            .observation(&id, ObservationKind::Video)
            .unwrap()
            .source,
        source(1, 10)
    );
    assert!(model.reconcile_observations().is_empty());
}

#[test]
fn view_bindings_keep_independent_observation_lifecycles() {
    let mut model = ClientModel::default();
    model.reduce_event(AdapterEvent::Graph {
        generation: ConnectionGeneration(1),
        revision: 1,
        snapshot: GraphSnapshot {
            connection_status: ConnectionStatus::Connected,
            nodes: vec![NodeSnapshot {
                identity: Some(source(1, 20)),
                name: "wavefront-sensor".into(),
                media_class: "Data/Source".into(),
                media_name: "slopes".into(),
                ..NodeSnapshot::default()
            }],
            ..GraphSnapshot::default()
        },
    });
    let layout = observation("wavefront-sensor", ViewBinding::Layout);
    let slopes = observation("wavefront-sensor", ViewBinding::Slopes);

    let layout_request = model.reduce_intent(ClientIntent::RequestObservation {
        observation: layout.clone(),
        kind: ObservationKind::NdArray,
        source: source(1, 20),
    });
    let slopes_request = model.reduce_intent(ClientIntent::RequestObservation {
        observation: slopes.clone(),
        kind: ObservationKind::NdArray,
        source: source(1, 20),
    });

    assert_eq!(layout_request.len(), 1);
    assert_eq!(slopes_request.len(), 1);
    assert_eq!(model.snapshot().observations.len(), 2);
    assert!(
        model
            .snapshot()
            .observation(&layout, ObservationKind::NdArray)
            .is_some()
    );
    assert!(
        model
            .snapshot()
            .observation(&slopes, ObservationKind::NdArray)
            .is_some()
    );

    let stop = model.reduce_intent(ClientIntent::StopObservation {
        observation: layout.clone(),
        kind: ObservationKind::NdArray,
    });
    assert!(matches!(
        stop.as_slice(),
        [AdapterRequest::StopObservation {
            observation,
            ..
        }] if observation == &layout
    ));
    assert!(
        model
            .snapshot()
            .observation(&layout, ObservationKind::NdArray)
            .is_none()
    );
    assert!(
        model
            .snapshot()
            .observation(&slopes, ObservationKind::NdArray)
            .is_some()
    );
}

#[test]
fn source_replacement_starts_unknown_and_retains_a_draft_needing_validation() {
    let mut model = ClientModel::default();
    model.reduce_event(graph(1, 10, 1));
    let key = PropertyKey::Name("genicam.ExposureTime".into());
    let first = model.reduce_intent(ClientIntent::UpdatePropertyDraft {
        source: source(1, 10),
        prop_info_revision: 1,
        base_props_revision: 1,
        key: key.clone(),
        value: PropertyValue::Float(2000.0),
    });
    let request = first[0].request_id().unwrap();
    model.reduce_event(AdapterEvent::RequestStage {
        generation: ConnectionGeneration(1),
        request,
        stage: RequestStage::Submitted,
    });
    model.reduce_intent(ClientIntent::UpdatePropertyDraft {
        source: source(1, 10),
        prop_info_revision: 1,
        base_props_revision: 1,
        key,
        value: PropertyValue::Float(3000.0),
    });

    let replacement = NodeIdentity::with_object_serial(ConnectionGeneration(1), 10, Some(20_010));
    let AdapterEvent::Graph { mut snapshot, .. } = graph(1, 10, 0) else {
        unreachable!();
    };
    snapshot.nodes[0].identity = Some(replacement);
    snapshot.controls[0].source = replacement;
    model.reduce_event(AdapterEvent::Graph {
        generation: ConnectionGeneration(1),
        revision: 3,
        snapshot,
    });

    let property = &model.snapshot().controls[&replacement].properties[0];
    assert_eq!(property.observed, ObservedPropertyValue::Unknown);
    assert_eq!(
        property.draft.as_ref().unwrap().submission_state,
        DraftSubmissionState::NeedsValidation
    );
    assert!(property.in_flight.is_none());
}

#[test]
fn source_commands_allow_only_one_request_awaiting_submission() {
    let mut model = ClientModel::default();
    model.reduce_event(graph(1, 10, 1));
    let intent = ClientIntent::InvokeSourceCommand {
        source: source(1, 10),
        command: SourceCommand::StartAcquisition,
    };
    let first = model.reduce_intent(intent.clone());
    assert_eq!(first.len(), 1);
    assert!(model.reduce_intent(intent.clone()).is_empty());

    model.reduce_event(AdapterEvent::RequestStage {
        generation: ConnectionGeneration(1),
        request: first[0].request_id().unwrap(),
        stage: RequestStage::Submitted,
    });
    assert_eq!(model.reduce_intent(intent).len(), 1);

    model.reduce_event(AdapterEvent::Graph {
        generation: ConnectionGeneration(1),
        revision: 3,
        snapshot: GraphSnapshot {
            connection_status: ConnectionStatus::Connected,
            ..GraphSnapshot::default()
        },
    });
    assert!(model.snapshot().source_command_requests.is_empty());
}

#[test]
fn stale_observations_are_ignored_and_latest_delivery_has_capacity_one() {
    let mut model = ClientModel::default();
    model.reduce_event(graph(1, 10, 1));
    model.reduce_intent(ClientIntent::RequestObservation {
        observation: observation("pixels", ViewBinding::Source),
        source: source(1, 10),
        kind: ObservationKind::Video,
    });
    for sample_revision in [2, 1, 3] {
        model.reduce_event(AdapterEvent::Sample {
            generation: ConnectionGeneration(1),
            sample: SampleSnapshot::Video(VideoFrameSnapshot {
                metadata_records: Vec::new(),
                trigger_classification: None,
                optical_classification: None,
                acquisition: None,
                source: source(1, 10),
                sample_revision,
                header: None,
                width: 1,
                height: 1,
                format: VideoPixelFormat::Gray8,
                pixels: Arc::new(SampleBytes::new(vec![sample_revision as u8])),
            }),
        });
    }
    model.reduce_event(AdapterEvent::Sample {
        generation: ConnectionGeneration(0),
        sample: SampleSnapshot::Video(VideoFrameSnapshot {
            metadata_records: Vec::new(),
            trigger_classification: None,
            optical_classification: None,
            acquisition: None,
            source: source(0, 10),
            sample_revision: 100,
            header: None,
            width: 1,
            height: 1,
            format: VideoPixelFormat::Gray8,
            pixels: Arc::new(SampleBytes::new(vec![100])),
        }),
    });

    let frame = model.snapshot().video_frame(source(1, 10)).unwrap();
    assert_eq!(frame.sample_revision, 3);
    assert_eq!(&**frame.pixels, &[3]);
    assert_eq!(model.snapshot().video_frames.len(), 1);
}

#[test]
fn sparse_props_omissions_do_not_settle_submitted_property_requests() {
    for observed_value in [2000.0, 2500.0] {
        let mut model = ClientModel::default();
        model.reduce_event(graph(1, 10, 1));
        let source = source(1, 10);
        let key = exposure_info().key;
        let first = model.reduce_intent(ClientIntent::UpdatePropertyDraft {
            source,
            prop_info_revision: 1,
            base_props_revision: 1,
            key: key.clone(),
            value: PropertyValue::Float(2000.0),
        });
        let request = first[0].request_id().unwrap();
        model.reduce_event(AdapterEvent::RequestStage {
            generation: ConnectionGeneration(1),
            request,
            stage: RequestStage::Submitted,
        });
        assert!(
            model
                .reduce_intent(ClientIntent::UpdatePropertyDraft {
                    source,
                    prop_info_revision: 1,
                    base_props_revision: 1,
                    key: key.clone(),
                    value: PropertyValue::Float(3000.0),
                })
                .is_empty()
        );

        let AdapterEvent::Graph { mut snapshot, .. } = graph(1, 10, 2) else {
            unreachable!();
        };
        let props = snapshot.controls[0].props.as_mut().unwrap();
        props.kind = PropsObservationKind::SparseUpdate;
        props.values = BTreeMap::from([(
            PropertyKey::Name("genicam.Gain".into()),
            PropertyValue::Float(2.0),
        )]);
        let follow_up = model.reduce_event(AdapterEvent::Graph {
            generation: ConnectionGeneration(1),
            revision: 3,
            snapshot,
        });
        assert!(follow_up.is_empty());
        let control = &model.snapshot().controls[&source];
        assert_eq!(control.props_revision, 2);
        let property = &control.properties[0];
        assert_eq!(
            property.observed,
            ObservedPropertyValue::Value(PropertyValue::Float(1000.0))
        );
        let pending = property.in_flight.as_ref().unwrap();
        assert_eq!(pending.request_id, request);
        assert_eq!(pending.stage, RequestStage::Submitted);
        assert!(property.last_result.is_none());
        assert_eq!(
            property.draft.as_ref().unwrap().value,
            PropertyValue::Float(3000.0)
        );

        let AdapterEvent::Graph { mut snapshot, .. } = graph(1, 10, 3) else {
            unreachable!();
        };
        let props = snapshot.controls[0].props.as_mut().unwrap();
        props.kind = PropsObservationKind::SparseUpdate;
        props
            .values
            .insert(key, PropertyValue::Float(observed_value));
        let follow_up = model.reduce_event(AdapterEvent::Graph {
            generation: ConnectionGeneration(1),
            revision: 4,
            snapshot,
        });
        assert_eq!(follow_up.len(), 1);
        assert_ne!(follow_up[0].request_id(), Some(request));
        let property = &model.snapshot().controls[&source].properties[0];
        assert_eq!(
            property.observed,
            ObservedPropertyValue::Value(PropertyValue::Float(observed_value))
        );
        let result = property.last_result.as_ref().unwrap();
        assert_eq!(result.request_id, request);
        assert_eq!(
            result.stage,
            RequestStage::ObservedAfterSubmission {
                matches_requested: observed_value == 2000.0,
            }
        );
        let pending = property.in_flight.as_ref().unwrap();
        assert_eq!(pending.value, PropertyValue::Float(3000.0));
        assert_eq!(pending.base_props_revision, 3);
        assert_eq!(pending.stage, RequestStage::Requested);
        assert!(property.draft.is_none());
    }
}

#[test]
fn complete_props_omissions_settle_submitted_property_requests_as_unavailable() {
    let mut model = ClientModel::default();
    model.reduce_event(graph(1, 10, 1));
    let source = source(1, 10);
    let first = model.reduce_intent(ClientIntent::UpdatePropertyDraft {
        source,
        prop_info_revision: 1,
        base_props_revision: 1,
        key: exposure_info().key,
        value: PropertyValue::Float(2000.0),
    });
    let request = first[0].request_id().unwrap();
    model.reduce_event(AdapterEvent::RequestStage {
        generation: ConnectionGeneration(1),
        request,
        stage: RequestStage::Submitted,
    });
    let AdapterEvent::Graph { mut snapshot, .. } = graph(1, 10, 2) else {
        unreachable!();
    };
    snapshot.controls[0].props.as_mut().unwrap().values.clear();
    assert!(
        model
            .reduce_event(AdapterEvent::Graph {
                generation: ConnectionGeneration(1),
                revision: 3,
                snapshot,
            })
            .is_empty()
    );
    let property = &model.snapshot().controls[&source].properties[0];
    assert_eq!(property.observed, ObservedPropertyValue::Unavailable);
    assert!(property.in_flight.is_none());
    let result = property.last_result.as_ref().unwrap();
    assert_eq!(result.request_id, request);
    assert_eq!(
        result.stage,
        RequestStage::ObservedAfterSubmission {
            matches_requested: false,
        }
    );
}

#[test]
fn complete_props_remove_values_while_sparse_props_preserve_omissions() {
    let mut model = ClientModel::default();
    model.reduce_event(graph(1, 10, 1));
    let source = source(1, 10);
    let mut sparse = match graph(1, 10, 2) {
        AdapterEvent::Graph { snapshot, .. } => snapshot,
        _ => unreachable!(),
    };
    sparse.controls[0].props.as_mut().unwrap().kind = PropsObservationKind::SparseUpdate;
    sparse.controls[0].props.as_mut().unwrap().values.clear();
    model.reduce_event(AdapterEvent::Graph {
        generation: ConnectionGeneration(1),
        revision: 3,
        snapshot: sparse,
    });
    assert!(matches!(
        model.snapshot().controls[&source].properties[0].observed,
        ObservedPropertyValue::Value(_)
    ));

    let mut complete = match graph(1, 10, 3) {
        AdapterEvent::Graph { snapshot, .. } => snapshot,
        _ => unreachable!(),
    };
    complete.controls[0].props.as_mut().unwrap().values.clear();
    model.reduce_event(AdapterEvent::Graph {
        generation: ConnectionGeneration(1),
        revision: 4,
        snapshot: complete,
    });
    assert_eq!(
        model.snapshot().controls[&source].properties[0].observed,
        ObservedPropertyValue::Unavailable
    );
}

#[test]
fn configured_source_resolution_rejects_ambiguous_compatibility_matches() {
    let binding = SourceBinding {
        optical_classification: None,
        trigger_state: None,
        node_name: "shared-source".into(),
        media_name: "pixels".into(),
    };
    let snapshot = ClientSnapshot {
        nodes: vec![
            NodeSnapshot {
                identity: Some(source(1, 10)),
                name: binding.node_name.clone(),
                media_class: "Video/Source".into(),
                media_name: binding.media_name.clone(),
                ..NodeSnapshot::default()
            },
            NodeSnapshot {
                identity: Some(source(1, 11)),
                name: binding.node_name.clone(),
                media_class: "Video/Source".into(),
                media_name: binding.media_name.clone(),
                ..NodeSnapshot::default()
            },
        ],
        ..ClientSnapshot::default()
    };

    assert!(snapshot.resolve_video_source(&binding).is_none());
}

#[test]
fn source_resolution_uses_exact_node_and_media_names_with_the_expected_class() {
    let binding = SourceBinding {
        optical_classification: None,
        trigger_state: None,
        node_name: "camera:HO / 1".into(),
        media_name: "Détecteur HO image".into(),
    };
    let mut snapshot = ClientSnapshot {
        nodes: vec![NodeSnapshot {
            identity: Some(source(1, 10)),
            name: binding.node_name.clone(),
            media_name: binding.media_name.clone(),
            media_class: "Video/Source".into(),
            ..Default::default()
        }],
        ..Default::default()
    };
    assert_eq!(
        snapshot.resolve_video_source(&binding).unwrap().identity,
        Some(source(1, 10))
    );
    assert!(snapshot.resolve_ndarray_source(&binding).is_none());
    snapshot.nodes[0].media_class = "Data/Source".into();
    assert_eq!(
        snapshot.resolve_ndarray_source(&binding).unwrap().identity,
        Some(source(1, 10))
    );
    assert!(snapshot.resolve_video_source(&binding).is_none());
    for wrong in [
        SourceBinding {
            optical_classification: None,
            trigger_state: None,
            node_name: "camera:HO / 2".into(),
            ..binding.clone()
        },
        SourceBinding {
            optical_classification: None,
            trigger_state: None,
            media_name: "Détecteur HO image ".into(),
            ..binding.clone()
        },
    ] {
        assert!(snapshot.resolve_ndarray_source(&wrong).is_none());
    }
    snapshot.nodes.push(snapshot.nodes[0].clone());
    assert!(snapshot.resolve_ndarray_source(&binding).is_none());
}

#[test]
fn observation_invalidation_clears_old_frames_and_accepts_replacement_stream_revisions() {
    for kind in [ObservationKind::Video, ObservationKind::NdArray] {
        let source = source(1, 10);
        let mut model = ClientModel::default();
        model.reduce_event(graph(1, 10, 1));
        let id = observation("pixels", ViewBinding::Source);
        let requests = model.reduce_intent(ClientIntent::RequestObservation {
            observation: id.clone(),
            kind,
            source,
        });
        assert_eq!(requests.len(), 1);
        let shared_id = observation("shared-pixels", ViewBinding::Source);
        assert_eq!(
            model
                .reduce_intent(ClientIntent::RequestObservation {
                    observation: shared_id.clone(),
                    kind,
                    source,
                })
                .len(),
            1
        );
        let sample = |sample_revision| match kind {
            ObservationKind::Video => SampleSnapshot::Video(VideoFrameSnapshot {
                metadata_records: Vec::new(),
                trigger_classification: None,
                optical_classification: None,
                acquisition: None,
                source,
                sample_revision,
                header: None,
                width: 1,
                height: 1,
                format: VideoPixelFormat::Gray8,
                pixels: Arc::new(SampleBytes::new(vec![sample_revision as u8])),
            }),
            ObservationKind::NdArray => SampleSnapshot::NdArray(NdArrayFrameSnapshot {
                metadata_records: Vec::new(),
                trigger_classification: None,
                optical_classification: None,
                acquisition: None,
                source,
                sample_revision,
                header: None,
                native_shape: vec![1, 1],
                native_rank: 2,
                rows: 1,
                columns: 1,
                element_type: NdArrayElementType::F32Le,
                layout: NdArrayLayout::RowMajor,
                schema: "test/matrix/1".into(),
                bytes: Arc::new(SampleBytes::new(
                    (sample_revision as f32).to_le_bytes().to_vec(),
                )),
            }),
        };
        model.reduce_event(AdapterEvent::Sample {
            generation: ConnectionGeneration(1),
            sample: sample(4),
        });
        assert_eq!(
            model.snapshot().observation(&id, kind).unwrap().state,
            ObservationState::Established
        );

        model.reduce_event(AdapterEvent::ObservationInvalidated {
            generation: ConnectionGeneration(0),
            source: NodeIdentity::new(ConnectionGeneration(0), 10),
            kind,
            diagnostic: Some("stale generation".into()),
        });
        assert_eq!(
            model.snapshot().observation(&id, kind).unwrap().state,
            ObservationState::Established
        );
        assert_eq!(
            model
                .snapshot()
                .observation(&shared_id, kind)
                .unwrap()
                .state,
            ObservationState::Established
        );

        // Source state can stop changing without the observation failing.
        let AdapterEvent::Graph { snapshot, .. } = graph(1, 10, 2) else {
            unreachable!()
        };
        model.reduce_event(AdapterEvent::Graph {
            generation: ConnectionGeneration(1),
            revision: 3,
            snapshot,
        });
        assert_eq!(
            model.snapshot().observation(&id, kind).unwrap().state,
            ObservationState::Established
        );

        model.reduce_event(AdapterEvent::ObservationInvalidated {
            generation: ConnectionGeneration(1),
            source,
            kind,
            diagnostic: Some("sample stream failed".into()),
        });
        assert_eq!(
            model.snapshot().observation(&id, kind).unwrap().state,
            ObservationState::Stale
        );
        assert_eq!(
            model
                .snapshot()
                .observation(&shared_id, kind)
                .unwrap()
                .state,
            ObservationState::Stale
        );
        assert!(match kind {
            ObservationKind::Video => model.snapshot().video_frame(source).is_none(),
            ObservationKind::NdArray => model.snapshot().ndarray_frame(source).is_none(),
        });
        assert!(model.reconcile_observations().is_empty());

        model.reduce_event(AdapterEvent::Sample {
            generation: ConnectionGeneration(1),
            sample: sample(5),
        });
        assert_eq!(
            model.snapshot().observation(&id, kind).unwrap().state,
            ObservationState::Established
        );
        assert_eq!(
            model
                .snapshot()
                .observation(&shared_id, kind)
                .unwrap()
                .state,
            ObservationState::Established
        );
        assert_eq!(
            match kind {
                ObservationKind::Video =>
                    model
                        .snapshot()
                        .video_frame(source)
                        .unwrap()
                        .sample_revision,
                ObservationKind::NdArray =>
                    model
                        .snapshot()
                        .ndarray_frame(source)
                        .unwrap()
                        .sample_revision,
            },
            5
        );
    }
}

#[test]
fn client_info_metadata_tracks_graph_replacement_removal_and_connection_generation() {
    let client = |name: &str| ClientInfoSnapshot {
        id: 12,
        object_serial: Some(301),
        info_properties: Arc::new(BTreeMap::from([("application.name".into(), name.into())])),
    };
    let graph = |generation, revision, clients| AdapterEvent::Graph {
        generation: ConnectionGeneration(generation),
        revision,
        snapshot: GraphSnapshot {
            connection_status: ConnectionStatus::Connected,
            clients,
            ..Default::default()
        },
    };
    let mut model = ClientModel::default();
    model.reduce_event(graph(1, 1, vec![client("Initial")]));
    let retained = model.snapshot().clients[0].clone();
    model.reduce_event(graph(1, 2, vec![client("Updated")]));
    assert_eq!(model.snapshot().clients, vec![client("Updated")]);
    assert_eq!(retained, client("Initial"));
    model.reduce_event(graph(1, 1, vec![client("Stale")]));
    assert_eq!(model.snapshot().clients, vec![client("Updated")]);
    model.reduce_event(graph(1, 3, vec![]));
    assert!(model.snapshot().clients.is_empty());
    model.reduce_event(graph(1, 4, vec![client("Connected")]));
    model.reduce_event(AdapterEvent::Disconnected {
        generation: ConnectionGeneration(1),
        diagnostic: None,
    });
    assert!(model.snapshot().clients.is_empty());
    model.reduce_event(graph(2, 1, vec![]));
    model.reduce_event(graph(1, 5, vec![client("Old connection")]));
    assert!(model.snapshot().clients.is_empty());
    model.reduce_event(graph(2, 2, vec![client("Replacement")]));
    model.reduce_event(graph(3, 1, vec![]));
    assert!(model.snapshot().clients.is_empty());
}

#[test]
fn application_output_streams_are_native_ndarray_candidates() {
    for (class, expected) in [
        ("Data/Source", true),
        ("Stream/Output/Application", true),
        ("Stream/Input/Application", false),
        ("Stream/Output/Audio", false),
        ("Stream/Output/Video", false),
        ("Data/Sink", false),
    ] {
        let node = NodeSnapshot {
            media_class: class.into(),
            ..Default::default()
        };
        assert_eq!(node.is_ndarray_source(), expected, "{class}");
        assert_eq!(
            SourceMatchCriteria::from_node(&node).is_ndarray_source(),
            expected,
            "{class}"
        );
    }
}

#[test]
fn trigger_views_keep_independent_frames_and_clear_on_acquisition_boundaries() {
    use crate::operator_view::TriggerState::{High, Low};
    let mut model = ClientModel::default();
    model.reduce_event(graph(1, 10, 1));
    for trigger_state in [None, Some(Low), Some(High)] {
        model.reduce_intent(ClientIntent::RequestSelectedObservation {
            observation: observation(&format!("trigger-{trigger_state:?}"), ViewBinding::Source),
            source: source(1, 10),
            selection: NdArraySelection {
                optical_classification: None,
                trigger_state,
            },
            port: None,
        });
    }
    let emit = |model: &mut ClientModel,
                revision,
                domain,
                generation,
                sequence,
                trigger_state: Option<crate::operator_view::TriggerState>| {
        let frame = NdArrayFrameSnapshot {
            metadata_records: Vec::new(),
            trigger_classification: trigger_state.map(Into::into),
            optical_classification: None,
            acquisition: Some(SampleAcquisition {
                domain,
                generation,
                sequence,
            }),
            source: source(1, 10),
            sample_revision: revision,
            header: None,
            native_shape: vec![1],
            native_rank: 1,
            rows: 1,
            columns: 1,
            element_type: NdArrayElementType::F32Le,
            layout: NdArrayLayout::RowMajor,
            schema: "test/1".into(),
            bytes: Arc::new(SampleBytes::new(vec![0; 4])),
        };
        model.reduce_event(AdapterEvent::Sample {
            generation: ConnectionGeneration(1),
            sample: SampleSnapshot::NdArray(frame.clone()),
        });
        if let Some(trigger) = trigger_state {
            model.reduce_event(AdapterEvent::SelectedSample {
                generation: ConnectionGeneration(1),
                selection: NdArraySelection {
                    optical_classification: None,
                    trigger_state: Some(trigger),
                },
                frame,
            });
        }
    };
    emit(&mut model, 1, [1; 16], 1, 2, Some(High));
    emit(&mut model, 2, [1; 16], 1, 17, Some(Low)); // gaps and odd/even values carry no phase meaning
    emit(&mut model, 3, [1; 16], 1, 18, None); // mixed or absent does not replace a phase
    assert_eq!(
        model
            .snapshot()
            .ndarray_frame_for(source(1, 10), Some(High))
            .unwrap()
            .sample_revision,
        1
    );
    assert_eq!(
        model
            .snapshot()
            .ndarray_frame_for(source(1, 10), Some(Low))
            .unwrap()
            .sample_revision,
        2
    );
    assert_eq!(
        model
            .snapshot()
            .ndarray_frame(source(1, 10))
            .unwrap()
            .sample_revision,
        3
    );
    emit(&mut model, 4, [1; 16], 2, 1, Some(Low));
    assert!(
        model
            .snapshot()
            .ndarray_frame_for(source(1, 10), Some(High))
            .is_none()
    );
    emit(&mut model, 5, [2; 16], 2, 2, Some(High));
    assert!(
        model
            .snapshot()
            .ndarray_frame_for(source(1, 10), Some(Low))
            .is_none()
    );
    model.reduce_event(AdapterEvent::ObservationInvalidated {
        generation: ConnectionGeneration(1),
        source: source(1, 10),
        kind: ObservationKind::NdArray,
        diagnostic: None,
    });
    assert!(model.snapshot().ndarray_trigger_frames.is_empty());
    emit(&mut model, 6, [2; 16], 2, 3, Some(High));
    model.reduce_event(AdapterEvent::Graph {
        generation: ConnectionGeneration(2),
        revision: 1,
        snapshot: GraphSnapshot::default(),
    });
    assert!(model.snapshot().ndarray_trigger_frames.is_empty());
}

#[test]
fn detector_limit_requires_current_source_or_unique_queue_route() {
    let mut snapshot = ClientSnapshot {
        connection_status: ConnectionStatus::Connected,
        connection_generation: Some(ConnectionGeneration(1)),
        ..Default::default()
    };
    let camera = source(1, 1);
    let output = source(1, 3);
    let property = |value: &str| {
        Arc::new(BTreeMap::from([(
            "pipewireao.detector.max-adu".to_owned(),
            value.to_owned(),
        )]))
    };
    snapshot.nodes.push(NodeSnapshot {
        identity: Some(camera),
        ..Default::default()
    });
    for invalid in ["0", "65536", "12-bit", "+4095", "4095 "] {
        snapshot.nodes[0].info_properties = property(invalid);
        assert_eq!(snapshot.detector_max_adu(camera), None);
    }
    snapshot.nodes[0].info_properties = property("4095");
    let expected = std::num::NonZeroU16::new(4095);
    assert_eq!(snapshot.detector_max_adu(camera), expected);
    assert_eq!(snapshot.detector_max_adu(source(2, 1)), None);
    for (id, class) in [(2, "Data/Sink"), (3, "Data/Source")] {
        snapshot.nodes.push(NodeSnapshot {
            identity: Some(source(1, id)),
            device_api: "pipewireao.queue".into(),
            media_class: class.into(),
            queue_id: "detector-queue".into(),
            client_id: Some(14),
            ..Default::default()
        });
    }
    assert_eq!(snapshot.detector_max_adu(output), None);
    let link = LinkSnapshot {
        id: 4,
        object_serial: None,
        output_node_id: 1,
        output_port_id: 10,
        input_node_id: 2,
        input_port_id: 11,
        state: "active".into(),
    };
    snapshot.links.push(link.clone());
    assert_eq!(snapshot.detector_max_adu(output), expected);
    snapshot.nodes[1].client_id = Some(15);
    assert_eq!(snapshot.detector_max_adu(output), None);
    snapshot.nodes[1].client_id = Some(14);
    snapshot.links.push(LinkSnapshot {
        id: 5,
        output_node_id: 9,
        ..link
    });
    assert_eq!(snapshot.detector_max_adu(output), None);
    snapshot.links.pop();
    snapshot.links[0].state = "error: buffers".into();
    assert_eq!(snapshot.detector_max_adu(output), None);
    snapshot.links[0].state = "unlinked".into();
    assert_eq!(snapshot.detector_max_adu(output), None);
    snapshot.links[0].state = "active".into();
    snapshot.nodes.remove(0);
    assert_eq!(snapshot.detector_max_adu(output), None);
}
