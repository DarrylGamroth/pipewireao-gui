use super::*;
use crate::test_ui::HeadlessContext as _;
use std::{
    collections::VecDeque,
    path::PathBuf,
    process::{Child, ChildStdin, Command, Stdio},
    thread,
    time::Instant,
};

use pipewireao_gui::{
    client::{
        ClientIntent, ClientModel, ClientSnapshot, NodeIdentity, ObservationId, ObservationState,
        ViewBinding,
    },
    operator_view::{NdArrayView, OperatorViewSpec, SourceBinding, VideoSourceView},
    view_panel::ViewPanel,
};

#[test]
fn malformed_props_cannot_hide_an_invalid_catalog_with_node_information() {
    use pipewire::spa::pod::{Object, Property, Value, serialize::PodSerializer};
    use pipewireao_gui::client::{NDARRAY_CHANNELS_PROPERTY, ObservedPropertyValue};
    let description = serde_json::json!({"version":1,"outputs":[{
        "port":"out","schema":"owner/scalars/1","element_type":18,"layout":1,
        "shape":[1],"channels":[{"name":"value","index":0,"title":"Value","units":null}]
    }]})
    .to_string();
    let value = Value::Object(Object {
        type_: spa::sys::SPA_TYPE_OBJECT_Props,
        id: spa::sys::SPA_PARAM_Props,
        properties: vec![Property::new(
            spa::sys::SPA_PROP_params,
            Value::Struct(vec![
                Value::String(NDARRAY_CHANNELS_PROPERTY.into()),
                Value::Int(1),
                Value::String("dangling".into()),
            ]),
        )],
    });
    let bytes = PodSerializer::serialize(std::io::Cursor::new(Vec::new()), &value)
        .unwrap()
        .0
        .into_inner();
    let native = pipewire_worker::NodeSnapshot {
        id: 10,
        object_serial: Some(100),
        props_revision: 1,
        props: Arc::new(vec![(0, bytes)]),
        info_properties: Arc::new(BTreeMap::from([(
            NDARRAY_CHANNELS_PROPERTY.into(),
            description.clone(),
        )])),
        ..Default::default()
    };
    let mut diagnostic = None;
    let projected = NativeAdapter::project_node(1, &native, &mut Vec::new(), &mut diagnostic);
    assert!(diagnostic.is_some());
    assert_eq!(
        projected.info_properties[NDARRAY_CHANNELS_PROPERTY],
        description
    );
    assert_eq!(
        projected
            .props_params
            .as_ref()
            .and_then(|values| values.get(NDARRAY_CHANNELS_PROPERTY)),
        Some(&ObservedPropertyValue::Unavailable)
    );
}

#[test]
fn bound_node_info_updates_reach_owned_graph_presentation() {
    use pipewireao_gui::{
        graph_panel::GraphPanel,
        view_panel::{PanelContent, ViewPanelOptions},
    };
    let mut adapter = NativeAdapter {
        worker: PipeWireWorker::for_test(),
        last_graph: None,
        last_video_revision: BTreeMap::new(),
        last_ndarray_revision: BTreeMap::new(),
        last_selected_revision: BTreeMap::new(),
        last_group_revision: BTreeMap::new(),
        property_error_revisions: BTreeMap::new(),
        disconnected_emitted: false,
        profile: None,
    };
    let mut native = pipewire_worker::GraphSnapshot {
        generation: 7,
        revision: 1,
        connection_status: pipewire_worker::ConnectionStatus::Connected,
        nodes: [11, 12]
            .into_iter()
            .map(|id| pipewire_worker::NodeSnapshot {
                id,
                object_serial: Some(u64::from(id) + 100),
                name: format!("exact-machine-name-{id}"),
                media_class: "Registry/RetainedClass".into(),
                info_properties_received: true,
                info_properties: Arc::new(BTreeMap::from([
                    (
                        "node.description".into(),
                        format!("Published endpoint {id}"),
                    ),
                    (
                        "pipewireao.graph.group.id".into(),
                        "bound-info-only-id".into(),
                    ),
                    (
                        "pipewireao.graph.group.name".into(),
                        "Unknown plugin group".into(),
                    ),
                    ("pipewireao.graph.group.class".into(), "Owner class".into()),
                ])),
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    };
    let mut model = ClientModel::default();
    model.reduce_event(adapter.graph_event(&native).unwrap());
    let retained = model.snapshot().clone();
    let context = egui::Context::default();
    let mut panel = GraphPanel::default();
    let paint = |panel: &mut GraphPanel, snapshot: &ClientSnapshot| {
        context
            .run_test_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1200.0, 800.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    panel.show_content(
                        ui,
                        snapshot,
                        ViewPanelOptions {
                            content: PanelContent::Display,
                            show_tooltips: false,
                            direct_engineering_access: false,
                        },
                        &mut Vec::new(),
                    )
                },
            )
            .shapes
            .into_iter()
            .filter_map(|shape| {
                if let egui::Shape::Text(text) = shape.shape {
                    Some(text.galley.text().to_owned())
                } else {
                    None
                }
            })
            .collect::<Vec<_>>()
    };
    let grouped = paint(&mut panel, model.snapshot());
    for expected in ["Unknown plugin group", "Owner class", "11 / 12"] {
        assert!(
            grouped.iter().any(|text| text == expected),
            "missing {expected}: {grouped:?}"
        );
    }
    // A later bound-info update removes the declaration. The owned old snapshot
    // remains valid, while the next revision renders the new description.
    native.revision += 1;
    for node in &mut native.nodes {
        node.info_properties = Arc::new(BTreeMap::from([
            (
                "node.description".into(),
                format!("Updated endpoint {}", node.id),
            ),
            ("media.category".into(), "Published category".into()),
        ]));
    }
    model.reduce_event(adapter.graph_event(&native).unwrap());
    let expanded = paint(&mut panel, model.snapshot());
    assert!(!expanded.iter().any(|text| text == "Unknown plugin group"));
    for expected in [
        "Updated endpoint 11",
        "Updated endpoint 12",
        "Published category",
    ] {
        assert!(
            expanded.iter().any(|text| text == expected),
            "missing {expected}: {expanded:?}"
        );
    }
    assert_eq!(
        retained.nodes[0].info_properties["node.description"],
        "Published endpoint 11"
    );
    assert_eq!(
        model.snapshot().nodes[0].identity,
        retained.nodes[0].identity
    );
    assert_eq!(model.snapshot().nodes[0].name, "exact-machine-name-11");
}

