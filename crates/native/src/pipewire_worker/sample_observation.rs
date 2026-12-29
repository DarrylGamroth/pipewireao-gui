//! Native bounded sample observation owned by the PipeWire session.

#[path = "sample_observation/capture.rs"]
mod capture;
#[path = "sample_observation/groups.rs"]
mod groups;
#[path = "sample_observation/metadata.rs"]
mod metadata;
#[path = "sample_observation/parameters.rs"]
pub(super) mod parameters;
#[path = "sample_observation/pool.rs"]
mod pool;
#[path = "sample_observation/stream.rs"]
mod stream;

use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    rc::Rc,
    sync::{Arc, Mutex, atomic::Ordering},
    time::{Duration, Instant},
};

use pipewire::{self as pw, spa};
use spa::utils::{Direction, result::AsyncSeq};

use pipewireao_gui::client::{
    ClientSnapshot, NdArraySelection, ObservationId, ObservationKind, PortObservation,
};

use super::{GraphSnapshots, NativeNotifier, NodeSnapshot, PipeWireGraphState, publish};
use capture::*;
#[cfg(test)]
use stream::unique_sample_port;
use stream::{
    RetiringSampleObservation, SampleObservation, create_sample_link, create_sample_observation,
};

pub(super) use capture::LatestSamples;
pub use capture::{
    NdArrayFrameSnapshot, SampleInvalidation, SamplePollSnapshot, VideoFrameSnapshot,
    VideoPixelFormat,
};
#[cfg(any(test, feature = "test-support"))]
pub use groups::NdArrayObservationGroup;
pub(super) use pool::MAX_SAMPLE_BYTE_COUNT;
#[cfg(any(test, feature = "test-support"))]
pub use pool::ReusableBytes;
pub use pool::{SampleMemoryStats, sample_memory_stats};

type SourceMetadataPort = (u32, Option<u64>);
type SourceMetadataProfiles = HashMap<
    u32,
    (
        u32,
        Option<u64>,
        Option<Result<Vec<parameters::MetadataLayout>, String>>,
    ),
>;

#[derive(Debug, Eq, PartialEq)]
enum SourceMetadataProfile {
    Missing,
    Pending(SourceMetadataPort),
    Ready(SourceMetadataPort, Vec<parameters::MetadataLayout>),
    Error(String),
}

fn source_metadata_profile(
    profiles: &SourceMetadataProfiles,
    node_id: u32,
) -> SourceMetadataProfile {
    let mut ports = profiles.iter().filter(|(_, (node, _, _))| *node == node_id);
    let Some((port_id, (_, serial, profile))) = ports.next() else {
        return SourceMetadataProfile::Missing;
    };
    if ports.next().is_some() {
        return SourceMetadataProfile::Error(
            "sample source has multiple output metadata profiles".into(),
        );
    }
    let port = (*port_id, *serial);
    match profile {
        None => SourceMetadataProfile::Pending(port),
        Some(Ok(layout)) if port.1.is_some() => SourceMetadataProfile::Ready(port, layout.clone()),
        Some(Ok(_)) => {
            SourceMetadataProfile::Error("sample source port has no native object serial".into())
        }
        Some(Err(error)) => SourceMetadataProfile::Error(error.clone()),
    }
}

fn metadata_matches_observation(
    profile: Option<&SourceMetadataProfile>,
    active_port: SourceMetadataPort,
    active_metadata: &[parameters::MetadataLayout],
) -> bool {
    match profile {
        // Refreshing cold offers does not revoke an already validated profile.
        // An unknown or replaced port incarnation cannot inherit that profile.
        Some(SourceMetadataProfile::Pending(port)) => port.1.is_some() && *port == active_port,
        Some(SourceMetadataProfile::Ready(port, metadata)) => {
            port.1.is_some() && *port == active_port && metadata == active_metadata
        }
        _ => false,
    }
}

