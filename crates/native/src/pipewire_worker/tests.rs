use super::*;
use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::Path,
    time::Instant,
};

fn observation(view_id: &str) -> ObservationId {
    ObservationId::new(view_id, ViewBinding::Source)
}

fn assert_bounded_ndarray_frame(frame: &NdArrayFrameSnapshot) {
    assert!(frame.rows > 0 && frame.columns > 0);
    assert!(!frame.schema.is_empty());
    assert!(!frame.bytes.is_empty());
    let element_size = frame
        .element_type
        .size()
        .expect("observed ndarray element type has a known size");
    assert_eq!(frame.native_rank as usize, frame.native_shape.len());
    assert!(
        (1..=pipewireao_gui::client::MAX_NDARRAY_DIMENSIONS).contains(&frame.native_shape.len())
    );
    let expected_bytes = frame
        .native_shape
        .iter()
        .try_fold(element_size, |bytes, &extent| {
            bytes.checked_mul(extent as usize)
        })
        .expect("observed ndarray payload size does not overflow usize");
    assert!(expected_bytes > 0 && expected_bytes <= 128 * 1024 * 1024);
    assert_eq!(frame.bytes.len(), expected_bytes);
}

fn write_frame_payloads(
    directory: &Path,
    frames: &[NdArrayFrameSnapshot; 2],
) -> Result<Vec<serde_json::Value>, String> {
    fs::create_dir_all(directory)
        .map_err(|error| format!("could not create evidence directory: {error}"))?;
    let mut frame_facts = Vec::with_capacity(frames.len());
    for (index, frame) in frames.iter().enumerate() {
        let filename = format!("frame-{index}.bin");
        let path = directory.join(&filename);
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(|error| format!("could not create {}: {error}", path.display()))?;
        file.write_all(&frame.bytes)
            .map_err(|error| format!("could not write {}: {error}", path.display()))?;
        frame_facts.push(serde_json::json!({
            "sample_revision": frame.sample_revision,
            "shape": frame.native_shape,
            "element_type": format!("{:?}", frame.element_type),
            "layout": format!("{:?}", frame.layout),
            "schema": frame.schema,
            "payload_file": filename,
            "payload_bytes": frame.bytes.len(),
        }));
    }
    Ok(frame_facts)
}

fn node_info_evidence(node: Option<&NodeSnapshot>) -> serde_json::Value {
    let Some(node) = node else {
        return serde_json::Value::Null;
    };
    serde_json::json!({
        "id": node.id,
        "object_serial": node.object_serial,
        "name": node.name,
        "media_class": node.media_class,
        "device_api": node.device_api,
        "media_name": node.media_name,
        "queue_id": node.queue_id,
        "state": node.state,
        "info_properties_received": node.info_properties_received,
        "info_properties": node.info_properties.as_ref(),
    })
}

fn write_observation_evidence(
    directory: &Path,
    remote: &str,
    source: &NodeSnapshot,
    capture: &NodeSnapshot,
    frames: &[NdArrayFrameSnapshot; 2],
) -> Result<(), String> {
    let frame_facts = write_frame_payloads(directory, frames)?;
    let document = serde_json::json!({
        "remote": remote,
        "source": node_info_evidence(Some(source)),
        "capture": node_info_evidence(Some(capture)),
        "frames": frame_facts,
    });
    let path = directory.join("observation.json");
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|error| format!("could not create {}: {error}", path.display()))?;
    serde_json::to_writer_pretty(&mut file, &document)
        .map_err(|error| format!("could not serialize {}: {error}", path.display()))?;
    file.write_all(b"\n")
        .map_err(|error| format!("could not finish {}: {error}", path.display()))?;
    Ok(())
}

fn write_observation_timeout_evidence(
    directory: &Path,
    remote: &str,
    frames: &[NdArrayFrameSnapshot; 2],
    observed_node_info: &[serde_json::Value],
) -> Result<(), String> {
    let frame_facts = write_frame_payloads(directory, frames)?;
    let document = serde_json::json!({
        "remote": remote,
        "result": "timed_out_waiting_for_exact_observation_placement",
        "observed_node_info": observed_node_info,
        "frames": frame_facts,
    });
    let path = directory.join("placement-timeout.json");
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|error| format!("could not create {}: {error}", path.display()))?;
    serde_json::to_writer_pretty(&mut file, &document)
        .map_err(|error| format!("could not serialize {}: {error}", path.display()))?;
    file.write_all(b"\n")
        .map_err(|error| format!("could not finish {}: {error}", path.display()))?;
    Ok(())
}