const VIDEO_NODE: &str = "gui-observation-video-queue-output";
const VIDEO_MEDIA_NAME: &str = "raw-video-frame";
const NDARRAY_NODE: &str = "gui-observation-ndarray-queue-output";
const NDARRAY_MEDIA_NAME: &str = "raw-detector-pixels";
const WAIT_TIMEOUT: Duration = Duration::from_secs(12);

struct ObservationFixture {
    child: Option<Child>,
    stdin: Option<ChildStdin>,
}

impl ObservationFixture {
    fn start(remote: &str, width: u32, height: u32) -> Result<Self, String> {
        let repository = crate::repository_root();
        let mut command = Command::new("julia");
        command
            .current_dir(&repository)
            .arg("--startup-file=no")
            .arg("--project=scripts")
            .arg("scripts/run_observation_test_graph.jl")
            .arg("--remote")
            .arg(remote)
            .arg("--width")
            .arg(width.to_string())
            .arg("--height")
            .arg(height.to_string());
        if std::env::var_os("PIPEWIREAO_GUI_TEST_INSTALLED_PLUGINS").is_some() {
            command.arg("--installed-plugins");
        }
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|error| format!("could not start Julia observation fixture: {error}"))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| "Julia observation fixture has no standard input".to_owned())?;
        Ok(Self {
            child: Some(child),
            stdin: Some(stdin),
        })
    }

    fn ensure_running(&mut self) -> Result<(), String> {
        let Some(child) = self.child.as_mut() else {
            return Err("Julia observation fixture is not running".into());
        };
        let status = child
            .try_wait()
            .map_err(|error| format!("could not inspect Julia observation fixture: {error}"))?;
        if let Some(status) = status {
            self.child = None;
            return Err(format!(
                "Julia observation fixture exited before the test completed: {status}"
            ));
        }
        Ok(())
    }

    fn stop(&mut self) -> Result<(), String> {
        self.stdin.take();
        let Some(mut child) = self.child.take() else {
            return Ok(());
        };
        let deadline = Instant::now() + WAIT_TIMEOUT;
        loop {
            if let Some(status) = child
                .try_wait()
                .map_err(|error| format!("could not wait for Julia observation fixture: {error}"))?
            {
                return status
                    .success()
                    .then_some(())
                    .ok_or_else(|| format!("Julia observation fixture exited with {status}"));
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                return Err("timed out stopping Julia observation fixture".into());
            }
            thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for ObservationFixture {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

fn video_panel(id: &str) -> ViewPanel {
    ViewPanel::new(OperatorViewSpec::VideoSource(VideoSourceView {
        overlay: None,
        id: id.into(),
        title: id.into(),
        group: None,
        source: SourceBinding {
            optical_classification: None,
            trigger_state: None,
            node_name: VIDEO_NODE.into(),
            media_name: VIDEO_MEDIA_NAME.into(),
        },
        egui: None,
        ratatui: None,
    }))
}

fn ndarray_panel(id: &str) -> ViewPanel {
    ndarray_source_panel(id, NDARRAY_NODE, NDARRAY_MEDIA_NAME)
}
fn ndarray_source_panel(id: &str, name: &str, media: &str) -> ViewPanel {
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
            node_name: name.into(),
            media_name: media.into(),
        },
        egui: None,
        ratatui: None,
    }))
}

fn submit_requests(
    adapter: &mut NativeAdapter,
    model: &mut ClientModel,
    requests: impl IntoIterator<Item = AdapterRequest>,
) {
    let mut pending = requests.into_iter().collect::<VecDeque<_>>();
    while let Some(request) = pending.pop_front() {
        match adapter.submit(request.clone()) {
            Ok(()) => model.adapter_submission_succeeded(&request),
            Err(reason) => {
                pending.extend(model.adapter_submission_failed(&request, reason));
            }
        }
    }
}

