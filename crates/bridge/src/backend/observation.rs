//! Typed discovery, exact-source observation, and direct engineering access.
use crate::{
    engineering::EngineeringSession,
    native_adapter::NativeAdapter,
    observation::{Observation, ObservationRegistry, SharedObservations},
    pipewire_worker::{self, ConnectionStatus, PipeWireWorker, SampleInvalidation},
    wire::{self, RegistryProjection},
};
use pipewireao_gui::client::{
    self, ConnectionGeneration, NdArraySelection, NodeIdentity, ObservationKind, PortObservation,
    SampleSnapshot,
};
use pipewireao_gui::{
    bridge_protocol::{self, Header, Kind},
    engineering::{Event, Request},
};
use std::{
    sync::{Arc, Mutex, Weak},
    time::{Duration, Instant},
};

/// Maximum copied sample size admitted by the restricted profile.
pub const MAX_SAMPLE_BYTES: usize = 8 * 1024 * 1024;
/// Maximum copied sample size admitted by the full observation protocol.
pub const MAX_FULL_SAMPLE_BYTES: usize = 128 * 1024 * 1024;
/// Maximum concurrently retained shared native observation readers.
pub const MAX_SOURCES: usize = 16;
/// Maximum subscribers, including pending admissions and retiring leases.
pub const MAX_SUBSCRIBERS: usize = 64;
pub(crate) const MAX_ROUTE_BYTES: usize = 16 * 1024;
const STALL: Duration = Duration::from_secs(2);

/// Host-admitted observation and direct-engineering capability profile.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Profile {
    /// Read-only queue-source observation with an eight MiB sample budget.
    Restricted,
    /// Native source/port observation and independently enabled engineering.
    Full,
}
impl Profile {
    pub(crate) fn full(self) -> bool {
        self == Self::Full
    }
    /// Maximum owned sample payload bytes admitted by this profile.
    pub fn max_sample_bytes(self) -> usize {
        if self.full() {
            MAX_FULL_SAMPLE_BYTES
        } else {
            MAX_SAMPLE_BYTES
        }
    }
}

/// Desired exact-source observation; admission does not establish stream health.
#[derive(Clone, Debug)]
pub struct SubscriptionRequest {
    /// Current metadata connection generation, native ID, and required serial.
    pub source: NodeIdentity,
    /// Native sample representation to observe.
    pub kind: ObservationKind,
    /// Requested delivery interval, from 20 milliseconds through ten seconds.
    pub period: Duration,
    /// Optional exact ndarray output route, available in the full observation protocol.
    pub port: Option<PortObservation>,
    /// Exact image selection; default retains only the latest unfiltered sample.
    pub selection: NdArraySelection,
}

/// A single owned native registry revision. No native proxies or PODs escape.
#[derive(Clone, Debug)]
pub struct RegistrySnapshot {
    /// Identity of the exact native metadata and engineering connection.
    pub generation: ConnectionGeneration,
    /// Adapter-local ordering token for this registry snapshot.
    pub revision: u64,
    /// Owned graph and parsed advertised control observations.
    pub snapshot: client::GraphSnapshot,
}
/// Parsed source metadata and advertised generic controls from one revision.
#[derive(Clone, Debug)]
pub struct Parameters {
    /// Source properties, including typed observed Props parameters.
    pub node: client::NodeSnapshot,
    /// Advertised controls and their complete value observation, when present.
    pub controls: Option<client::SourceControlObservation>,
}

/// One exact native connection publishes discovery and accepts engineering work.
/// Losing that connection retires it; callers must create a new session and opt in again.
pub struct ObservationSession {
    worker: Option<Arc<ObservationRegistry>>,
    shared: Arc<SharedObservations>,
    profile: Profile,
    engineering: EngineeringSession,
    credit: Arc<Mutex<CreditWindow>>,
}
impl super::Backend {
    /// Open a typed native observation session with its own connection identity.
    /// Engineering requires host permission and an explicit Enable request.
    pub fn observation_session(&self, profile: Profile) -> Result<ObservationSession, String> {
        let allowed = profile.full() && self.config.allow_engineering_controls;
        let remote = self.config.remote.clone();
        let registry = ObservationRegistry::open(|notify| {
            if allowed {
                PipeWireWorker::start(notify, remote)
            } else {
                self.observations
                    .observation_loop()?
                    .connect(remote, notify)
            }
        })?;
        Ok(ObservationSession::new(
            registry,
            Arc::clone(&self.observations),
            profile,
            allowed,
        ))
    }

    pub(crate) fn web_observation_session(
        &self,
        profile: Profile,
        engineering_endpoint: bool,
    ) -> Result<(ObservationSession, u64), String> {
        if engineering_endpoint && profile.full() && self.config.allow_engineering_controls {
            let session = self.observation_session(profile)?;
            let generation = session.raw_snapshot()?.generation;
            Ok((session, generation))
        } else {
            let session = ObservationSession::new(
                self.observations.read_only_registry()?,
                Arc::clone(&self.observations),
                profile,
                false,
            );
            Ok((session, pipewire_worker::next_connection_generation()))
        }
    }
}
impl ObservationSession {
    #[cfg(test)]
    pub(crate) fn from_worker(
        worker: PipeWireWorker,
        shared: Arc<SharedObservations>,
        profile: Profile,
    ) -> Self {
        let worker = Arc::new(ObservationRegistry::new(
            worker,
            tokio::sync::watch::Sender::new(()),
        ));
        Self::new(worker, shared, profile, profile.full())
    }