fn node_identity(worker: &PipeWireWorker, generation: u64, node_id: u32) -> NodeIdentity {
    let serial = worker
        .snapshot()
        .nodes
        .into_iter()
        .find(|node| node.id == node_id)
        .expect("test source is still present")
        .object_serial;
    NodeIdentity::with_object_serial(
        pipewireao_gui::client::ConnectionGeneration(generation),
        u64::from(node_id),
        serial,
    )
}

#[test]
fn result_reservations_bound_unconsumed_request_outcomes() {
    let reservations = ResultReservations::default();
    for _ in 0..REQUEST_CAPACITY {
        reservations.reserve().unwrap();
    }
    assert!(reservations.reserve().is_err());

    reservations.release(1);
    reservations.reserve().unwrap();
}

#[test]
#[ignore = "requires a running PipeWire daemon"]
fn connects_and_receives_the_initial_registry() {
    let remote = std::env::var("PIPEWIREAO_REMOTE").unwrap_or_else(|_| "pipewire-ao-0".into());
    let worker = PipeWireWorker::start(Arc::new(|| {}), remote).unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let snapshot = worker.snapshot();
        if snapshot.connection_status == ConnectionStatus::Connected && !snapshot.nodes.is_empty() {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "PipeWire did not publish a non-empty registry: {snapshot:?}"
        );
        thread::sleep(Duration::from_millis(20));
    }
    thread::sleep(Duration::from_millis(100));
    let settled = worker.snapshot();
    assert_eq!(settled.connection_status, ConnectionStatus::Connected);
    assert!(
        settled.diagnostic.is_none(),
        "optional node property discovery produced a diagnostic: {:?}",
        settled.diagnostic
    );
}

#[test]
#[ignore = "requires a running PipeWire daemon with a live Video/Source"]
fn receives_a_frame_from_a_live_video_source() {
    let remote = std::env::var("PIPEWIREAO_REMOTE").unwrap_or_else(|_| "pipewire-ao-0".into());
    let worker = PipeWireWorker::start(Arc::new(|| {}), remote).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    let (generation, node_id) = loop {
        let snapshot = worker.snapshot();
        if let Some(node) = snapshot.nodes.iter().find(|node| node.is_video_source()) {
            break (snapshot.generation, node.id);
        }
        assert!(
            Instant::now() < deadline,
            "PipeWire did not publish a Video/Source: {snapshot:?}"
        );
        thread::sleep(Duration::from_millis(20));
    };

    worker
        .observe_video(
            generation,
            observation("live-video-test"),
            Some(node_identity(&worker, generation, node_id)),
        )
        .unwrap();
    loop {
        let snapshot = worker.snapshot();
        if let Some(frame) = worker.video_frame(node_id) {
            assert_eq!(frame.node_id, node_id);
            assert!(frame.width > 0);
            assert!(frame.height > 0);
            assert!(!frame.pixels.is_empty());
            break;
        }
        assert!(
            Instant::now() < deadline,
            "PipeWire did not deliver a video frame; diagnostic: {:?}",
            snapshot.diagnostic
        );
        thread::sleep(Duration::from_millis(20));
    }
}