fn poll_adapter(adapter: &mut NativeAdapter, model: &mut ClientModel) {
    let requests = adapter
        .poll()
        .into_iter()
        .flat_map(|event| model.reduce_event(event))
        .collect::<Vec<_>>();
    submit_requests(adapter, model, requests);
}

fn process_intents(
    adapter: &mut NativeAdapter,
    model: &mut ClientModel,
    intents: impl IntoIterator<Item = ClientIntent>,
) {
    let requests = intents
        .into_iter()
        .flat_map(|intent| model.reduce_intent(intent))
        .collect::<Vec<_>>();
    submit_requests(adapter, model, requests);
}

fn wait_for_snapshot(
    adapter: &mut NativeAdapter,
    model: &mut ClientModel,
    description: &str,
    mut ready: impl FnMut(&ClientSnapshot) -> bool,
) -> Result<(), String> {
    let deadline = Instant::now() + WAIT_TIMEOUT;
    loop {
        poll_adapter(adapter, model);
        if ready(model.snapshot()) {
            return Ok(());
        }
        if Instant::now() >= deadline {
            let nodes = model
                .snapshot()
                .nodes
                .iter()
                .map(|node| format!("{}:{}", node.name, node.state))
                .collect::<Vec<_>>()
                .join(", ");
            let links = model
                .snapshot()
                .links
                .iter()
                .map(|link| {
                    format!(
                        "{}->{}:{}",
                        link.output_node_id, link.input_node_id, link.state
                    )
                })
                .collect::<Vec<_>>()
                .join(", ");
            let video = node_identity(model.snapshot(), VIDEO_NODE)
                .and_then(|source| model.snapshot().video_frame(source))
                .map(|frame| (frame.width, frame.height, frame.sample_revision));
            let ndarray = node_identity(model.snapshot(), NDARRAY_NODE)
                .and_then(|source| model.snapshot().ndarray_frame(source))
                .map(|frame| ([frame.rows, frame.columns], frame.sample_revision));
            return Err(format!(
                "timed out waiting for {description}; nodes=[{nodes}], links=[{links}], \
                 observations={:?}, video={video:?}, ndarray={ndarray:?}, diagnostic={:?}",
                model.snapshot().observations,
                model.snapshot().diagnostic
            ));
        }
        thread::sleep(Duration::from_millis(20));
    }
}

fn node_identity(snapshot: &ClientSnapshot, name: &str) -> Option<NodeIdentity> {
    snapshot
        .nodes
        .iter()
        .find(|node| node.name == name)
        .and_then(|node| node.identity)
}

fn observation_established(
    snapshot: &ClientSnapshot,
    view_id: &str,
    kind: ObservationKind,
) -> bool {
    snapshot
        .observation(&ObservationId::new(view_id, ViewBinding::Source), kind)
        .is_some_and(|observation| observation.state == ObservationState::Established)
}

fn all_observations_established(snapshot: &ClientSnapshot) -> bool {
    observation_established(snapshot, "video-a", ObservationKind::Video)
        && observation_established(snapshot, "video-b", ObservationKind::Video)
        && observation_established(snapshot, "matrix", ObservationKind::NdArray)
}

fn observations_match_fixture(snapshot: &ClientSnapshot, width: u32, height: u32) -> bool {
    let Some(video) = node_identity(snapshot, VIDEO_NODE) else {
        return false;
    };
    let Some(ndarray) = node_identity(snapshot, NDARRAY_NODE) else {
        return false;
    };
    all_observations_established(snapshot)
        && snapshot
            .video_frame(video)
            .is_some_and(|frame| (frame.width, frame.height) == (width, height))
        && snapshot
            .ndarray_frame(ndarray)
            // The FITS source's negotiated matrix shape is [width, height]
            // with column-major storage. Preserve that ordered shape; it is
            // not interchangeable with the raw-video extent.
            .is_some_and(|frame| [frame.rows, frame.columns] == [width, height])
}

fn prepare_fixture_observations(
    snapshot: &ClientSnapshot,
    panels: &mut [ViewPanel; 3],
    intents: &mut Vec<ClientIntent>,
) -> bool {
    intents.clear();
    if snapshot.connection_status != ConnectionStatus::Connected {
        return false;
    }
    // A registry global can identify a node before NodeInfo supplies its media name.
    for panel in panels.iter_mut() {
        panel.update(snapshot);
        panel.request_observations(intents);
    }
    intents.len() == panels.len()
        && intents
            .iter()
            .all(|intent| matches!(intent, ClientIntent::RequestObservation { .. }))
}