    fn new(
        worker: Arc<ObservationRegistry>,
        shared: Arc<SharedObservations>,
        profile: Profile,
        allowed: bool,
    ) -> Self {
        Self {
            worker: Some(worker),
            shared,
            profile,
            engineering: EngineeringSession::new(allowed),
            credit: Arc::default(),
        }
    }

    pub(crate) fn raw_snapshot(&self) -> Result<Arc<pipewire_worker::GraphSnapshot>, String> {
        self.worker
            .as_ref()
            .map(|worker| worker.snapshot())
            .ok_or_else(|| "Native observation session is retired".into())
    }

    pub(crate) fn subscribe_profile(
        &self,
        mode: pipewireao_gui::profiling::ProfileMode,
    ) -> Result<pipewire_worker::profiling::Subscription, String> {
        self.worker
            .as_ref()
            .ok_or("Observation retired")?
            .worker
            .lock()
            .map_err(|_| "Worker retired")?
            .subscribe_profile_mode(mode)
    }

    pub(crate) fn registry_changes(&self) -> Result<tokio::sync::watch::Receiver<()>, String> {
        self.worker
            .as_ref()
            .map(|worker| worker.changes())
            .ok_or_else(|| "Native observation session is retired".into())
    }

    pub(crate) fn wire_status(
        &self,
        snapshot: &pipewire_worker::GraphSnapshot,
        sample_path: bool,
    ) -> ConnectionStatus {
        if snapshot.connection_status == ConnectionStatus::Connected
            && (snapshot.core_cookie.is_none() || (sample_path && !self.shared.ready(snapshot)))
        {
            // Native core and source context must be available before admission.
            ConnectionStatus::Connecting
        } else {
            snapshot.connection_status
        }
    }

    pub(crate) fn registry_message(
        &self,
        snapshot: &Arc<pipewire_worker::GraphSnapshot>,
        status: ConnectionStatus,
        sample_path: bool,
        request_id: u64,
        generation: u64,
    ) -> Result<Vec<u8>, String> {
        let projection = if sample_path {
            RegistryProjection::Samples
        } else {
            RegistryProjection::Full
        };
        let payload = self
            .worker
            .as_ref()
            .ok_or("Native observation session is retired")?
            .payload(snapshot, status, projection)?;
        bridge_protocol::encode(
            Header {
                kind: Kind::Registry,
                request_id,
                generation,
            },
            &payload,
            wire::MAX_REPLY,
        )
    }

    /// Return the exact outstanding sample credit, including after dropping its subscription.
    /// Wrong, repeated, or expired acknowledgements never release another credit.
    pub fn acknowledge(&self, id: u64) -> Result<(), String> {
        acknowledge(&self.credit, id)
    }
    /// Whether a delivered sample still occupies this session's sole sample credit.
    pub fn has_outstanding(&self) -> bool {
        self.credit
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .outstanding
            .is_some()
    }
    /// Whether the two-second acknowledgement deadline has permanently expired.
    pub fn expired(&self) -> bool {
        credit_expired(&self.credit, Instant::now())
    }
    /// Copy the current graph, connection state, and parsed control observations.
    pub fn registry(&self) -> Result<RegistrySnapshot, String> {
        let native = self.raw_snapshot()?;
        Ok(RegistrySnapshot {
            generation: ConnectionGeneration(native.generation),
            revision: native.revision,
            snapshot: NativeAdapter::project_graph(&native),
        })
    }
    /// Inspect parsed advertised properties and the complete observed Props state.
    pub fn parameters(&self, source: NodeIdentity) -> Result<Parameters, String> {
        let native = self.raw_snapshot()?;
        verify_identity(&native, source)?;
        let mut graph = NativeAdapter::project_graph(&native);
        let node = graph
            .nodes
            .into_iter()
            .find(|node| node.identity == Some(source))
            .ok_or("Source is no longer available")?;
        let controls = graph
            .controls
            .drain(..)
            .find(|controls| controls.source == source);
        Ok(Parameters { node, controls })
    }
    /// Admit one desired observation against fresh native identity and profile facts.
    /// One active subscription and one outstanding sample credit are permitted
    /// per session. Dropping a subscription does not acknowledge a delivery.
    pub fn subscribe(&self, request: SubscriptionRequest) -> Result<SampleSubscription, String> {
        let snapshot = self.raw_snapshot()?;
        admit_subscription(&snapshot, self.profile, &request)?;
        let lease = CreditLease::reserve(&self.credit)?;
        let observation =
            self.shared
                .subscribe_selected(&snapshot, &request, self.profile.full())?;
        Ok(SampleSubscription {
            worker: Arc::downgrade(
                self.worker
                    .as_ref()
                    .ok_or("Native observation session is retired")?,
            ),
            profile: self.profile,
            request: request.clone(),
            observation,
            revision: None,
            history: None,
            next_delivery: Instant::now(),
            credit: lease,
            retired: false,
        })
    }
    /// Submit a typed direct-engineering request on the registry's exact worker.
    /// The generation and increasing correlation ID are mandatory; Enable is
    /// required before mutation. Submission does not establish value adoption.
    pub fn engineering_request(
        &mut self,
        generation: u64,
        id: u64,
        request: Request,
    ) -> Result<Option<Event>, String> {
        let worker = self
            .worker
            .as_ref()
            .ok_or("Native observation session is retired")?;
        self.engineering.request(
            &worker.worker.lock().unwrap_or_else(|p| p.into_inner()),
            generation,
            id,
            request,
        )
    }
    /// Drain correlated engineering outcomes and retire the worker on uncertainty.
    /// Unknown outcomes are returned once and are never retried or rebound.
    pub fn poll_engineering(&mut self) -> Vec<(u64, Event)> {
        let Some(worker) = self.worker.as_ref() else {
            return Vec::new();
        };
        if !self.engineering.allowed() {
            return Vec::new();
        }
        let events = self
            .engineering
            .poll(&worker.worker.lock().unwrap_or_else(|p| p.into_inner()));
        if self.engineering.needs_teardown() {
            self.worker.take();
        }
        events
    }
    pub(crate) fn engineering_pending(&self) -> bool {
        self.engineering.has_pending_request()
    }

