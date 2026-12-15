use super::*;
use std::sync::Arc;

use crate::{
    client::{
        ClientAdapter, ClientIntent, ClientModel, ConnectionGeneration, ConnectionStatus,
        GraphSnapshot, LocalRequestId, NdArrayElementType, NdArrayFrameSnapshot, NdArrayLayout,
        NodeIdentity, NodeSnapshot, ObservationId, ObservationKind, ObservationState, RequestStage,
        SampleBytes, SampleSnapshot, VideoFrameSnapshot, VideoPixelFormat, ViewBinding,
    },
    operator_view::{NdArrayView, OperatorViewSpec, SourceBinding, VideoSourceView},
    view_panel::ViewPanel,
};

#[test]
fn request_delivery_is_bounded() {
    let mut adapter = SimulatedAdapter::new(1);
    let request = AdapterRequest::InvokeSourceCommand {
        request: LocalRequestId(1),
        source: NodeIdentity::new(ConnectionGeneration(1), 10),
        command: crate::client::SourceCommand::StartAcquisition,
    };
    assert!(adapter.submit(request.clone()).is_ok());
    assert!(adapter.submit(request).is_err());
    assert_eq!(adapter.request_count(), 1);
}

#[test]
fn event_order_is_deterministic() {
    let mut adapter = SimulatedAdapter::default();
    for request in [1, 2] {
        adapter.push_event(AdapterEvent::RequestStage {
            generation: ConnectionGeneration(1),
            request: LocalRequestId(request),
            stage: RequestStage::Submitted,
        });
    }
    let events = adapter.poll();
    assert!(matches!(
        events.as_slice(),
        [
            AdapterEvent::RequestStage {
                request: LocalRequestId(1),
                ..
            },
            AdapterEvent::RequestStage {
                request: LocalRequestId(2),
                ..
            }
        ]
    ));
}