#[test]
fn fixture_waits_for_ndarray_source_metadata() {
    let video = NodeIdentity {
        connection_generation: ConnectionGeneration(1),
        object_id: 39,
        object_serial: Some(40),
    };
    let ndarray = NodeIdentity {
        object_id: 43,
        object_serial: Some(44),
        ..video
    };
    let mut snapshot = ClientSnapshot::default();
    snapshot.connection_status = ConnectionStatus::Connected;
    snapshot.nodes = vec![
        NodeSnapshot {
            identity: Some(video),
            name: VIDEO_NODE.into(),
            media_class: "Video/Source".into(),
            media_name: VIDEO_MEDIA_NAME.into(),
            ..Default::default()
        },
        NodeSnapshot {
            identity: Some(ndarray),
            name: NDARRAY_NODE.into(),
            media_class: "Data/Source".into(),
            ..Default::default()
        },
    ];
    let mut panels = [
        video_panel("video-a"),
        video_panel("video-b"),
        ndarray_panel("matrix"),
    ];
    let mut intents = Vec::new();
    assert!(!prepare_fixture_observations(
        &snapshot,
        &mut panels,
        &mut intents
    ));

    snapshot.nodes[1].media_name = NDARRAY_MEDIA_NAME.into();
    assert!(prepare_fixture_observations(
        &snapshot,
        &mut panels,
        &mut intents
    ));
    assert!(matches!(
        intents.as_slice(),
        [
            ClientIntent::RequestObservation { source: first, kind: ObservationKind::Video, .. },
            ClientIntent::RequestObservation { source: second, kind: ObservationKind::Video, .. },
            ClientIntent::RequestObservation { source: matrix, kind: ObservationKind::NdArray, .. },
        ] if *first == video && *second == video && *matrix == ndarray
    ));
}

fn establish_observations(
    adapter: &mut NativeAdapter,
    model: &mut ClientModel,
    panels: &mut [ViewPanel; 3],
    dimensions: (u32, u32),
) -> Result<(), String> {
    let mut intents = Vec::new();
    wait_for_snapshot(
        adapter,
        model,
        "the fixture observation bindings",
        |snapshot| prepare_fixture_observations(snapshot, panels, &mut intents),
    )?;
    process_intents(adapter, model, intents);
    wait_for_snapshot(
        adapter,
        model,
        "shared video and ndarray observations",
        |snapshot| observations_match_fixture(snapshot, dimensions.0, dimensions.1),
    )
}