    /// Whether native uncertainty has retired this session without replay.
    pub fn needs_teardown(&self) -> bool {
        self.worker.is_none() || self.engineering.needs_teardown()
    }
}

pub(crate) fn verify_identity(
    snapshot: &pipewire_worker::GraphSnapshot,
    source: NodeIdentity,
) -> Result<(), String> {
    if snapshot.generation != source.connection_generation.0
        || snapshot.connection_status != ConnectionStatus::Connected
    {
        return Err("Native connection identity changed or disconnected".into());
    }
    let serial = source.object_serial.ok_or("Source serial is missing")?;
    if !snapshot
        .nodes
        .iter()
        .any(|node| u64::from(node.id) == source.object_id && node.object_serial == Some(serial))
    {
        return Err("Source is missing or its serial changed".into());
    }
    Ok(())
}
pub(crate) fn admit_subscription(
    snapshot: &pipewire_worker::GraphSnapshot,
    profile: Profile,
    request: &SubscriptionRequest,
) -> Result<(), String> {
    verify_identity(snapshot, request.source)?;
    request
        .selection
        .validate()
        .map_err(|error| error.to_string())?;
    if request.kind != ObservationKind::NdArray && !request.selection.is_raw() {
        return Err("Classification selection requires ndarray observation".into());
    }
    if !(Duration::from_millis(20)..=Duration::from_secs(10)).contains(&request.period) {
        return Err("Sample period must be 20..10000 ms".into());
    }
    let node = snapshot
        .nodes
        .iter()
        .find(|node| u64::from(node.id) == request.source.object_id)
        .ok_or("Source is missing")?;
    let queue = node.device_api == "pipewireao.queue"
        && !node.queue_id.is_empty()
        && node.media_class.ends_with("/Source");
    let native = match request.kind {
        ObservationKind::Video => node.media_class == "Video/Source",
        ObservationKind::NdArray => matches!(
            node.media_class.as_str(),
            "Data/Source" | "Stream/Output/Application"
        ),
    };
    if (!profile.full() && !queue) || (profile.full() && !native) {
        return Err("Source is outside the negotiated observation profile".into());
    }
    if let Some(port) = &request.port {
        if !profile.full()
            || request.kind != ObservationKind::NdArray
            || port.source != request.source
            || !port.is_current(&snapshot.observation_snapshot())
        {
            return Err("Exact observation port proof is stale".into());
        }
        if serde_json::to_vec(port).map_err(|e| e.to_string())?.len() > MAX_ROUTE_BYTES {
            return Err("Exact port proof exceeds request limit".into());
        }
    }
    Ok(())
}