#[test]
fn sample_delivery_keeps_only_the_latest_pending_sample() {
    let mut adapter = SimulatedAdapter::default();
    for sample_revision in [2, 1, 3] {
        adapter.push_event(AdapterEvent::Sample {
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

    let events = adapter.poll();
    assert_eq!(events.len(), 1);
    assert!(matches!(
        &events[0],
        AdapterEvent::Sample {
            sample: SampleSnapshot::Video(frame),
            ..
        } if frame.sample_revision == 3 && frame.pixels.len() == 1 && frame.pixels[0] == 3
    ));
}

fn source(generation: u64, object: u64) -> NodeIdentity {
    NodeIdentity::new(ConnectionGeneration(generation), object)
}

fn video_panel(id: &str, node_name: &str, media_name: &str) -> ViewPanel {
    ViewPanel::new(OperatorViewSpec::VideoSource(VideoSourceView {
        overlay: None,
        id: id.into(),
        title: id.into(),
        group: None,
        source: SourceBinding {
            optical_classification: None,
            trigger_state: None,
            node_name: node_name.into(),
            media_name: media_name.into(),
        },
        egui: None,
        ratatui: None,
    }))
}

fn ndarray_panel(id: &str, node_name: &str, media_name: &str) -> ViewPanel {
    ViewPanel::new(OperatorViewSpec::NdArray(NdArrayView {
        detector_max_adu: None,
        plane_name: None,
        expected_schema: None,
        overlay: None,
        id: id.into(),
        title: id.into(),
        group: None,
        source: SourceBinding {
            optical_classification: None,
            trigger_state: None,
            node_name: node_name.into(),
            media_name: media_name.into(),
        },
        egui: None,
        ratatui: None,
    }))
}

fn graph(
    generation: u64,
    revision: u64,
    shared: u64,
    independent: u64,
    matrix: u64,
) -> AdapterEvent {
    AdapterEvent::Graph {
        generation: ConnectionGeneration(generation),
        revision,
        snapshot: GraphSnapshot {
            connection_status: ConnectionStatus::Connected,
            nodes: vec![
                NodeSnapshot {
                    identity: Some(source(generation, shared)),
                    name: "shared-video-source".into(),
                    media_class: "Video/Source".into(),
                    media_name: "shared-pixels".into(),
                    ..NodeSnapshot::default()
                },
                NodeSnapshot {
                    identity: Some(source(generation, independent)),
                    name: "independent-video-source".into(),
                    media_class: "Video/Source".into(),
                    media_name: "independent-pixels".into(),
                    ..NodeSnapshot::default()
                },
                NodeSnapshot {
                    identity: Some(source(generation, matrix)),
                    name: "matrix-source".into(),
                    media_class: "Data/Source".into(),
                    media_name: "matrix".into(),
                    ..NodeSnapshot::default()
                },
            ],
            ..GraphSnapshot::default()
        },
    }
}

fn submit_requests(
    adapter: &mut SimulatedAdapter,
    model: &mut ClientModel,
    requests: Vec<AdapterRequest>,
) {
    for request in requests {
        adapter.submit(request.clone()).unwrap();
        model.adapter_submission_succeeded(&request);
    }
}

fn poll_adapter(adapter: &mut SimulatedAdapter, model: &mut ClientModel) {
    let requests = adapter
        .poll()
        .into_iter()
        .flat_map(|event| model.reduce_event(event))
        .collect();
    submit_requests(adapter, model, requests);
}

fn process_intents(
    adapter: &mut SimulatedAdapter,
    model: &mut ClientModel,
    intents: Vec<ClientIntent>,
) {
    let requests = intents
        .into_iter()
        .flat_map(|intent| model.reduce_intent(intent))
        .collect();
    submit_requests(adapter, model, requests);
}

fn take_requests(adapter: &mut SimulatedAdapter) -> Vec<AdapterRequest> {
    std::iter::from_fn(|| adapter.take_request()).collect()
}

fn observation_source(requests: &[AdapterRequest], view_id: &str) -> Option<Option<NodeIdentity>> {
    requests.iter().find_map(|request| match request {
        AdapterRequest::RequestObservation {
            observation,
            source,
            ..
        } if observation == &ObservationId::new(view_id, ViewBinding::Source) => {
            Some(Some(*source))
        }
        AdapterRequest::StopObservation { observation, .. }
            if observation == &ObservationId::new(view_id, ViewBinding::Source) =>
        {
            Some(None)
        }
        _ => None,
    })
}

#[test]
fn multi_panel_scenario_is_deterministic_across_reconnection() {
    let mut adapter = SimulatedAdapter::new(16);
    let mut model = ClientModel::default();
    let mut panels = vec![
        video_panel("shared-a", "shared-video-source", "shared-pixels"),
        video_panel("shared-b", "shared-video-source", "shared-pixels"),
        video_panel(
            "independent",
            "independent-video-source",
            "independent-pixels",
        ),
        ndarray_panel("matrix", "matrix-source", "matrix"),
    ];

    adapter.push_event(graph(1, 1, 10, 11, 20));
    poll_adapter(&mut adapter, &mut model);
    for panel in &mut panels {
        panel.update(model.snapshot());
    }
    let mut intents = Vec::new();
    for panel in &panels {
        panel.request_observations(&mut intents);
    }
    process_intents(&mut adapter, &mut model, intents);
    let initial = take_requests(&mut adapter);
    assert_eq!(initial.len(), 4);
    assert_eq!(
        observation_source(&initial, "shared-a"),
        Some(Some(source(1, 10)))
    );
    assert_eq!(
        observation_source(&initial, "shared-b"),
        Some(Some(source(1, 10)))
    );
    assert_eq!(
        observation_source(&initial, "independent"),
        Some(Some(source(1, 11)))
    );
    assert_eq!(
        observation_source(&initial, "matrix"),
        Some(Some(source(1, 20)))
    );

    for sample_revision in [2, 1, 3] {
        adapter.push_event(AdapterEvent::Sample {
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
    adapter.push_event(AdapterEvent::Sample {
        generation: ConnectionGeneration(1),
        sample: SampleSnapshot::NdArray(NdArrayFrameSnapshot {
            metadata_records: Vec::new(),
            trigger_classification: None,
            optical_classification: None,
            acquisition: None,
            source: source(1, 20),
            sample_revision: 7,
            header: None,
            native_shape: vec![1, 1],
            native_rank: 2,
            rows: 1,
            columns: 1,
            element_type: NdArrayElementType::F32Le,
            layout: NdArrayLayout::RowMajor,
            schema: "org.pipewireao.test/matrix/1".into(),
            bytes: Arc::new(SampleBytes::new(1.0_f32.to_le_bytes().to_vec())),
        }),
    });
    poll_adapter(&mut adapter, &mut model);
    assert_eq!(
        model
            .snapshot()
            .video_frame(source(1, 10))
            .unwrap()
            .sample_revision,
        3
    );
    assert_eq!(
        model
            .snapshot()
            .observation(
                &ObservationId::new("shared-a", ViewBinding::Source),
                ObservationKind::Video,
            )
            .unwrap()
            .state,
        ObservationState::Established
    );

    let mut hidden = Vec::new();
    panels[1].hide(&mut hidden);
    process_intents(&mut adapter, &mut model, hidden);
    let stopped = take_requests(&mut adapter);
    assert_eq!(stopped.len(), 1);
    assert_eq!(observation_source(&stopped, "shared-b"), Some(None));
    assert!(
        model
            .snapshot()
            .observation(
                &ObservationId::new("shared-a", ViewBinding::Source),
                ObservationKind::Video,
            )
            .is_some()
    );

    let mut reopened = Vec::new();
    panels[1].request_observations(&mut reopened);
    process_intents(&mut adapter, &mut model, reopened);
    let restarted = take_requests(&mut adapter);
    assert_eq!(
        observation_source(&restarted, "shared-b"),
        Some(Some(source(1, 10)))
    );

    adapter.push_event(graph(1, 2, 12, 11, 20));
    poll_adapter(&mut adapter, &mut model);
    let replacement = take_requests(&mut adapter);
    assert_eq!(replacement.len(), 2);
    assert_eq!(
        observation_source(&replacement, "shared-a"),
        Some(Some(source(1, 12)))
    );
    assert_eq!(
        observation_source(&replacement, "shared-b"),
        Some(Some(source(1, 12)))
    );
    for panel in &mut panels {
        panel.update(model.snapshot());
    }

    adapter.push_event(AdapterEvent::Disconnected {
        generation: ConnectionGeneration(1),
        diagnostic: Some("simulated disconnect".into()),
    });
    adapter.push_event(graph(2, 1, 110, 111, 120));
    poll_adapter(&mut adapter, &mut model);
    let reconnected = take_requests(&mut adapter);
    assert_eq!(reconnected.len(), 4);
    assert_eq!(
        observation_source(&reconnected, "shared-a"),
        Some(Some(source(2, 110)))
    );
    assert_eq!(
        observation_source(&reconnected, "shared-b"),
        Some(Some(source(2, 110)))
    );
    assert_eq!(
        observation_source(&reconnected, "independent"),
        Some(Some(source(2, 111)))
    );
    assert_eq!(
        observation_source(&reconnected, "matrix"),
        Some(Some(source(2, 120)))
    );

    for panel in &mut panels {
        panel.update(model.snapshot());
    }
    let mut reconciled = Vec::new();
    for panel in &panels {
        panel.request_observations(&mut reconciled);
    }
    process_intents(&mut adapter, &mut model, reconciled);
    assert!(take_requests(&mut adapter).is_empty());
}

#[test]
fn observation_configuration_does_not_become_a_transport_request() {
    let mut adapter = SimulatedAdapter::new(1);
    adapter
        .configure(AdapterConfiguration {
            selected_inspector: Some(NodeIdentity::with_object_serial(
                ConnectionGeneration(7),
                42,
                Some(100),
            )),
            rtc_control_graphs: vec!["rtc.graph".into()],
            rtc_controls_enabled: true,
        })
        .unwrap();
    assert_eq!(adapter.request_count(), 0);
    assert!(!adapter.capabilities().live_update_rate);
    assert!(
        adapter
            .set_update_rate(std::time::Duration::from_millis(50))
            .is_err()
    );
}