#[test]
#[ignore = "requires a live video queue output"]
fn receives_a_frame_from_the_video_queue_output() {
    let remote = std::env::var("PIPEWIREAO_REMOTE").unwrap_or_else(|_| "pipewire-ao-0".into());
    let worker = PipeWireWorker::start(Arc::new(|| {}), remote).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    let (generation, queue_id) = loop {
        let snapshot = worker.snapshot();
        if let Some(queue) = snapshot
            .nodes
            .iter()
            .find(|node| node.name == "video-queue-output")
        {
            break (snapshot.generation, queue.id);
        }
        assert!(
            Instant::now() < deadline,
            "PipeWire did not publish the queue output: {snapshot:?}"
        );
        thread::sleep(Duration::from_millis(20));
    };

    worker
        .observe_video(
            generation,
            observation("queue-video-test"),
            Some(node_identity(&worker, generation, queue_id)),
        )
        .unwrap();
    let first_sample_revision = loop {
        let snapshot = worker.snapshot();
        if let Some(frame) = worker
            .video_frame(queue_id)
            .filter(|frame| frame.node_id == queue_id)
        {
            break frame.sample_revision;
        }
        assert_eq!(
            snapshot.connection_status,
            ConnectionStatus::Connected,
            "PipeWire disconnected while observing the queue output: {:?}",
            snapshot.diagnostic
        );
        assert!(
            Instant::now() < deadline,
            "PipeWire did not deliver a queue output frame: {:?}",
            snapshot.diagnostic
        );
        thread::sleep(Duration::from_millis(20));
    };
    loop {
        let snapshot = worker.snapshot();
        if worker
            .video_frame(queue_id)
            .is_some_and(|frame| frame.sample_revision != first_sample_revision)
        {
            break;
        }
        assert_eq!(
            snapshot.connection_status,
            ConnectionStatus::Connected,
            "PipeWire disconnected while waiting for another queue frame: {:?}",
            snapshot.diagnostic
        );
        assert!(
            Instant::now() < deadline,
            "The queue output stopped after one frame: {:?}",
            snapshot.diagnostic
        );
        thread::sleep(Duration::from_millis(20));
    }
}

#[test]
#[ignore = "requires an explicitly selected live bounded ndarray queue output"]
fn receives_a_frame_from_the_ndarray_queue_output() {
    let remote = std::env::var("PIPEWIREAO_REMOTE").unwrap_or_else(|_| "pipewire-ao-0".into());
    let queue_name = std::env::var("PIPEWIREAO_NDARRAY_QUEUE_NODE")
        .unwrap_or_else(|_| "calibrated-pixels-queue-output".into());
    let worker = PipeWireWorker::start(Arc::new(|| {}), remote.clone()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    let (generation, queue_id) = loop {
        let snapshot = worker.snapshot();
        if let Some(queue) = snapshot
            .nodes
            .iter()
            .find(|node| node.name == queue_name && node.info_properties_received)
        {
            break (snapshot.generation, queue.id);
        }
        assert!(
            Instant::now() < deadline,
            "PipeWire did not publish the ndarray queue output: {snapshot:?}"
        );
        thread::sleep(Duration::from_millis(20));
    };

    worker
        .observe_ndarray(
            generation,
            observation("queue-ndarray-test"),
            Some(node_identity(&worker, generation, queue_id)),
        )
        .unwrap();
    let first_frame = loop {
        let snapshot = worker.snapshot();
        if let Some(frame) = worker
            .ndarray_frame(queue_id)
            .filter(|frame| frame.node_id == queue_id)
        {
            assert_bounded_ndarray_frame(&frame);
            break frame;
        }
        assert_eq!(
            snapshot.connection_status,
            ConnectionStatus::Connected,
            "PipeWire disconnected while observing the ndarray queue: {:?}",
            snapshot.diagnostic
        );
        assert!(
            Instant::now() < deadline,
            "PipeWire did not deliver an ndarray frame: {:?}",
            snapshot.diagnostic
        );
        thread::sleep(Duration::from_millis(20));
    };
    let second_frame = loop {
        let snapshot = worker.snapshot();
        if let Some(frame) = worker
            .ndarray_frame(queue_id)
            .filter(|frame| frame.sample_revision != first_frame.sample_revision)
        {
            assert_bounded_ndarray_frame(&frame);
            break frame;
        }
        assert_eq!(snapshot.connection_status, ConnectionStatus::Connected);
        assert!(
            Instant::now() < deadline,
            "The ndarray queue output stopped after one frame: {:?}",
            snapshot.diagnostic
        );
        thread::sleep(Duration::from_millis(20));
    };
    assert!(second_frame.sample_revision > first_frame.sample_revision);
    let capture_name = format!("pipewireao-gui-ndarray-{queue_id}");
    let evidence_directory = std::env::var_os("PIPEWIREAO_GUI_OBSERVATION_EVIDENCE");
    let placement_started = Instant::now();
    let placement_deadline = placement_started + Duration::from_secs(3);
    let mut observed_node_info = Vec::new();
    let mut last_observed_properties = None;
    let (source, capture) = loop {
        let snapshot = worker.snapshot();
        let source = snapshot.nodes.iter().find(|node| node.id == queue_id);
        let capture = snapshot.nodes.iter().find(|node| node.name == capture_name);
        let properties = serde_json::json!({
            "source": node_info_evidence(source),
            "capture": node_info_evidence(capture),
        });
        if last_observed_properties.as_ref() != Some(&properties) && observed_node_info.len() < 256
        {
            observed_node_info.push(serde_json::json!({
                "elapsed_ms": placement_started.elapsed().as_millis(),
                "source": properties["source"],
                "capture": properties["capture"],
            }));
            last_observed_properties = Some(properties);
        }
        if let (Some(source), Some(capture)) = (source, capture)
            && source.info_properties_received
            && capture.info_properties_received
            && let Some(loop_name) = source.info_properties.get("node.loop.name")
            && capture.info_properties.get("node.loop.name") == Some(loop_name)
            && source.info_properties.get("node.driver-id") == Some(&capture.id.to_string())
        {
            break (source.clone(), capture.clone());
        }
        if Instant::now() >= placement_deadline {
            let mut save_error = None;
            if let Some(directory) = evidence_directory.as_ref()
                && let Err(error) = write_observation_timeout_evidence(
                    Path::new(directory),
                    &remote,
                    &[first_frame.clone(), second_frame.clone()],
                    &observed_node_info,
                )
            {
                save_error = Some(error);
            }
            panic!(
                "source and capture NodeInfo did not establish matching node.loop.name plus source node.driver-id=capture ID within 3 s; observed properties: {observed_node_info:#?}; evidence write: {save_error:?}"
            );
        }
        thread::sleep(Duration::from_millis(20));
    };
    if let Some(directory) = evidence_directory {
        write_observation_evidence(
            Path::new(&directory),
            &remote,
            &source,
            &capture,
            &[first_frame, second_frame],
        )
        .unwrap_or_else(|error| panic!("could not save observation evidence: {error}"));
    }
}

#[test]
#[ignore = "requires a live eGrabber and video queue test graph"]
fn resolves_queue_identity_and_upstream_controls() {
    let remote = std::env::var("PIPEWIREAO_REMOTE").unwrap_or_else(|_| "pipewire-ao-0".into());
    let worker = PipeWireWorker::start(Arc::new(|| {}), remote).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let snapshot = worker.snapshot();
        if let Some(queue) = snapshot.nodes.iter().find(|node| {
            node.name == "video-queue-output"
                && node.media_name == "raw-video-frame"
                && node.is_video_source()
        }) && let Some(controls) = snapshot.control_source_for(queue.id)
            && controls.device_api == "egrabber"
            && !controls.prop_info.is_empty()
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "queue identity or upstream controls were not resolved: {snapshot:?}"
        );
        thread::sleep(Duration::from_millis(20));
    }
}