#[derive(Default)]
struct CreditWindow {
    next: u64,
    outstanding: Option<(u64, Instant)>,
    active: bool,
    retired: bool,
}
struct CreditLease(Arc<Mutex<CreditWindow>>);
impl CreditLease {
    fn reserve(window: &Arc<Mutex<CreditWindow>>) -> Result<Self, String> {
        if credit_expired(window, Instant::now()) {
            return Err("Sample acknowledgement timed out".into());
        }
        let mut credit = window.lock().unwrap_or_else(|p| p.into_inner());
        if credit.active || credit.outstanding.is_some() {
            return Err("Sample subscription or credit is occupied".into());
        }
        credit.active = true;
        Ok(Self(Arc::clone(window)))
    }
}
impl Drop for CreditLease {
    fn drop(&mut self) {
        self.0.lock().unwrap_or_else(|p| p.into_inner()).active = false;
    }
}
fn credit_expired(window: &Mutex<CreditWindow>, now: Instant) -> bool {
    let mut credit = window.lock().unwrap_or_else(|p| p.into_inner());
    if credit
        .outstanding
        .is_some_and(|(_, deadline)| now >= deadline)
    {
        credit.retired = true;
    }
    credit.retired
}
fn acknowledge(window: &Mutex<CreditWindow>, id: u64) -> Result<(), String> {
    if credit_expired(window, Instant::now()) {
        return Err("Sample acknowledgement timed out".into());
    }
    let mut credit = window.lock().unwrap_or_else(|p| p.into_inner());
    if credit.outstanding.map(|(pending, _)| pending) != Some(id) {
        return Err("Unexpected sample acknowledgement".into());
    }
    credit.outstanding = None;
    Ok(())
}

/// One copied scientific sample occupying the session's acknowledgement credit.
#[derive(Clone, Debug)]
pub struct SampleDelivery {
    /// Monotonically increasing session-local acknowledgement identity.
    pub id: u64,
    /// Absolute deadline shared by delivery and acknowledgement.
    pub deadline: Instant,
    /// Owned sample with the admitting metadata session's exact source identity.
    pub sample: SampleSnapshot,
}
/// Independent bounded latest-sample credit. Polling also observes invalidation
/// while credit is occupied. A failed or expired subscription is never rebound.
pub struct SampleSubscription {
    worker: Weak<ObservationRegistry>,
    profile: Profile,
    request: SubscriptionRequest,
    observation: Observation,
    revision: Option<u64>,
    pub(crate) history: Option<client::HistoryReader>,
    next_delivery: Instant,
    credit: CreditLease,
    retired: bool,
}
impl SampleSubscription {
    fn history_prefix(&mut self, sample: &SampleSnapshot) -> Vec<u8> {
        let (Some(after), SampleSnapshot::NdArray(frame)) = (&mut self.history, sample) else {
            return vec![];
        };
        self.observation.history(frame, after)
    }
    /// Deliver the latest new revision when due and credit is free.
    /// Identity, route, native failure, and deadline checks continue while credit
    /// is occupied. Missed intermediate samples are discarded without pacing a source.
    pub fn poll(&mut self) -> Result<Option<SampleDelivery>, String> {
        self.poll_at(Instant::now())
    }
    /// Check source retirement and occupied-credit deadlines without delivering a sample.
    pub fn validate(&mut self) -> Result<(), String> {
        self.current_sample(Instant::now(), None).map(|_| ())
    }
    pub(crate) fn changes(&mut self) -> &mut tokio::sync::watch::Receiver<()> {
        self.observation.changes()
    }

    pub(crate) fn next_wake(&self, now: Instant) -> Option<Instant> {
        let credit = self.credit.0.lock().unwrap_or_else(|p| p.into_inner());
        credit
            .outstanding
            .map(|(_, deadline)| deadline)
            .or_else(|| (self.next_delivery > now).then_some(self.next_delivery))
    }

    fn current_sample(
        &mut self,
        now: Instant,
        snapshot: Option<&pipewire_worker::GraphSnapshot>,
    ) -> Result<Option<Arc<SampleSnapshot>>, String> {
        if self.retired {
            return Err("Sample subscription is retired".into());
        }
        let validate = |snapshot: &pipewire_worker::GraphSnapshot| {
            admit_subscription(snapshot, self.profile, &self.request)?;
            self.observation.verify_context(snapshot)
        };
        let validation = match snapshot {
            Some(snapshot) => validate(snapshot),
            None => self
                .worker
                .upgrade()
                .ok_or_else(|| "Native observation session is retired".to_owned())
                .and_then(|worker| {
                    let snapshot = worker.snapshot();
                    validate(&snapshot)
                }),
        };
        if let Err(error) = validation {
            self.retired = true;
            return Err(error);
        }
        let sample = match self.observation.poll() {
            Ok(sample) => sample,
            Err(error) => {
                self.retired = true;
                return Err(error);
            }
        };
        if credit_expired(&self.credit.0, now) {
            self.retired = true;
            return Err("Sample acknowledgement timed out".into());
        }
        Ok(sample)
    }
    fn poll_at(&mut self, now: Instant) -> Result<Option<SampleDelivery>, String> {
        Ok(self.poll_snapshot(now, None)?.map(|(delivery, _)| delivery))
    }