pub(super) struct SampleObservationState {
    pub(super) link_factory: Cell<Option<u32>>,
    desired: RefCell<DesiredSampleObservations>,
    selections: RefCell<HashMap<ObservationId, NdArraySelection>>,
    source_metadata: RefCell<SourceMetadataProfiles>,
    ports: RefCell<HashMap<ObservationId, PortObservation>>,
    active: RefCell<HashMap<SampleKey, SampleObservation>>,
    retiring: RefCell<Vec<RetiringSampleObservation>>,
    retries: RefCell<HashMap<SampleKey, Instant>>,
    samples: Arc<Mutex<LatestSamples>>,
    display_period: Cell<Duration>,
    next_display: Cell<Instant>,
}

impl SampleObservationState {
    pub(super) fn new(samples: Arc<Mutex<LatestSamples>>) -> Self {
        Self {
            link_factory: Cell::new(None),
            desired: RefCell::new(DesiredSampleObservations::new()),
            selections: RefCell::new(HashMap::new()),
            source_metadata: RefCell::new(HashMap::new()),
            ports: RefCell::new(HashMap::new()),
            active: RefCell::new(HashMap::new()),
            retiring: RefCell::new(Vec::new()),
            retries: RefCell::new(HashMap::new()),
            samples,
            display_period: Cell::new(pipewireao_gui::client::DEFAULT_OBSERVATION_UPDATE_RATE),
            next_display: Cell::new(Instant::now()),
        }
    }

    pub(super) fn set_source_metadata(
        &self,
        port_id: u32,
        node_id: u32,
        port_serial: Option<u64>,
        profile: Option<Result<Vec<parameters::MetadataLayout>, String>>,
    ) {
        self.source_metadata
            .borrow_mut()
            .insert(port_id, (node_id, port_serial, profile));
    }
    pub(super) fn remove_port_metadata(&self, port_id: u32) {
        self.source_metadata.borrow_mut().remove(&port_id);
    }

    pub(super) fn set_display_period(&self, period: Duration) {
        self.display_period.set(period);
        self.next_display.set(Instant::now());
    }

    pub(super) fn presentation_due(&self, now: Instant, collection_period: Duration) -> bool {
        // The ordinary timer already paces these observations. Comparing its
        // slightly jittered callbacks against another now+period deadline can
        // skip every other tick. Only faster coherent collection needs a gate.
        let present =
            collection_period >= self.display_period.get() || now >= self.next_display.get();
        if present {
            self.next_display.set(now + self.display_period.get());
        }
        present
    }

    pub(super) fn collection_period(&self) -> Duration {
        let active = self.active.borrow();
        let ready = self
            .samples
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .groups
            .has_ready_group(|source| {
                active
                    .get(&(ObservationKind::NdArray, source))
                    .is_some_and(|sample| {
                        sample.streaming.load(Ordering::Acquire)
                            && sample.link_active.load(Ordering::Acquire)
                            && !sample.failed.load(Ordering::Acquire)
                    })
            });
        if ready {
            groups::COLLECTION_PERIOD.min(self.display_period.get())
        } else {
            self.display_period.get()
        }
    }

    fn refresh_groups(&self) {
        let desired = self.desired.borrow();
        let mut samples = self.samples.lock().unwrap_or_else(|p| p.into_inner());
        samples.groups.configure(&desired);
        self.selections.borrow_mut().retain(|subscriber, _| {
            desired
                .values()
                .any(|subscribers| subscribers.contains(subscriber))
        });
        let selections = self.selections.borrow();
        let masks = desired
            .iter()
            .filter(|((kind, _), _)| *kind == ObservationKind::NdArray)
            .map(|((_, source), subscribers)| {
                let mut mask = subscribers.iter().fold(0, |mask, subscriber| {
                    mask | selections
                        .get(subscriber)
                        .copied()
                        .unwrap_or_default()
                        .mask_bit()
                });
                if samples.groups.contains(*source) {
                    mask |= 1;
                }
                (*source, mask)
            })
            .collect::<HashMap<_, _>>();
        samples.set_ndarray_interests(masks.clone());
        for observation in self.active.borrow().values() {
            let mask = if observation.kind == ObservationKind::Video {
                1
            } else {
                masks.get(&observation.node_id).copied().unwrap_or(0)
            };
            if observation.selection_mask.swap(mask, Ordering::AcqRel) != mask {
                while let Some(frame) = observation.captured.pop() {
                    frame.recycle();
                }
                observation.accept_frame.store(true, Ordering::Release);
            }
            observation.collect_group.store(
                observation.kind == ObservationKind::NdArray
                    && samples.groups.contains(observation.node_id),
                Ordering::Release,
            );
        }
    }