fn verify_latest_sample_delivery(
    adapter: &mut NativeAdapter,
    model: &mut ClientModel,
) -> Result<NodeIdentity, String> {
    let video = node_identity(model.snapshot(), VIDEO_NODE)
        .ok_or_else(|| "video observation node disappeared".to_owned())?;
    let video_node_id = u32::try_from(video.object_id)
        .map_err(|_| "video observation node ID exceeds u32".to_owned())?;
    let first_sample_revision = adapter
        .worker
        .video_frame(video_node_id)
        .ok_or_else(|| "native worker has no video sample".to_owned())?
        .sample_revision;
    let deadline = Instant::now() + WAIT_TIMEOUT;
    let latest_worker_revision = loop {
        let latest = adapter
            .worker
            .video_frame(video_node_id)
            .ok_or_else(|| "native worker lost its video sample".to_owned())?;
        if latest.sample_revision >= first_sample_revision + 3 {
            break latest.sample_revision;
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "native worker did not advance while client polling was stalled; diagnostic: {:?}",
                adapter.worker.snapshot().diagnostic
            ));
        }
        thread::sleep(Duration::from_millis(20));
    };
    let events = adapter.poll();
    let delivered_revisions = events
        .iter()
        .filter_map(|event| match event {
            AdapterEvent::Sample {
                sample: SampleSnapshot::Video(frame),
                ..
            } if frame.source == video => Some(frame.sample_revision),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(delivered_revisions.len(), 1);
    assert!(delivered_revisions[0] >= latest_worker_revision);
    let requests = events
        .into_iter()
        .flat_map(|event| model.reduce_event(event))
        .collect::<Vec<_>>();
    submit_requests(adapter, model, requests);
    Ok(video)
}

fn verify_shared_panel_hide_and_reopen(
    adapter: &mut NativeAdapter,
    model: &mut ClientModel,
    panel: &mut ViewPanel,
    video: NodeIdentity,
) -> Result<(), String> {
    let revision_before_hide = model
        .snapshot()
        .video_frame(video)
        .ok_or_else(|| "client has no video sample before panel hide".to_owned())?
        .sample_revision;
    let mut hide = Vec::new();
    panel.hide(&mut hide);
    process_intents(adapter, model, hide);
    assert!(
        model
            .snapshot()
            .observation(
                &ObservationId::new("video-b", ViewBinding::Source),
                ObservationKind::Video,
            )
            .is_none()
    );
    assert!(observation_established(
        model.snapshot(),
        "video-a",
        ObservationKind::Video,
    ));
    wait_for_snapshot(
        adapter,
        model,
        "the remaining shared-source panel to receive a newer sample",
        |snapshot| {
            snapshot
                .video_frame(video)
                .is_some_and(|frame| frame.sample_revision > revision_before_hide)
        },
    )?;
    let mut reopen = Vec::new();
    panel.request_observations(&mut reopen);
    process_intents(adapter, model, reopen);
    wait_for_snapshot(
        adapter,
        model,
        "the reopened shared-source panel",
        |snapshot| observation_established(snapshot, "video-b", ObservationKind::Video),
    )
}

fn verify_last_subscriber_reopen(
    adapter: &mut NativeAdapter,
    model: &mut ClientModel,
    panels: &mut [ViewPanel; 3],
) -> Result<(), String> {
    let video = node_identity(model.snapshot(), VIDEO_NODE)
        .ok_or_else(|| "video source disappeared before stream recreation".to_owned())?;
    let previous_video_revision = model
        .snapshot()
        .video_frame(video)
        .ok_or_else(|| "video frame missing before stream recreation".to_owned())?
        .sample_revision;
    let mut hide = Vec::new();
    panels[0].hide(&mut hide);
    panels[1].hide(&mut hide);
    process_intents(adapter, model, hide);
    wait_for_snapshot(
        adapter,
        model,
        "last video subscriber retirement",
        |snapshot| snapshot.video_frame(video).is_none(),
    )?;
    assert_eq!(node_identity(model.snapshot(), VIDEO_NODE), Some(video));
    let mut reopen = Vec::new();
    panels[0].request_observations(&mut reopen);
    process_intents(adapter, model, reopen);
    wait_for_snapshot(
        adapter,
        model,
        "first replacement video frame",
        |snapshot| {
            snapshot.video_frame(video).is_some_and(|frame| {
                frame.sample_revision > previous_video_revision
                    && observation_established(snapshot, "video-a", ObservationKind::Video)
            })
        },
    )?;
    let mut reopen = Vec::new();
    panels[1].request_observations(&mut reopen);
    process_intents(adapter, model, reopen);
    wait_for_snapshot(
        adapter,
        model,
        "shared replacement video observation",
        |snapshot| observation_established(snapshot, "video-b", ObservationKind::Video),
    )?;

    let ndarray = node_identity(model.snapshot(), NDARRAY_NODE)
        .ok_or_else(|| "ndarray source disappeared before stream recreation".to_owned())?;
    let previous_ndarray_revision = model
        .snapshot()
        .ndarray_frame(ndarray)
        .ok_or_else(|| "ndarray frame missing before stream recreation".to_owned())?
        .sample_revision;
    let mut hide = Vec::new();
    panels[2].hide(&mut hide);
    process_intents(adapter, model, hide);
    wait_for_snapshot(
        adapter,
        model,
        "last ndarray subscriber retirement",
        |snapshot| snapshot.ndarray_frame(ndarray).is_none(),
    )?;
    assert_eq!(node_identity(model.snapshot(), NDARRAY_NODE), Some(ndarray));
    let mut reopen = Vec::new();
    panels[2].request_observations(&mut reopen);
    process_intents(adapter, model, reopen);
    wait_for_snapshot(
        adapter,
        model,
        "first replacement ndarray frame",
        |snapshot| {
            snapshot.ndarray_frame(ndarray).is_some_and(|frame| {
                frame.sample_revision > previous_ndarray_revision
                    && observation_established(snapshot, "matrix", ObservationKind::NdArray)
            })
        },
    )
}

fn replace_observation_fixture(
    fixture: &mut ObservationFixture,
    remote: &str,
    adapter: &mut NativeAdapter,
    model: &mut ClientModel,
    panels: &mut [ViewPanel; 3],
    previous_video: NodeIdentity,
    dimensions: (u32, u32),
) -> Result<ObservationFixture, String> {
    fixture.stop()?;
    wait_for_snapshot(adapter, model, "fixture node removal", |snapshot| {
        node_identity(snapshot, VIDEO_NODE).is_none()
            && node_identity(snapshot, NDARRAY_NODE).is_none()
    })?;

    let mut replacement = ObservationFixture::start(remote, dimensions.0, dimensions.1)?;
    wait_for_snapshot(
        adapter,
        model,
        "replacement sources and negotiated dimensions",
        |snapshot| {
            let Some(video) = node_identity(snapshot, VIDEO_NODE) else {
                return false;
            };
            video != previous_video
                && observations_match_fixture(snapshot, dimensions.0, dimensions.1)
        },
    )?;
    replacement.ensure_running()?;
    for panel in &mut *panels {
        panel.update(model.snapshot());
    }
    let mut intents = Vec::new();
    for panel in &*panels {
        panel.request_observations(&mut intents);
    }
    process_intents(adapter, model, intents);
    assert!(all_observations_established(model.snapshot()));
    Ok(replacement)
}

fn reconnect_adapter(
    adapter: NativeAdapter,
    remote: &str,
    model: &mut ClientModel,
    expected_video: NodeIdentity,
    dimensions: (u32, u32),
) -> Result<NativeAdapter, String> {
    let generation = model
        .snapshot()
        .connection_generation
        .ok_or_else(|| "client has no adapter connection".to_owned())?;
    model.reduce_event(AdapterEvent::Disconnected {
        generation,
        diagnostic: Some("test adapter restart".into()),
    });
    drop(adapter);

    let mut reconnected = NativeAdapter::start(Arc::new(|| {}), remote.to_owned())?;
    reconnected.set_update_rate(Duration::from_millis(20))?;
    wait_for_snapshot(
        &mut reconnected,
        model,
        "observation reconciliation after adapter reconnection",
        |snapshot| {
            let Some(current) = node_identity(snapshot, VIDEO_NODE) else {
                return false;
            };
            current.connection_generation != generation
                && current.object_id == expected_video.object_id
                && current.object_serial == expected_video.object_serial
                && observations_match_fixture(snapshot, dimensions.0, dimensions.1)
        },
    )?;
    Ok(reconnected)
}

#[test]
#[ignore = "requires an existing local PipeWireAO daemon and built FITS/queue plugins"]
fn native_observation_lifecycle() -> Result<(), String> {
    let remote = std::env::var("PIPEWIREAO_REMOTE").unwrap_or_else(|_| "pipewire-ao-0".into());
    let mut fixture = ObservationFixture::start(&remote, 16, 12)?;
    let mut adapter = NativeAdapter::start(Arc::new(|| {}), remote.clone())?;
    adapter.set_update_rate(Duration::from_millis(20))?;
    let mut model = ClientModel::default();
    let mut panels = [
        video_panel("video-a"),
        video_panel("video-b"),
        ndarray_panel("matrix"),
    ];
    establish_observations(&mut adapter, &mut model, &mut panels, (16, 12))?;
    fixture.ensure_running()?;
    let video = verify_latest_sample_delivery(&mut adapter, &mut model)?;
    verify_shared_panel_hide_and_reopen(&mut adapter, &mut model, &mut panels[1], video)?;
    verify_last_subscriber_reopen(&mut adapter, &mut model, &mut panels)?;
    let retained = Arc::clone(
        &model
            .snapshot()
            .video_frame(video)
            .ok_or_else(|| "client has no retained video sample".to_owned())?
            .pixels,
    );
    let retained_bytes = retained.to_vec();
    let mut replacement_fixture = replace_observation_fixture(
        &mut fixture,
        &remote,
        &mut adapter,
        &mut model,
        &mut panels,
        video,
        (9, 2),
    )?;
    assert_eq!(&retained[..], retained_bytes.as_slice());
    // The two-column replacement qualifies for telemetry. Let the owner
    // collect multiple measurements between UI polls, then verify that a
    // single live event can seed history without a second observation.
    let deadline = Instant::now() + WAIT_TIMEOUT;
    loop {
        thread::sleep(Duration::from_millis(200));
        let events = adapter.poll();
        let retained = events.iter().any(|event| {
            let AdapterEvent::Sample {
                sample: SampleSnapshot::NdArray(frame),
                ..
            } = event
            else {
                return false;
            };
            let mut history = pipewireao_gui::client::ObservationHistory::default();
            history.push(frame);
            !history.before(frame, None).is_empty()
        });
        let requests = events
            .into_iter()
            .flat_map(|event| model.reduce_event(event))
            .collect::<Vec<_>>();
        submit_requests(&mut adapter, &mut model, requests);
        if retained {
            break;
        }
        if Instant::now() >= deadline {
            return Err("no ordered telemetry after a delayed UI poll".into());
        }
    }
    let replacement_video = node_identity(model.snapshot(), VIDEO_NODE)
        .ok_or_else(|| "replacement video node disappeared".to_owned())?;
    let _reconnected = reconnect_adapter(adapter, &remote, &mut model, replacement_video, (9, 2))?;
    assert_eq!(&retained[..], retained_bytes.as_slice());
    replacement_fixture.stop()?;
    Ok(())
}

/// Ordinary production ndarray rendering and detach/reselection on an existing
/// harness-owned HIL queue. No fixture owners or preview pixels are created.
#[test]
#[ignore = "requires an explicit harness-owned native HIL ndarray queue"]
fn native_hil_ndarray_offscreen_render_and_reconnect() -> Result<(), String> {
    let remote = std::env::var("PIPEWIREAO_REMOTE").map_err(|error| error.to_string())?;
    let queue =
        std::env::var("PIPEWIREAO_NDARRAY_QUEUE_NODE").map_err(|error| error.to_string())?;
    let evidence = PathBuf::from(
        std::env::var_os("PIPEWIREAO_GUI_OBSERVATION_EVIDENCE")
            .ok_or("require a new harness-owned observation evidence directory")?,
    );
    std::fs::create_dir(&evidence).map_err(|error| error.to_string())?;
    let context = egui::Context::default();
    let mut adapter = NativeAdapter::start(Arc::new(|| {}), remote.clone())?;
    adapter.set_update_rate(Duration::from_millis(20))?;
    let mut model = ClientModel::default();
    let mut panel = ViewPanel::new(OperatorViewSpec::NdArray(NdArrayView {
        detector_max_adu: None,
        plane_name: None,
        expected_schema: None,
        overlay: None,
        id: "native-hil-detector".into(),
        title: "Native detector samples".into(),
        group: None,
        source: SourceBinding {
            optical_classification: None,
            trigger_state: None,
            node_name: queue.clone(),
            media_name: "detector-image".into(),
        },
        egui: None,
        ratatui: None,
    }));
    let establish = |adapter: &mut NativeAdapter,
                     model: &mut ClientModel,
                     panel: &mut ViewPanel|
     -> Result<NodeIdentity, String> {
        wait_for_snapshot(adapter, model, "the selected HIL queue", |snapshot| {
            snapshot.connection_status == ConnectionStatus::Connected
                && node_identity(snapshot, &queue).is_some()
        })?;
        let source = node_identity(model.snapshot(), &queue).ok_or("HIL queue disappeared")?;
        panel.update(model.snapshot());
        let mut intents = Vec::new();
        panel.request_observations(&mut intents);
        assert!(
            intents
                .iter()
                .all(|intent| matches!(intent, ClientIntent::RequestObservation { .. }))
        );
        process_intents(adapter, model, intents);
        wait_for_snapshot(adapter, model, "a native HIL ndarray sample", |snapshot| {
            snapshot.ndarray_frame(source).is_some()
                && observation_established(
                    snapshot,
                    "native-hil-detector",
                    ObservationKind::NdArray,
                )
        })?;
        Ok(source)
    };
    let first_source = establish(&mut adapter, &mut model, &mut panel)?;
    let first = model
        .snapshot()
        .ndarray_frame(first_source)
        .ok_or("missing native frame")?
        .clone();
    assert!(
        first.rows > 0
            && first.columns > 0
            && !first.bytes.is_empty()
            && first.bytes.len() <= 128 * 1024 * 1024
    );
    let retained_bytes = first.bytes.to_vec();
    wait_for_snapshot(
        &mut adapter,
        &mut model,
        "successive HIL samples",
        |snapshot| {
            snapshot
                .ndarray_frame(first_source)
                .is_some_and(|frame| frame.sample_revision > first.sample_revision)
        },
    )?;
    let render = |panel: &mut ViewPanel, model: &ClientModel| {
        let mut intents = Vec::new();
        let output = context.run_test_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900.0, 700.0),
                )),
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    panel.show(ui, model.snapshot(), false, false, &mut intents);
                });
            },
        );
        panel.request_primary_observations(&mut intents);
        assert!(
            intents
                .iter()
                .all(|intent| matches!(intent, ClientIntent::RequestObservation { .. }))
        );
        fn image(shape: &egui::Shape) -> bool {
            match shape {
                egui::Shape::Rect(rect) => rect.brush.is_some(),
                egui::Shape::Mesh(mesh) => mesh.texture_id != egui::TextureId::Managed(0),
                egui::Shape::Vec(shapes) => shapes.iter().any(image),
                _ => false,
            }
        }
        assert!(
            output.shapes.iter().any(|shape| image(&shape.shape)),
            "production panel did not paint actual sample pixels"
        );
        let primitives = context.tessellate(output.shapes, output.pixels_per_point);
        assert!(!primitives.is_empty());
        primitives.len()
    };
    let first_primitives = render(&mut panel, &model);
    // Stall the egui consumer while the connection owner retains bounded copies.
    thread::sleep(Duration::from_millis(200));
    poll_adapter(&mut adapter, &mut model);
    let generation = model
        .snapshot()
        .connection_generation
        .ok_or("no connection generation")?;
    model.reduce_event(AdapterEvent::Disconnected {
        generation,
        diagnostic: Some("explicit HIL observer detach".into()),
    });
    drop(adapter);
    let mut replacement = NativeAdapter::start(Arc::new(|| {}), remote)?;
    replacement.set_update_rate(Duration::from_millis(20))?;
    let next_source = establish(&mut replacement, &mut model, &mut panel)?;
    assert_ne!(
        next_source.connection_generation,
        first_source.connection_generation
    );
    assert_eq!(
        (next_source.object_id, next_source.object_serial),
        (first_source.object_id, first_source.object_serial)
    );
    assert_eq!(&first.bytes[..], &retained_bytes[..]);
    let next_primitives = render(&mut panel, &model);
    let frame = model
        .snapshot()
        .ndarray_frame(next_source)
        .ok_or("missing reselected sample")?;
    let facts = serde_json::json!({
        "scope": "offscreen production NativeAdapter/ndarray ViewPanel; no window or Acquisition metadata claim",
        "source_global": next_source.object_id, "source_serial": next_source.object_serial,
        "rows": frame.rows, "columns": frame.columns, "element_type": format!("{:?}",frame.element_type),
        "schema": frame.schema, "bytes": frame.bytes.len(),
        "first_primitives": first_primitives, "reselected_primitives": next_primitives,
        "retained_copy_unchanged": true,
    });
    std::fs::write(
        evidence.join("render.json"),
        serde_json::to_vec_pretty(&facts).map_err(|error| error.to_string())?,
    )
    .map_err(|error| error.to_string())?;
    // A harness may SIGSTOP this test only after this readiness marker. It
    // witnesses independent required science progress before resuming us.
    std::fs::write(evidence.join("capture-ready"), b"owned observer ready\n")
        .map_err(|error| error.to_string())?;
    if std::env::var("PIPEWIREAO_GUI_CAPTURE_STRESS").as_deref() == Ok("owned") {
        let deadline = Instant::now() + WAIT_TIMEOUT;
        while !evidence.join("capture-release").is_file() {
            if Instant::now() >= deadline {
                return Err(
                    "owned harness did not release the observer after its capture-stall witness"
                        .into(),
                );
            }
            thread::sleep(Duration::from_millis(20));
        }
    }
    poll_adapter(&mut replacement, &mut model);
    assert_eq!(&first.bytes[..], &retained_bytes[..]);
    Ok(())
}