    pub(crate) fn poll_snapshot(
        &mut self,
        now: Instant,
        snapshot: Option<&pipewire_worker::GraphSnapshot>,
    ) -> Result<Option<(SampleDelivery, Vec<u8>)>, String> {
        // Mark only publications visible before reading the latest sample.
        // A publication racing the read still leaves a wakeup for the socket.
        self.changes().borrow_and_update();
        let sample = self.current_sample(now, snapshot)?;
        if self
            .credit
            .0
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .outstanding
            .is_some()
            || now < self.next_delivery
        {
            return Ok(None);
        }
        let Some(sample) = sample else {
            return Ok(None);
        };
        if self.revision == Some(sample.sample_revision()) {
            return Ok(None);
        }
        let deadline = now + STALL;
        let id = {
            let mut credit = self.credit.0.lock().unwrap_or_else(|p| p.into_inner());
            if credit.outstanding.is_some() {
                return Ok(None);
            }
            credit.next = credit.next.checked_add(1).ok_or("Sample ID exhausted")?;
            let id = credit.next;
            credit.outstanding = Some((id, deadline));
            id
        };
        self.revision = Some(sample.sample_revision());
        let next = self.next_delivery + self.request.period;
        self.next_delivery = if next > now {
            next
        } else {
            now + self.request.period
        };
        // The ring is keyed by the native reader's generation. Look up its exact
        // watermark before projecting the live sample into the registry session.
        let prefix = self.history_prefix(&sample);
        let mut sample = (*sample).clone();
        match &mut sample {
            SampleSnapshot::Video(frame) => frame.source = self.request.source,
            SampleSnapshot::NdArray(frame) => frame.source = self.request.source,
        }
        Ok(Some((
            SampleDelivery {
                id,
                deadline,
                sample,
            },
            prefix,
        )))
    }
    /// Whether this subscription is retired or its acknowledgement deadline expired.
    pub fn expired(&self) -> bool {
        self.retired || credit_expired(&self.credit.0, Instant::now())
    }
    /// Return the exact outstanding session credit while this subscription is healthy.
    pub fn acknowledge(&mut self, id: u64) -> Result<(), String> {
        if self.retired {
            return Err("Sample subscription is retired".into());
        }
        acknowledge(&self.credit.0, id)
    }
    /// Change the requested delivery interval without rebinding the native source.
    /// The interval must remain between 20 milliseconds and ten seconds.
    pub fn set_period(&mut self, period: Duration) -> Result<(), String> {
        if self.retired {
            return Err("Sample subscription is retired".into());
        }
        self.observation.set_period(period)?;
        self.request.period = period;
        self.next_delivery = Instant::now() + period;
        Ok(())
    }
}

pub(crate) fn check_invalidation(
    samples: &pipewire_worker::SamplePollSnapshot,
    source: NodeIdentity,
    kind: ObservationKind,
    previous_revision: Option<u64>,
) -> Result<(), String> {
    if let Some((_, invalidation)) = samples.invalidations.iter().find(|(key, invalidation)| {
        *key == (kind, source.object_id as u32)
            && (kind != ObservationKind::NdArray
                || previous_revision.is_some()
                || matches!(invalidation, SampleInvalidation::Retired(_)))
    }) {
        return Err(match invalidation {
            SampleInvalidation::Retired(Some(diagnostic)) => diagnostic.clone(),
            _ => "sample observation invalidated; discard cached data and reconnect".into(),
        });
    }
    Ok(())
}
/// Copy out of native reusable pool storage before a consumer sees a sample.
#[cfg(test)]
pub(crate) fn copy_sample_for_limit(
    samples: pipewire_worker::SamplePollSnapshot,
    source: NodeIdentity,
    kind: ObservationKind,
    previous_revision: Option<u64>,
    max_sample: usize,
) -> Result<Option<SampleSnapshot>, String> {
    copy_selected_sample_for_limit(
        samples,
        source,
        kind,
        previous_revision,
        max_sample,
        NdArraySelection::default(),
    )
}