    pub(super) fn advance_retiring_observations(
        &self,
        core: &pw::core::CoreRc,
        sequence: AsyncSeq,
    ) -> Option<String> {
        let mut diagnostic = None;
        self.retiring
            .borrow_mut()
            .retain_mut(|retiring| match retiring.advance(core, sequence) {
                Ok(complete) => !complete,
                Err(error) => {
                    diagnostic = Some(error);
                    false
                }
            });
        diagnostic
    }

    pub(super) fn has_retiring_observations(&self) -> bool {
        !self.retiring.borrow().is_empty()
    }

    pub(super) fn remove_source(&self, core: &pw::core::CoreRc, node_id: u32) -> Option<String> {
        let removed = self
            .active
            .borrow_mut()
            .extract_if(|_, observation| observation.node_id == node_id)
            .map(|(_, observation)| observation)
            .collect::<Vec<_>>();
        self.desired
            .borrow_mut()
            .retain(|(_, desired_node_id), _| *desired_node_id != node_id);
        self.retries
            .borrow_mut()
            .retain(|(_, retry_node_id), _| *retry_node_id != node_id);

        let mut diagnostic = None;
        for observation in removed {
            match RetiringSampleObservation::begin(core, observation) {
                Ok(retiring) => self.retiring.borrow_mut().push(retiring),
                Err(error) => diagnostic = Some(error),
            }
        }
        self.samples
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove_source_frames(node_id);
        self.refresh_groups();
        trim_recycled_samples();
        diagnostic
    }
}

struct ManagedObservation {
    source_serial: u64,
    deadline: Instant,
    link: Cell<Option<(u32, u64)>>,
}

impl ManagedObservation {
    fn new(source_serial: u64) -> Self {
        Self {
            source_serial,
            deadline: Instant::now() + Duration::from_secs(6),
            link: Cell::new(None),
        }
    }

    // A negotiated Link can pause without losing its identity. The deadline
    // bounds initial negotiation, not time spent waiting for more samples.
    fn active(
        &self,
        link: Option<&super::LinkSnapshot>,
        now: Instant,
    ) -> Result<bool, &'static str> {
        let missing = || {
            if self.link.get().is_some() || now >= self.deadline {
                Err("managed observation Link unavailable")
            } else {
                Ok(false)
            }
        };
        let Some(link) = link else { return missing() };
        let Some(serial) = link.object_serial else {
            return missing();
        };
        let identity = (link.id, serial);
        if self.link.get().is_some_and(|pinned| pinned != identity) {
            return Err("managed observation Link replaced");
        }
        match link.state.as_str() {
            "active" | "paused" => {
                self.link.set(Some(identity));
                Ok(link.state == "active")
            }
            "unlinked" => Err("managed observation Link removed"),
            state if state.starts_with("error:") => Err("managed observation Link failed"),
            _ => missing(),
        }
    }
}

fn sample_ports_ready(
    ports: &HashMap<u32, super::PortSnapshot>,
    source: u32,
    (port_id, serial): SourceMetadataPort,
    stream: u32,
) -> bool {
    serial.is_some()
        && ports.get(&port_id).is_some_and(|port| {
            port.node_id == source
                && port.direction == Direction::Output
                && port.object_serial == serial
        })
        && ports
            .values()
            .any(|port| port.node_id == stream && port.direction == Direction::Input)
}