#[test]
fn observation_configuration_rejects_stale_inspector_identity() {
    let mut adapter = NativeAdapter {
        worker: PipeWireWorker::for_test(),
        last_graph: None,
        last_video_revision: BTreeMap::new(),
        last_ndarray_revision: BTreeMap::new(),
        last_selected_revision: BTreeMap::new(),
        last_group_revision: BTreeMap::new(),
        property_error_revisions: BTreeMap::new(),
        disconnected_emitted: false,
        profile: None,
    };
    let capabilities = ClientAdapter::capabilities(&adapter);
    assert!(capabilities.exact_port_observations);
    assert!(capabilities.generic_property_writes);
    assert!(capabilities.source_commands);
    assert!(capabilities.live_update_rate);
    assert!(adapter.configure(AdapterConfiguration::default()).is_ok());
    let result = adapter.configure(AdapterConfiguration {
        selected_inspector: Some(NodeIdentity::with_object_serial(
            ConnectionGeneration(1),
            42,
            Some(100),
        )),
        ..Default::default()
    });
    assert_eq!(
        result.unwrap_err(),
        "request refers to a stale connection generation"
    );
    let result = adapter.configure(AdapterConfiguration {
        selected_inspector: Some(NodeIdentity::with_object_serial(
            ConnectionGeneration(0),
            42,
            Some(100),
        )),
        ..Default::default()
    });
    assert!(
        result.is_err(),
        "an absent exact identity must not be accepted"
    );
}