#[test]
#[ignore = "requires a live eGrabber and video queue test graph"]
fn pauses_and_restarts_acquisition_without_losing_negotiation() {
    let remote = std::env::var("PIPEWIREAO_REMOTE").unwrap_or_else(|_| "pipewire-ao-0".into());
    let worker = PipeWireWorker::start(Arc::new(|| {}), remote).unwrap();
    let setup_deadline = Instant::now() + Duration::from_secs(10);
    let (generation, queue_id, controls_id) = loop {
        let snapshot = worker.snapshot();
        if let Some(queue) = snapshot
            .nodes
            .iter()
            .find(|node| node.name == "video-queue-output")
            && let Some(controls) = snapshot.control_source_for(queue.id)
        {
            break (snapshot.generation, queue.id, controls.id);
        }
        assert!(
            Instant::now() < setup_deadline,
            "queue controls were not resolved: {snapshot:?}"
        );
        thread::sleep(Duration::from_millis(20));
    };

    worker
        .observe_video(
            generation,
            observation("acquisition-restart-test"),
            Some(node_identity(&worker, generation, queue_id)),
        )
        .unwrap();
    loop {
        let snapshot = worker.snapshot();
        if worker.video_frame(queue_id).is_some() {
            break;
        }
        assert!(
            Instant::now() < setup_deadline,
            "queue did not deliver a frame before pause: {snapshot:?}"
        );
        thread::sleep(Duration::from_millis(20));
    }

    for cycle in 1..=3 {
        let frame_before_pause = worker
            .video_frame(queue_id)
            .expect("queue frame disappeared before acquisition pause")
            .pixels
            .clone();
        worker
            .invoke_source_command_for_test(
                node_identity(&worker, generation, controls_id),
                SourceCommand::PauseAcquisition,
            )
            .unwrap();
        let pause_deadline = Instant::now() + Duration::from_secs(3);
        loop {
            let snapshot = worker.snapshot();
            if snapshot.nodes.iter().any(|node| {
                node.id == controls_id && matches!(node.state.as_str(), "idle" | "suspended")
            }) {
                assert!(
                    worker.video_frame(queue_id).is_some(),
                    "pause {cycle} discarded the last displayed frame"
                );
                break;
            }
            assert!(
                Instant::now() < pause_deadline,
                "worker did not record acquisition pause {cycle}: {snapshot:?}"
            );
            thread::sleep(Duration::from_millis(20));
        }

        worker
            .invoke_source_command_for_test(
                node_identity(&worker, generation, controls_id),
                SourceCommand::StartAcquisition,
            )
            .unwrap();
        let restart_deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let snapshot = worker.snapshot();
            if snapshot
                .nodes
                .iter()
                .any(|node| node.id == controls_id && node.state == "running")
                && worker
                    .video_frame(queue_id)
                    .is_some_and(|frame| !Arc::ptr_eq(&frame.pixels, &frame_before_pause))
            {
                break;
            }
            assert!(
                Instant::now() < restart_deadline,
                "queue did not deliver a frame after restart {cycle}: {snapshot:?}"
            );
            thread::sleep(Duration::from_millis(20));
        }
        // Queue ownership faults are promoted on its periodic statistics
        // tick. Keep the graph alive beyond that boundary so immediate
        // frame resumption cannot conceal a latent protocol error.
        thread::sleep(Duration::from_millis(1500));
        let snapshot = worker.snapshot();
        let node_names = snapshot
            .nodes
            .iter()
            .map(|node| node.name.as_str())
            .collect::<Vec<_>>();
        assert!(
            snapshot
                .nodes
                .iter()
                .any(|node| node.id == queue_id && node.name == "video-queue-output"),
            "queue disappeared after acquisition restart {cycle}; nodes={node_names:?}, diagnostic={:?}",
            snapshot.diagnostic
        );
    }
}