pub(super) fn update_sample_observations(
    core: &pw::core::CoreRc,
    observations: &SampleObservationState,
    model: &Rc<RefCell<PipeWireGraphState>>,
    latest: &GraphSnapshots,
    notifier: &NativeNotifier,
    collection_period: Duration,
) {
    let now = Instant::now();
    let present = observations.presentation_due(now, collection_period);
    if present {
        if !observations.ports.borrow().is_empty() {
            invalidate_port_observations(observations, &model.borrow().observation_snapshot());
        }
        let result = reconcile_sample_observation_state(core, observations, &model.borrow().nodes);
        if let Err(error) = result {
            model.borrow_mut().diagnostic = Some(error);
            publish(model, latest, notifier);
        }
        if observations
            .samples
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .has_invalidations()
        {
            notifier();
        }
    }
    let active = observations.active.borrow();
    let mut model_ref = model.borrow_mut();
    let mut changed = false;
    let mut captured_any = false;
    for ((_kind, node_id), observation) in active.iter() {
        let grouped = observations
            .samples
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .groups
            .contains(*node_id)
            && observation.kind == ObservationKind::NdArray;
        if !present && !grouped {
            continue;
        }
        let stream_node_id = observation.stream_node_id.load(Ordering::Acquire);
        // A faster group can tick after Port replacement but before the next
        // presentation reconciles metadata. Only link the selected incarnation.
        if let Some(managed) = &observation.managed {
            let current = model_ref
                .nodes
                .get(node_id)
                .is_some_and(|n| n.object_serial == Some(managed.source_serial))
                && sample_ports_ready(
                    &model_ref.ports,
                    *node_id,
                    observation.metadata_port,
                    stream_node_id,
                );
            let link = model_ref.links.values().find(|link| {
                current
                    && link.output_node_id == *node_id
                    && link.output_port_id == observation.metadata_port.0
                    && link.input_node_id == stream_node_id
                    && model_ref.ports.get(&link.input_port_id).is_some_and(|p| {
                        p.node_id == stream_node_id && p.direction == Direction::Input
                    })
            });
            let active = managed.active(link, now);
            observation
                .link_active
                .store(active == Ok(true), Ordering::Release);
            if let Err(reason) = active {
                observation.failed.store(true, Ordering::Release);
                *observation
                    .diagnostic
                    .lock()
                    .unwrap_or_else(|p| p.into_inner()) = Some(reason.into());
                continue;
            }
            if active == Ok(false) {
                continue;
            }
        } else if stream_node_id != u32::MAX
            && observation.link.borrow().is_none()
            && sample_ports_ready(
                &model_ref.ports,
                observation.node_id,
                observation.metadata_port,
                stream_node_id,
            )
        {
            match create_sample_link(
                core,
                observation.node_id,
                stream_node_id,
                &model_ref.ports,
                Arc::clone(&observation.diagnostic),
                Arc::clone(&observation.link_active),
                Arc::clone(&observation.failed),
            ) {
                Ok(link) => *observation.link.borrow_mut() = Some(link),
                Err(error) => {
                    model_ref.diagnostic = Some(error);
                    changed = true;
                }
            }
        }
        if let Some(diagnostic) = observation
            .diagnostic
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take()
        {
            model_ref.diagnostic = Some(diagnostic);
            changed = true;
        }
        while let Some(frame) = observation.captured.pop() {
            let source_properties = model_ref
                .nodes
                .get(node_id)
                .map(|node| node.info_properties.as_ref());
            let mut samples = observations
                .samples
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            match frame {
                CapturedSample::AcquisitionBoundary => {
                    samples.retire_acquisition_boundary(*node_id);
                }
                CapturedSample::Video(frame) => samples.replace_video_frame(
                    *node_id,
                    VideoFrameSnapshot {
                        metadata_records: {
                            let mut records = frame.metadata_records.into_owned();
                            metadata::label_header_timeline(&mut records, source_properties);
                            records
                        },
                        trigger_classification: frame.trigger_classification,
                        optical_classification: frame.optical_classification,
                        acquisition: frame.acquisition,
                        #[cfg(any(test, feature = "test-support"))]
                        node_id: *node_id,
                        sample_revision: frame.sample_revision,
                        header: frame.header,
                        width: frame.width,
                        height: frame.height,
                        format: frame.format,
                        pixels: Arc::new(ReusableBytes {
                            bytes: frame.pixels,
                            pool: Some(frame.pool),
                        }),
                    },
                ),
                CapturedSample::NdArray(frame) => {
                    let [rows, columns] = frame.format.display_shape;
                    let frame = NdArrayFrameSnapshot {
                        metadata_records: {
                            let mut records = frame.metadata_records.into_owned();
                            metadata::label_header_timeline(&mut records, source_properties);
                            records
                        },
                        trigger_classification: frame.trigger_classification,
                        optical_classification: frame.optical_classification,
                        acquisition: frame.acquisition,
                        #[cfg(any(test, feature = "test-support"))]
                        node_id: *node_id,
                        sample_revision: frame.sample_revision,
                        header: frame.header,
                        native_shape: frame.format.native.shape().to_vec(),
                        native_rank: frame.format.native.shape().len() as u32,
                        rows,
                        columns,
                        element_type: frame.format.native.element_type(),
                        layout: frame.format.native.layout(),
                        schema: frame.format.schema.clone(),
                        bytes: Arc::new(ReusableBytes {
                            bytes: frame.bytes,
                            pool: Some(frame.pool),
                        }),
                    };
                    samples.groups.receive(*node_id, &frame, now);
                    if present || (samples.ndarray_interest(*node_id) & 1 != 0 && frame.telemetry())
                    {
                        samples.replace_ndarray_frame(*node_id, frame);
                    }
                }
            }
            captured_any = true;
        }
        observation.replenish_buffers();
        observation.accept_frame.store(true, Ordering::Release);
        if observation.streaming.load(Ordering::Acquire)
            && observation.link_active.load(Ordering::Acquire)
            && let Err(error) = observation.stream.trigger_process()
        {
            model_ref.diagnostic = Some(format!(
                "could not request the next sample from node {}: {error}",
                observation.node_id
            ));
            observation.failed.store(true, Ordering::Release);
            changed = true;
        }
    }
    if present {
        let mut samples = observations
            .samples
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let published = samples.publish_groups(now);
        if captured_any || published || samples.has_invalidations() {
            notifier();
        }
    }
    drop(model_ref);
    if changed {
        publish(model, latest, notifier);
    }
    trim_recycled_samples();
}