#[test]
fn engineering_uses_current_owner_metadata_and_same_connection_revisions() {
    use pipewire::spa::pod::{Object, Property, Value, serialize::PodSerializer};
    let raw = |writable| {
        PodSerializer::serialize(
            std::io::Cursor::new(Vec::new()),
            &Value::Object(Object {
                type_: spa::sys::SPA_TYPE_OBJECT_PropInfo,
                id: spa::sys::SPA_PARAM_PropInfo,
                properties: vec![
                    Property::new(spa::sys::SPA_PROP_INFO_name, Value::String("gain".into())),
                    Property::new(spa::sys::SPA_PROP_INFO_params, Value::Bool(writable)),
                    Property::new(spa::sys::SPA_PROP_INFO_type, Value::Bool(false)),
                ],
            }),
        )
        .unwrap()
        .0
        .into_inner()
    };
    let source = NodeIdentity::with_object_serial(ConnectionGeneration(7), 3, Some(9));
    let key = pipewireao_gui::client::PropertyKey::Name("gain".into());
    let mut snapshot = pipewire_worker::GraphSnapshot {
        generation: 7,
        connection_status: pipewire_worker::ConnectionStatus::Connected,
        nodes: vec![pipewire_worker::NodeSnapshot {
            id: 3,
            object_serial: Some(9),
            prop_info_revision: 40,
            props_revision: 60,
            prop_info: Arc::new(vec![(0, raw(true))]),
            ..Default::default()
        }],
        ..Default::default()
    };
    assert!(
        prepare_engineering_property(
            &snapshot,
            source,
            40,
            60,
            &key,
            &pipewireao_gui::client::PropertyValue::Boolean(true)
        )
        .is_ok()
    );
    assert!(
        prepare_engineering_property(
            &snapshot,
            source,
            1,
            1,
            &key,
            &pipewireao_gui::client::PropertyValue::Boolean(true)
        )
        .is_err(),
        "same counters from a different native connection are not interchangeable"
    );
    snapshot.nodes[0].prop_info = Arc::new(vec![(0, raw(false))]);
    assert!(
        prepare_engineering_property(
            &snapshot,
            source,
            40,
            60,
            &key,
            &pipewireao_gui::client::PropertyValue::Boolean(true)
        )
        .is_err(),
        "wire metadata cannot grant writability"
    );
    snapshot.nodes[0].prop_info = Arc::new(vec![(0, raw(true))]);
    snapshot.nodes[0].object_serial = Some(10);
    assert!(
        prepare_engineering_property(
            &snapshot,
            source,
            40,
            60,
            &key,
            &pipewireao_gui::client::PropertyValue::Boolean(true)
        )
        .is_err()
    );
}