pub(crate) fn copy_selected_sample_for_limit(
    mut samples: pipewire_worker::SamplePollSnapshot,
    source: NodeIdentity,
    kind: ObservationKind,
    previous_revision: Option<u64>,
    max_sample: usize,
    selection: NdArraySelection,
) -> Result<Option<SampleSnapshot>, String> {
    check_invalidation(&samples, source, kind, previous_revision)?;
    let node: u32 = source
        .object_id
        .try_into()
        .map_err(|_| "Invalid source ID")?;
    source.object_serial.ok_or("Missing source serial")?;
    Ok(match kind {
        ObservationKind::Video => {
            let Some(frame) = samples.video_frames.remove(&node) else {
                return Ok(None);
            };
            if previous_revision == Some(frame.sample_revision) {
                return Ok(None);
            }
            if frame.pixels.len() > max_sample {
                return Err("sample exceeds network byte budget".into());
            }
            Some(SampleSnapshot::Video(client::VideoFrameSnapshot {
                metadata_records: frame.metadata_records,
                trigger_classification: frame.trigger_classification,
                optical_classification: frame.optical_classification,
                acquisition: frame.acquisition,
                source,
                sample_revision: frame.sample_revision,
                header: frame.header,
                width: frame.width,
                height: frame.height,
                format: match frame.format {
                    pipewire_worker::VideoPixelFormat::Gray8 => client::VideoPixelFormat::Gray8,
                    pipewire_worker::VideoPixelFormat::Gray16Le => {
                        client::VideoPixelFormat::Gray16Le
                    }
                },
                pixels: Arc::new(client::SampleBytes::new(frame.pixels.to_vec())),
            }))
        }
        ObservationKind::NdArray => {
            let Some(frame) = samples.ndarray_frame_selected(node, selection) else {
                return Ok(None);
            };
            if previous_revision == Some(frame.sample_revision) {
                return Ok(None);
            }
            if frame.bytes.len() > max_sample {
                return Err("sample exceeds network byte budget".into());
            }
            Some(SampleSnapshot::NdArray(
                crate::native_adapter::raw_snapshot(
                    source,
                    frame.clone(),
                    selection
                        .is_raw()
                        .then(|| samples.ndarray_history.remove(&node))
                        .flatten(),
                ),
            ))
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipewire_worker::{
        GraphSnapshot, NodeSnapshot, ReusableBytes, VideoFrameSnapshot, VideoPixelFormat,
    };
    fn source() -> NodeIdentity {
        NodeIdentity::with_object_serial(ConnectionGeneration(7), 3, Some(9))
    }
    fn snapshot() -> GraphSnapshot {
        GraphSnapshot {
            generation: 7,
            core_cookie: Some(crate::observation::TEST_CORE_COOKIE),
            revision: 12,
            connection_status: ConnectionStatus::Connected,
            nodes: vec![NodeSnapshot {
                id: 3,
                object_serial: Some(9),
                media_class: "Video/Source".into(),
                device_api: "pipewireao.queue".into(),
                queue_id: "owned-source".into(),
                name: "camera-preview".into(),
                ..Default::default()
            }],
            ..Default::default()
        }
    }
    fn request() -> SubscriptionRequest {
        SubscriptionRequest {
            source: source(),
            kind: ObservationKind::Video,
            period: Duration::from_millis(20),
            port: None,
            selection: NdArraySelection::default(),
        }
    }
    fn native_sample(bytes: Vec<u8>) -> pipewire_worker::SamplePollSnapshot {
        let mut samples = pipewire_worker::SamplePollSnapshot {
            video_frames: Default::default(),
            ndarray_frames: Default::default(),
            ndarray_history: Default::default(),
            ndarray_pair_frames: Default::default(),
            ndarray_optical_frames: Default::default(),
            ndarray_trigger_frames: Default::default(),
            invalidations: Vec::new(),
            ndarray_groups: Default::default(),
            invalidated_groups: Vec::new(),
        };
        samples.video_frames.insert(
            3,
            VideoFrameSnapshot {
                metadata_records: Vec::new(),
                trigger_classification: None,
                optical_classification: None,
                acquisition: None,
                node_id: 3,
                sample_revision: 4,
                header: Some(client::SampleHeader {
                    sequence: 44,
                    flags: 0,
                    offset: 0,
                    timestamp_nanoseconds: Some(123),
                    discontinuity: false,
                    corrupted: false,
                }),
                width: bytes.len() as u32,
                height: 1,
                format: VideoPixelFormat::Gray8,
                pixels: Arc::new(ReusableBytes::for_test(bytes)),
            },
        );
        samples
    }
    #[test]
    fn typed_engineering_payload_is_rejected_before_native_lookup() {
        use client::{LocalRequestId, PropertyKey, PropertyValue};
        let mut session = ObservationSession::from_worker(
            PipeWireWorker::for_test_snapshot(snapshot()),
            Arc::new(SharedObservations::new("unused".into())),
            Profile::Full,
        );
        session
            .engineering_request(7, 1, Request::Enable(true))
            .unwrap();
        for value in ["x".repeat(4097), "bad\0value".into()] {
            let error = session
                .engineering_request(
                    7,
                    2,
                    Request::SetProperty {
                        request: LocalRequestId(2),
                        node: 3,
                        serial: 9,
                        info_revision: 1,
                        props_revision: 1,
                        key: PropertyKey::Name("name".into()),
                        value: PropertyValue::String(value),
                    },
                )
                .unwrap_err();
            assert!(error.contains("Engineering text"), "{error}");
        }
        // The POD decoder rejects these before native request correlation too.
        assert!(
            session
                .engineering_request(7, 2, Request::Enable(false))
                .is_ok()
        );
    }
    #[test]
    fn consumer_reads_typed_registry_parameters_and_copied_samples() {
        let session = ObservationSession::from_worker(
            PipeWireWorker::for_test_snapshot(snapshot()),
            Arc::new(SharedObservations::new("unused".into())),
            Profile::Restricted,
        );
        let registry = session.registry().unwrap();
        assert_eq!(registry.generation, ConnectionGeneration(7));
        assert_eq!(registry.revision, 12);
        assert_eq!(registry.snapshot.nodes[0].name, "camera-preview");
        assert_eq!(
            session.parameters(source()).unwrap().node.identity,
            Some(source())
        );
        let native = native_sample(vec![1, 2, 3]);
        let pool_bytes = Arc::clone(&native.video_frames[&3].pixels);
        let sample = copy_sample_for_limit(
            native,
            source(),
            ObservationKind::Video,
            None,
            MAX_SAMPLE_BYTES,
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            Arc::strong_count(&pool_bytes),
            1,
            "consumer must not retain native pool storage"
        );
        let SampleSnapshot::Video(frame) = sample else {
            panic!("wrong kind")
        };
        assert_eq!(&**frame.pixels, &[1, 2, 3]);
        assert_eq!(frame.header.unwrap().sequence, 44);
    }
    #[test]
    fn typed_admission_rejects_stale_identity_and_invalid_period_without_starting_reader() {
        let graph = snapshot();
        let valid = request();
        assert!(admit_subscription(&graph, Profile::Restricted, &valid).is_ok());
        for mutation in 0..5 {
            let mut request = valid.clone();
            match mutation {
                0 => request.source.connection_generation = ConnectionGeneration(8),
                1 => request.source.object_serial = Some(10),
                2 => request.source.object_serial = None,
                3 => request.period = Duration::from_millis(19),
                4 => request.period = Duration::from_millis(10001),
                _ => unreachable!(),
            }
            assert!(
                admit_subscription(&graph, Profile::Restricted, &request).is_err(),
                "mutation {mutation}"
            );
        }
        let mut replaced = graph;
        replaced.nodes[0].object_serial = Some(10);
        assert!(admit_subscription(&replaced, Profile::Full, &valid).is_err());
    }
    #[test]
    fn typed_copy_enforces_profile_limit_and_keeps_native_identity() {
        assert_eq!(Profile::Restricted.max_sample_bytes(), MAX_SAMPLE_BYTES);
        assert_eq!(Profile::Full.max_sample_bytes(), MAX_FULL_SAMPLE_BYTES);
        assert!(
            copy_sample_for_limit(
                native_sample(vec![0; 5]),
                source(),
                ObservationKind::Video,
                None,
                4
            )
            .is_err()
        );
        assert!(
            copy_sample_for_limit(
                native_sample(vec![0; 4]),
                source(),
                ObservationKind::Video,
                Some(4),
                4
            )
            .unwrap()
            .is_none()
        );
        let sample = copy_sample_for_limit(
            native_sample(vec![0; 4]),
            source(),
            ObservationKind::Video,
            None,
            4,
        )
        .unwrap()
        .unwrap();
        assert_eq!(sample.source(), source());
    }
    #[test]
    fn history_before_remapping_a_reader_to_the_registry_generation() {
        let mut graph = snapshot();
        graph.nodes[0].media_class = "Data/Source".into();
        let session = ObservationSession::from_worker(
            PipeWireWorker::for_test_snapshot(graph),
            Arc::new(SharedObservations::new("unused".into())),
            Profile::Restricted,
        );
        let request = SubscriptionRequest {
            kind: ObservationKind::NdArray,
            ..request()
        };
        let reader = NodeIdentity {
            connection_generation: ConnectionGeneration(42),
            ..request.source
        };
        let frames = [1, 2].map(|sequence| {
            SampleSnapshot::NdArray(client::NdArrayFrameSnapshot {
                source: reader,
                sample_revision: sequence,
                header: Some(client::SampleHeader {
                    sequence,
                    flags: 0,
                    offset: 0,
                    timestamp_nanoseconds: Some(sequence as i64 * 100),
                    discontinuity: false,
                    corrupted: false,
                }),
                metadata_records: vec![],
                acquisition: None,
                trigger_classification: None,
                optical_classification: None,
                native_shape: vec![1],
                native_rank: 1,
                rows: 1,
                columns: 1,
                element_type: client::NdArrayElementType::F32Le,
                layout: client::NdArrayLayout::RowMajor,
                schema: "bridge/test-f32/1".into(),
                bytes: Arc::new(client::SampleBytes::new(
                    (sequence as f32).to_le_bytes().to_vec(),
                )),
            })
        });
        let watermark = frames[1].clone();
        let observation = session
            .shared
            .subscribe_owned_for_test(reader, request.kind, request.period, frames)
            .unwrap();
        let mut sub = SampleSubscription {
            worker: Arc::downgrade(session.worker.as_ref().unwrap()),
            profile: Profile::Restricted,
            request,
            observation,
            revision: None,
            history: Some(client::HistoryReader::default()),
            next_delivery: Instant::now(),
            credit: CreditLease::reserve(&session.credit).unwrap(),
            retired: false,
        };
        let (delivery, prefix) = sub.poll_snapshot(Instant::now(), None).unwrap().unwrap();
        assert_eq!(delivery.sample.source(), source());
        assert_eq!(delivery.sample.sample_revision(), 2);
        assert_eq!(prefix.len(), 17 + 4);
        assert_eq!(prefix[..8], 1_u64.to_le_bytes());
        assert_eq!(prefix[17..], 1_f32.to_le_bytes());
        assert!(sub.history_prefix(&watermark).is_empty());
    }

    #[test]
    fn typed_credit_rejects_wrong_ack_and_retires_stalled_or_detached_consumer() {
        let session = ObservationSession::from_worker(
            PipeWireWorker::for_test_snapshot(snapshot()),
            Arc::new(SharedObservations::new("unused".into())),
            Profile::Restricted,
        );
        let sample = copy_sample_for_limit(
            native_sample(vec![1]),
            source(),
            ObservationKind::Video,
            None,
            4,
        )
        .unwrap()
        .unwrap();
        let observation = session
            .shared
            .subscribe_owned_for_test(
                source(),
                ObservationKind::Video,
                Duration::from_millis(20),
                [sample],
            )
            .unwrap();
        let mut sub = SampleSubscription {
            worker: Arc::downgrade(session.worker.as_ref().unwrap()),
            profile: Profile::Restricted,
            request: request(),
            observation,
            revision: None,
            history: None,
            next_delivery: Instant::now(),
            credit: CreditLease::reserve(&session.credit).unwrap(),
            retired: false,
        };
        let now = Instant::now();
        sub.next_delivery = now;
        let first = sub.poll_at(now).unwrap().unwrap();
        assert_eq!(first.deadline, now + STALL);
        assert_eq!(sub.next_wake(now), Some(first.deadline));
        assert_eq!(first.sample.source(), source());
        assert!(
            sub.poll_at(now + Duration::from_millis(20))
                .unwrap()
                .is_none()
        );
        assert!(sub.acknowledge(first.id + 1).is_err());
        sub.acknowledge(first.id).unwrap();
        assert_eq!(sub.next_wake(now), Some(now + Duration::from_millis(20)));
        assert_eq!(sub.next_wake(now + Duration::from_millis(20)), None);
        assert!(
            sub.poll_at(now + Duration::from_millis(20))
                .unwrap()
                .is_none(),
            "unchanged revision must not redeliver"
        );
        sub.credit.0.lock().unwrap().outstanding = Some((2, now));
        assert!(sub.poll_at(now + STALL).unwrap_err().contains("timed out"));
        assert!(sub.acknowledge(2).is_err());
        drop(session);
        assert!(sub.poll().is_err());
    }
    #[test]
    fn dropping_and_resubscribing_cannot_reset_credit_or_reuse_frame_ids() {
        let session = ObservationSession::from_worker(
            PipeWireWorker::for_test_snapshot(snapshot()),
            Arc::new(SharedObservations::new("unused".into())),
            Profile::Restricted,
        );
        let subscription = || {
            let credit = CreditLease::reserve(&session.credit).unwrap();
            let sample = copy_sample_for_limit(
                native_sample(vec![1]),
                source(),
                ObservationKind::Video,
                None,
                4,
            )
            .unwrap()
            .unwrap();
            let observation = session
                .shared
                .subscribe_owned_for_test(
                    source(),
                    ObservationKind::Video,
                    request().period,
                    [sample],
                )
                .unwrap();
            SampleSubscription {
                worker: Arc::downgrade(session.worker.as_ref().unwrap()),
                profile: Profile::Restricted,
                request: request(),
                observation,
                revision: None,
                history: None,
                next_delivery: Instant::now(),
                credit,
                retired: false,
            }
        };
        let mut first = subscription();
        assert!(
            session.subscribe(request()).is_err(),
            "only one active subscription per session"
        );
        let first_id = first.poll().unwrap().unwrap().id;
        drop(first);
        assert!(session.has_outstanding());
        assert!(
            session.subscribe(request()).is_err(),
            "drop cannot restore occupied credit"
        );
        session.acknowledge(first_id).unwrap();
        let mut second = subscription();
        let second_id = second.poll().unwrap().unwrap().id;
        assert!(second_id > first_id);
        assert!(
            session.acknowledge(first_id).is_err(),
            "old acknowledgement cannot release new credit"
        );
        assert!(session.has_outstanding());
        session.acknowledge(second_id).unwrap();
        assert!(!session.has_outstanding());
    }

    #[test]
    fn typed_engineering_uses_registry_generation_and_requires_explicit_opt_in() {
        let mut session = ObservationSession::from_worker(
            PipeWireWorker::for_test_snapshot(snapshot()),
            Arc::new(SharedObservations::new("unused".into())),
            Profile::Full,
        );
        let generation = session.registry().unwrap().generation.0;
        assert!(matches!(
            session
                .engineering_request(generation, 1, Request::Enable(true))
                .unwrap(),
            Some(Event::Enabled(true))
        ));
        assert!(
            session
                .engineering_request(generation + 1, 2, Request::Enable(true))
                .is_err()
        );
        assert!(
            session
                .engineering_request(generation, 1, Request::Enable(true))
                .is_err(),
            "correlation cannot be reused"
        );
        let mut restricted = ObservationSession::from_worker(
            PipeWireWorker::for_test_snapshot(snapshot()),
            Arc::new(SharedObservations::new("unused".into())),
            Profile::Restricted,
        );
        assert!(
            restricted
                .engineering_request(generation, 1, Request::Enable(true))
                .is_err()
        );
    }
}