pub(super) fn set_sample_observation(
    core: &pw::core::CoreRc,
    observations: &SampleObservationState,
    kind: ObservationKind,
    observation: ObservationId,
    node_id: Option<u32>,
    nodes: &HashMap<u32, NodeSnapshot>,
    port: Option<PortObservation>,
) -> Result<(), String> {
    set_selected_sample_observation(
        core,
        observations,
        kind,
        observation,
        node_id,
        nodes,
        port,
        NdArraySelection::default(),
    )
}

#[expect(clippy::too_many_arguments)]
pub(super) fn set_selected_sample_observation(
    core: &pw::core::CoreRc,
    observations: &SampleObservationState,
    kind: ObservationKind,
    observation: ObservationId,
    node_id: Option<u32>,
    nodes: &HashMap<u32, NodeSnapshot>,
    port: Option<PortObservation>,
    selection: NdArraySelection,
) -> Result<(), String> {
    selection.validate().map_err(str::to_owned)?;
    if kind == ObservationKind::NdArray {
        let mut selections = observations.selections.borrow_mut();
        selections.remove(&observation);
        if node_id.is_some() {
            selections.insert(observation.clone(), selection);
        }
    }
    if kind == ObservationKind::NdArray {
        let mut ports = observations.ports.borrow_mut();
        ports.remove(&observation);
        if let Some(port) = port {
            ports.insert(observation.clone(), port);
        }
    }
    let mut desired = observations.desired.borrow_mut();
    set_desired_sample_observation(&mut desired, kind, observation, node_id);
    observations
        .retries
        .borrow_mut()
        .retain(|key, _| desired.contains_key(key));
    drop(desired);
    observations.refresh_groups();
    reconcile_sample_observation_state(core, observations, nodes)
}

pub(super) fn retire_all_sample_observations(
    core: &pw::core::CoreRc,
    observations: &SampleObservationState,
) -> Result<(), String> {
    observations.desired.borrow_mut().clear();
    observations.selections.borrow_mut().clear();
    observations
        .samples
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .groups
        .configure(&DesiredSampleObservations::new());
    observations.ports.borrow_mut().clear();
    observations.retries.borrow_mut().clear();
    let active = observations
        .active
        .borrow_mut()
        .drain()
        .map(|(_, observation)| observation)
        .collect::<Vec<_>>();
    let mut error = None;
    for observation in active {
        match RetiringSampleObservation::begin(core, observation) {
            Ok(retiring) => observations.retiring.borrow_mut().push(retiring),
            Err(retire_error) => error = Some(retire_error),
        }
    }
    trim_recycled_samples();
    error.map_or(Ok(()), Err)
}