#[test]
#[ignore = "requires the RTC managed_links private core"]
fn managed_queue_reader() -> Result<(), String> {
    let remote = std::env::var("PIPEWIREAO_REMOTE").unwrap();
    let mut adapter = NativeAdapter::start(Arc::new(|| {}), remote)?;
    let mut model = ClientModel::default();
    let mut panel = ndarray_source_panel("read-only", "playback", "mean-pupil-intensity");
    let end = Instant::now() + Duration::from_secs(9);
    while Instant::now() < end {
        poll_adapter(&mut adapter, &mut model);
        let mut intents = Vec::new();
        panel.update(model.snapshot());
        panel.request_observations(&mut intents);
        process_intents(&mut adapter, &mut model, intents);
        if let Some(frame) = node_identity(model.snapshot(), "playback")
            .and_then(|src| model.snapshot().ndarray_frame(src))
        {
            let seq = frame.header.as_ref().unwrap().sequence;
            assert_eq!(frame.native_shape, [8192]);
            let expected: Vec<u8> = (1..=8192)
                .flat_map(|i| (((i + seq) % 293) as f32).to_le_bytes())
                .collect();
            assert_eq!(frame.bytes.len(), expected.len());
            assert!(frame.bytes.iter().eq(&expected));
            return Ok(());
        }
        thread::sleep(Duration::from_millis(20));
    }
    let snap = adapter.worker.snapshot();
    Err(format!(
        "managed reader timeout {:?} {:?} {:?} {:?}",
        snap.connection_status,
        snap.diagnostic,
        snap.links,
        model.snapshot().observations
    ))
}