#[test]
#[ignore = "requires live eGrabber and video queue sources"]
fn switches_to_the_video_queue_output_without_disconnecting_the_core() {
    let remote = std::env::var("PIPEWIREAO_REMOTE").unwrap_or_else(|_| "pipewire-ao-0".into());
    let worker = PipeWireWorker::start(Arc::new(|| {}), remote).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    let (generation, source_id, queue_id) = loop {
        let snapshot = worker.snapshot();
        let source = snapshot
            .nodes
            .iter()
            .find(|node| node.name.starts_with("egrabber_source."));
        let queue = snapshot
            .nodes
            .iter()
            .find(|node| node.name == "video-queue-output");
        if let (Some(source), Some(queue)) = (source, queue) {
            break (snapshot.generation, source.id, queue.id);
        }
        assert!(
            Instant::now() < deadline,
            "PipeWire did not publish the eGrabber and queue sources: {snapshot:?}"
        );
        thread::sleep(Duration::from_millis(20));
    };

    worker
        .observe_video(
            generation,
            observation("video-switch-test"),
            Some(node_identity(&worker, generation, source_id)),
        )
        .unwrap();
    loop {
        let snapshot = worker.snapshot();
        if worker
            .video_frame(source_id)
            .is_some_and(|frame| frame.node_id == source_id)
        {
            break;
        }
        assert_eq!(
            snapshot.connection_status,
            ConnectionStatus::Connected,
            "PipeWire disconnected while observing the eGrabber source: {:?}",
            snapshot.diagnostic
        );
        assert!(
            Instant::now() < deadline,
            "PipeWire did not deliver an eGrabber frame: {:?}",
            snapshot.diagnostic
        );
        thread::sleep(Duration::from_millis(20));
    }

    worker
        .observe_video(
            generation,
            observation("video-switch-test"),
            Some(node_identity(&worker, generation, queue_id)),
        )
        .unwrap();
    loop {
        let snapshot = worker.snapshot();
        if worker
            .video_frame(queue_id)
            .is_some_and(|frame| frame.node_id == queue_id)
        {
            break;
        }
        assert_eq!(
            snapshot.connection_status,
            ConnectionStatus::Connected,
            "PipeWire disconnected while switching to the queue output: {:?}",
            snapshot.diagnostic
        );
        assert!(
            Instant::now() < deadline,
            "PipeWire did not deliver a queue output frame: {:?}",
            snapshot.diagnostic
        );
        thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn missing_remote_settles_without_automatic_retries() {
    let remote = format!("pipewireao-gui-missing-{}", std::process::id());
    let worker = PipeWireWorker::start(Arc::new(|| {}), remote.clone()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(1);
    let disconnected = loop {
        let snapshot = worker.snapshot();
        if snapshot.connection_status == ConnectionStatus::Disconnected {
            break snapshot;
        }
        assert!(
            Instant::now() < deadline,
            "missing remote did not settle as disconnected: {snapshot:?}"
        );
        thread::sleep(Duration::from_millis(10));
    };
    assert!(
        disconnected
            .diagnostic
            .as_deref()
            .is_some_and(|diagnostic| diagnostic.contains(&remote)),
        "connection error did not identify its remote: {disconnected:?}"
    );

    thread::sleep(Duration::from_millis(600));
    let stable = worker.snapshot();
    assert_eq!(stable.connection_status, ConnectionStatus::Disconnected);
    assert_eq!(stable.generation, disconnected.generation);
    assert_eq!(stable.revision, disconnected.revision);
}

#[test]
fn shared_observation_loop_accepts_another_connection_after_attach_failure() {
    let owner = ObservationLoop::start().unwrap();
    let missing = |suffix: &str| {
        let remote = format!("pipewireao-gui-missing-{}-{suffix}", std::process::id());
        let (notify, wakeups) = mpsc::sync_channel(2);
        let worker = owner
            .connect(
                remote.clone(),
                Arc::new(move || {
                    let _ = notify.try_send(());
                }),
            )
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        let snapshot = loop {
            let snapshot = worker.snapshot();
            if snapshot.connection_status == ConnectionStatus::Disconnected {
                break snapshot;
            }
            wakeups
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap();
        };
        assert!(
            snapshot
                .diagnostic
                .as_ref()
                .is_some_and(|detail| detail.contains(&remote))
        );
        (worker, snapshot.generation)
    };
    let (first, first_generation) = missing("first");
    let (second, second_generation) = missing("second");
    assert_ne!(first_generation, second_generation);
    drop(first);
    assert_eq!(second.snapshot().generation, second_generation);
}

#[test]
fn publishing_connection_status_discards_client_info_from_the_previous_graph() {
    let latest = GraphSnapshots::new(GraphSnapshot {
        generation: 1,
        revision: 4,
        clients: vec![ClientInfoSnapshot {
            id: 12,
            object_serial: Some(301),
            info_properties: Arc::new(BTreeMap::from([(
                "application.name".into(),
                "Previous application".into(),
            )])),
        }],
        ..Default::default()
    });
    let notifications = Arc::new(AtomicUsize::new(0));
    let notifications_for_callback = Arc::clone(&notifications);
    let latest_for_callback = latest.clone();
    let notifier: NativeNotifier = Arc::new(move || {
        let snapshot = latest_for_callback
            .0
            .try_lock()
            .expect("snapshot is unlocked before notifying its consumer");
        assert_eq!(snapshot.generation, 2);
        assert_eq!(snapshot.connection_status, ConnectionStatus::Connecting);
        assert!(snapshot.clients.is_empty());
        notifications_for_callback.fetch_add(1, Ordering::Relaxed);
    });
    let previous = latest.latest();
    publish_connection_status(&latest, &notifier, 2, ConnectionStatus::Connecting, None);
    assert_eq!(notifications.load(Ordering::Relaxed), 1);
    let snapshot = latest.latest();
    assert_eq!(snapshot.generation, 2);
    assert_eq!(snapshot.revision, 5);
    assert_eq!(previous.revision, 4);
    assert_eq!(previous.clients.len(), 1);
    assert!(snapshot.clients.is_empty());
}

#[test]
fn engineering_admission_is_retained_until_complete_readback_and_uncertainty_teardown() {
    let source = NodeIdentity::with_object_serial(
        pipewireao_gui::client::ConnectionGeneration(7),
        3,
        Some(9),
    );
    let mut model = PipeWireGraphState {
        core_cookie: None,
        generation: 7,
        revision: 1,
        connection_status: ConnectionStatus::Connected,
        clients: HashMap::new(),
        nodes: HashMap::from([(
            3,
            NodeSnapshot {
                id: 3,
                object_serial: Some(9),
                prop_info_revision: 4,
                props_revision: 5,
                ..Default::default()
            },
        )]),
        ports: HashMap::new(),
        links: HashMap::new(),
        diagnostic: None,
    };
    let resource = Arc::new(());
    let weak = Arc::downgrade(&resource);
    let mut pending = BTreeMap::from([(
        LocalRequestId(1),
        RetainedEngineering {
            source,
            until: RetainedUntil::Props {
                info_revision: 4,
                props_revision: 5,
            },
            _resource: resource,
        },
    )]);
    retire_observed_engineering(&mut pending, &model);
    assert!(
        weak.upgrade().is_some(),
        "submission alone cannot retire admission"
    );
    model.nodes.get_mut(&3).unwrap().object_serial = Some(10);
    model.nodes.get_mut(&3).unwrap().props_revision = 6;
    retire_observed_engineering(&mut pending, &model);
    assert!(
        weak.upgrade().is_some(),
        "replacement is uncertain until native teardown"
    );
    model.nodes.get_mut(&3).unwrap().object_serial = Some(9);
    retire_observed_engineering(&mut pending, &model);
    assert!(
        weak.upgrade().is_none(),
        "complete same-source Props readback retires admission"
    );
}

#[test]
fn engineering_source_command_retention_requires_the_exact_core_barrier() {
    use spa::utils::result::AsyncSeq;
    let resource = Arc::new(());
    let weak = Arc::downgrade(&resource);
    let source = NodeIdentity::with_object_serial(
        pipewireao_gui::client::ConnectionGeneration(7),
        3,
        Some(9),
    );
    let mut pending = BTreeMap::from([(
        LocalRequestId(1),
        RetainedEngineering {
            source,
            until: RetainedUntil::Barrier(AsyncSeq::from_seq(9)),
            _resource: resource,
        },
    )]);
    retire_engineering_barrier(&mut pending, AsyncSeq::from_seq(8));
    assert!(weak.upgrade().is_some());
    retire_engineering_barrier(&mut pending, AsyncSeq::from_seq(9));
    assert!(weak.upgrade().is_none());
}

#[test]
#[ignore = "requires the disposable registry fixture and its idle driver"]
fn source_commands_reject_replaced_nodes_and_release_retained_resources() {
    let remote = std::env::var("PIPEWIREAO_GUI_REGISTRY_TEST_REMOTE").unwrap();
    let worker = PipeWireWorker::start(Arc::new(|| {}), remote).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let source = loop {
        let graph = worker.snapshot();
        if let Some(node) = graph
            .nodes
            .iter()
            .find(|node| node.name == "gui-idle-video-source" && node.object_serial.is_some())
        {
            break NodeIdentity::with_object_serial(
                pipewireao_gui::client::ConnectionGeneration(graph.generation),
                node.id.into(),
                node.object_serial,
            );
        }
        assert!(Instant::now() < deadline, "fixture driver not published");
        thread::sleep(Duration::from_millis(5));
    };
    let stale = NodeIdentity {
        object_serial: source.object_serial.map(|n| n ^ 1),
        ..source
    };
    for (id, target) in [(1, stale), (2, source)] {
        let resource = Arc::new(());
        let weak = Arc::downgrade(&resource);
        let request = LocalRequestId(id);
        worker
            .invoke_source_command_retaining(
                request,
                target,
                SourceCommand::PauseAcquisition,
                Some(resource),
            )
            .unwrap();
        let mut outcome = None;
        while outcome.is_none() || weak.upgrade().is_some() {
            for event in worker.request_results() {
                assert_eq!(event.request, request);
                assert!(outcome.replace(event.result).is_none());
            }
            assert!(
                Instant::now() < deadline,
                "missing result or retained command {id}: {outcome:?}"
            );
            thread::sleep(Duration::from_millis(5));
        }
        if target == stale {
            assert!(outcome.unwrap().unwrap_err().contains("replaced"));
        } else {
            outcome.unwrap().unwrap();
        }
    }
}