fn invalidate_port_observations(state: &SampleObservationState, snapshot: &ClientSnapshot) {
    let stale = state
        .ports
        .borrow()
        .iter()
        .filter(|(_, port)| !port.is_current(snapshot))
        .map(|(observation, _)| observation.clone())
        .collect::<Vec<_>>();
    for observation in stale {
        state.ports.borrow_mut().remove(&observation);
        state.selections.borrow_mut().remove(&observation);
        set_desired_sample_observation(
            &mut state.desired.borrow_mut(),
            ObservationKind::NdArray,
            observation,
            None,
        );
    }
    state.refresh_groups();
}

fn set_desired_sample_observation(
    desired: &mut DesiredSampleObservations,
    kind: ObservationKind,
    observation: ObservationId,
    node_id: Option<u32>,
) {
    desired.retain(|(source_kind, _), subscribers| {
        if *source_kind == kind {
            subscribers.remove(&observation);
        }
        !subscribers.is_empty()
    });
    if let Some(node_id) = node_id {
        desired
            .entry((kind, node_id))
            .or_default()
            .insert(observation);
    }
}

fn reconcile_sample_observation_state(
    core: &pw::core::CoreRc,
    state: &SampleObservationState,
    nodes: &HashMap<u32, NodeSnapshot>,
) -> Result<(), String> {
    let desired = &*state.desired.borrow();
    let observations = &mut *state.active.borrow_mut();
    let retiring = &mut *state.retiring.borrow_mut();
    let retries = &mut *state.retries.borrow_mut();
    let samples = &state.samples;
    let source_metadata = &*state.source_metadata.borrow();
    let now = Instant::now();
    let placements = desired
        .keys()
        .map(|key| (*key, sample_observation_placement(nodes.get(&key.1))))
        .collect::<HashMap<_, _>>();
    let profiles = desired
        .keys()
        .map(|key| (*key, source_metadata_profile(source_metadata, key.1)))
        .collect::<HashMap<_, _>>();
    let retire = observations
        .iter()
        .filter_map(|(key, observation)| {
            (!metadata_matches_observation(
                profiles.get(key),
                observation.metadata_port,
                &observation.metadata,
            ) || should_retire_sample_observation(
                placements.get(key),
                observation.loop_name.as_deref(),
                observation.failed.load(Ordering::Acquire),
            ))
            .then_some(*key)
        })
        .collect::<Vec<_>>();
    let mut error = None;
    for key in retire {
        let Some(observation) = observations.remove(&key) else {
            continue;
        };
        let failed = observation.failed.load(Ordering::Acquire);
        let diagnostic = if failed {
            Some(
                observation
                    .diagnostic
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .take()
                    .unwrap_or_else(|| format!("sample observation for node {} failed", key.1)),
            )
        } else {
            match profiles.get(&key) {
                Some(SourceMetadataProfile::Error(message)) => Some(message.clone()),
                _ => placements
                    .get(&key)
                    .and_then(|placement| placement.as_ref().err())
                    .cloned(),
            }
        };
        if failed && desired.contains_key(&key) {
            retries.insert(key, now + OBSERVATION_RETRY_DELAY);
        } else {
            retries.remove(&key);
        }
        match RetiringSampleObservation::begin(core, observation) {
            Ok(observation) => retiring.push(observation),
            Err(retire_error) => error = Some(retire_error),
        }
        samples
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .retire_frame(key.0, key.1, diagnostic);
    }

    let retiring_keys = retiring
        .iter()
        .map(RetiringSampleObservation::key)
        .collect::<HashSet<_>>();
    for key in desired.keys().copied().collect::<Vec<_>>() {
        if observations.contains_key(&key)
            || retiring_keys.contains(&key)
            || retries.get(&key).is_some_and(|retry| *retry > now)
        {
            continue;
        }
        let setup = match sample_observation_setup(samples, key, &placements[&key], &profiles[&key])
        {
            Ok(Some(setup)) => setup,
            Ok(None) => continue,
            Err(setup_error) => {
                error = Some(setup_error);
                continue;
            }
        };
        let initial_revision = samples
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .last_revision(key.0, key.1);
        let byte_limit = samples
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .sample_byte_limit();
        match create_sample_observation(
            core.clone(),
            key.0,
            &nodes[&key.1],
            state.link_factory.get().is_none(),
            initial_revision,
            byte_limit,
            setup,
        ) {
            Ok(observation) => {
                let mask = if key.0 == ObservationKind::Video {
                    1
                } else {
                    samples
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .ndarray_interest(key.1)
                };
                observation.selection_mask.store(mask, Ordering::Release);
                observation.collect_group.store(
                    samples
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .groups
                        .contains(key.1),
                    Ordering::Release,
                );
                observations.insert(key, observation);
                retries.remove(&key);
            }
            Err(create_error) => {
                retries.insert(key, now + OBSERVATION_RETRY_DELAY);
                error = Some(create_error);
            }
        }
    }
    if observations.is_empty() {
        trim_recycled_samples();
    }
    error.map_or(Ok(()), Err)
}

struct SampleObservationSetup {
    loop_name: Option<String>,
    port: SourceMetadataPort,
    metadata: Vec<parameters::MetadataLayout>,
}

fn sample_observation_setup(
    samples: &Mutex<LatestSamples>,
    key: SampleKey,
    placement: &Result<ObservationPlacement, String>,
    profile: &SourceMetadataProfile,
) -> Result<Option<SampleObservationSetup>, String> {
    match (placement, profile) {
        (Err(error), _) | (_, SourceMetadataProfile::Error(error)) => {
            // Setup can fail before a stream exists to report its retirement.
            samples
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .retire_frame(key.0, key.1, Some(error.clone()));
            Err(error.clone())
        }
        (
            Ok(ObservationPlacement::Ready(loop_name)),
            SourceMetadataProfile::Ready(port, metadata),
        ) => Ok(Some(SampleObservationSetup {
            loop_name: loop_name.clone(),
            port: *port,
            metadata: metadata.clone(),
        })),
        _ => Ok(None),
    }
}

#[derive(Debug, Eq, PartialEq)]
enum ObservationPlacement {
    Pending,
    Ready(Option<String>),
}

fn sample_observation_placement(
    node: Option<&NodeSnapshot>,
) -> Result<ObservationPlacement, String> {
    let Some(node) = node.filter(|node| node.info_properties_received) else {
        // Registry properties do not contain enough information to identify a
        // queue output or its advertised data loop.
        return Ok(ObservationPlacement::Pending);
    };
    if node.queue_id.is_empty()
        || node.device_api != "pipewireao.queue"
        || !node.media_class.ends_with("/Source")
    {
        return Ok(ObservationPlacement::Ready(None));
    }
    let Some(loop_name) = node.info_properties.get("node.loop.name") else {
        // Older queues may omit placement. Preserve their default behavior
        // without claiming separation from a required processing loop.
        return Ok(ObservationPlacement::Ready(None));
    };
    if loop_name.is_empty()
        || loop_name.len() > 15
        || loop_name
            .bytes()
            .any(|byte| matches!(byte, 0 | b'*' | b'?' | b'[' | b']' | b'\\' | b'(' | b')'))
    {
        return Err(format!(
            "sample queue output node {} has an invalid node.loop.name; an exact loop name of 1 through 15 bytes without NUL or glob characters is required",
            node.id
        ));
    }
    Ok(ObservationPlacement::Ready(Some(loop_name.clone())))
}

fn should_retire_sample_observation(
    placement: Option<&Result<ObservationPlacement, String>>,
    loop_name: Option<&str>,
    failed: bool,
) -> bool {
    failed
        || !matches!(placement, Some(Ok(ObservationPlacement::Ready(selected))) if selected.as_deref() == loop_name)
}

#[cfg(test)]
#[path = "sample_observation/tests.rs"]
mod tests;

#[cfg(test)]
#[path = "sample_observation/trigger_tests.rs"]
mod trigger_tests;
