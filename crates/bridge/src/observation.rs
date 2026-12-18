//! One bounded native reader and latest owned sample per exact source.

mod registry;

pub(crate) use registry::ObservationRegistry;
use registry::ReadOnlyRegistries;

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Condvar, Mutex},
    time::{Duration, Instant},
};

mod recorder;
pub(crate) use recorder::Recorder;
#[cfg(test)]
use std::thread::{self, JoinHandle};

use pipewireao_gui::client::{
    ConnectionGeneration, NdArraySelection, NodeIdentity, ObservationId, ObservationKind,
    ViewBinding,
};

use tokio::sync::watch;

use crate::backend::observation::{
    MAX_FULL_SAMPLE_BYTES, MAX_ROUTE_BYTES, MAX_SAMPLE_BYTES, MAX_SOURCES, MAX_SUBSCRIBERS,
    copy_selected_sample_for_limit,
};
use crate::pipewire_worker::{
    ConnectionStatus, GraphSnapshot, ObservationLoop, ObservationSource, PipeWireWorker,
};
use pipewireao_gui::{client::SampleSnapshot, rtc::RtcSessionRecord};

const POLL: Duration = Duration::from_millis(20);
const STARTUP: Duration = Duration::from_secs(5);
#[cfg(test)]
pub(super) const TEST_CORE_COOKIE: u32 = 1;

#[derive(Clone, Eq, Ord, PartialEq, PartialOrd)]
struct Context {
    remote: Arc<str>,
    core_cookie: u32,
    session: Option<SessionEndpoint>,
}

#[derive(Clone, Eq, Ord, PartialEq, PartialOrd)]
struct SessionEndpoint {
    record: Arc<RtcSessionRecord>,
    id: u32,
    serial: u64,
}

impl SessionEndpoint {
    fn matches(&self, node: &crate::pipewire_worker::NodeSnapshot) -> bool {
        node.id == self.id
            && node.object_serial == Some(self.serial)
            && node.name == self.record.node_name
            && node.info_properties_received
            && self
                .record
                .verify_endpoint_properties(self.serial, &node.info_properties)
                .is_ok()
    }
}

#[derive(Clone, Eq, Ord, PartialEq, PartialOrd)]
struct Source {
    context: Context,
    kind: ObservationKind,
    id: u32,
    serial: u64,
    full: bool,
    /// Canonical complete route proof, with observer-local generation removed.
    route: Option<String>,
}

struct Entry {
    port: Option<pipewireao_gui::client::PortObservation>,
    state: Mutex<EntryState>,
    changed: Condvar,
    samples_changed: watch::Sender<()>,
    worker: Mutex<Option<SourceWorker>>,
}

enum SourceWorker {
    Native(ObservationSource),
    #[cfg(test)]
    Test(JoinHandle<()>),
}

impl SourceWorker {
    fn retire(self) {
        match self {
            Self::Native(source) => drop(source),
            #[cfg(test)]
            Self::Test(thread) => {
                let _ = thread.join();
            }
        }
    }
}

#[derive(Default)]
struct EntryState {
    history: pipewireao_gui::client::ObservationHistory,
    retention: Option<(u64, f64, recorder::Clocks)>,
    periods: BTreeMap<u64, Duration>,
    selections: BTreeMap<u64, NdArraySelection>,
    selected: BTreeMap<NdArraySelection, Arc<SampleSnapshot>>,
    latest: Option<Arc<SampleSnapshot>>,
    error: Option<String>,
    stopping: bool,
    retired: bool,
}

impl EntryState {
    fn publish_raw(&mut self, sample: Arc<SampleSnapshot>) {
        if let SampleSnapshot::NdArray(frame) = sample.as_ref() {
            self.history.push(frame);
            if let Some((_, seconds, clocks)) = self.retention {
                self.history
                    .retain_window(seconds, clocks.pts, clocks.period);
            }
        }
        self.latest = Some(sample);
    }

    fn period(&self) -> Option<Duration> {
        self.periods.values().copied().min()
    }
}

impl Entry {
    fn fail(&self, error: String) {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        // Never retain a frame after its source or observation was invalidated.
        state.latest = None;
        state.history = Default::default();
        state.selected.clear();
        state.error.get_or_insert(error);
        drop(state);
        self.samples_changed.send_replace(());
    }
}

#[derive(Default)]
struct Registry {
    entries: BTreeMap<Source, Arc<Entry>>,
    subscribers: usize,
    next: u64,
}

#[derive(Clone)]
pub(super) struct SharedObservations {
    registry: Arc<Mutex<Registry>>,
    owner: Arc<Mutex<Option<Arc<ObservationLoop>>>>,
    read_only: ReadOnlyRegistries,
    remote: Arc<str>,
    record: Option<Arc<RtcSessionRecord>>,
}

// Pending admissions and retiring leases retain their subscriber reservation.
struct Subscriber(Arc<Mutex<Registry>>);

impl Subscriber {
    fn reserve(shared: &Arc<Mutex<Registry>>) -> Result<Self, String> {
        let mut registry = shared.lock().unwrap_or_else(|p| p.into_inner());
        if registry.subscribers >= MAX_SUBSCRIBERS {
            return Err("shared observation subscriber budget exhausted".into());
        }
        registry.subscribers += 1;
        Ok(Self(Arc::clone(shared)))
    }
}

impl Drop for Subscriber {
    fn drop(&mut self) {
        self.0.lock().unwrap_or_else(|p| p.into_inner()).subscribers -= 1;
    }
}

/// The lease keeps its source alive; polling only clones an owned frame handle.
pub(super) struct Observation {
    subscriber: Subscriber,
    source: Source,
    entry: Arc<Entry>,
    lease: u64,
    selection: NdArraySelection,
    changes: watch::Receiver<()>,
}

impl SharedObservations {
    pub(super) fn new(remote: String) -> Self {
        Self {
            registry: Arc::default(),
            owner: Arc::default(),
            read_only: ReadOnlyRegistries::default(),
            remote: remote.into(),
            record: None,
        }
    }

    pub(super) fn for_target(&self, remote: &str, record: Option<&RtcSessionRecord>) -> Self {
        Self {
            registry: Arc::clone(&self.registry),
            owner: Arc::clone(&self.owner),
            read_only: self.read_only.clone(),
            remote: remote.into(),
            record: record.cloned().map(Arc::new),
        }
    }

    pub(super) fn observation_loop(&self) -> Result<Arc<ObservationLoop>, String> {
        let mut owner = self.owner.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(owner) = owner.as_ref() {
            return Ok(Arc::clone(owner));
        }
        let started = ObservationLoop::start()?;
        *owner = Some(Arc::clone(&started));
        Ok(started)
    }

    pub(crate) fn read_only_registry(&self) -> Result<Arc<ObservationRegistry>, String> {
        self.read_only.open(&self.remote, |notify| {
            self.observation_loop()?
                .connect(self.remote.to_string(), notify)
        })
    }

    fn context(&self, snapshot: &GraphSnapshot) -> Result<Context, String> {
        let core_cookie = snapshot
            .core_cookie
            .ok_or("PipeWire core identity is not available")?;
        let session = if let Some(record) = &self.record {
            let mut matching = snapshot.nodes.iter().filter_map(|node| {
                if node.name != record.node_name {
                    return None;
                }
                let endpoint = SessionEndpoint {
                    record: Arc::clone(record),
                    id: node.id,
                    serial: node.object_serial?,
                };
                (endpoint.serial != 0 && endpoint.matches(node)).then_some(endpoint)
            });
            let endpoint = matching
                .next()
                .ok_or("The selected RTC endpoint is missing or has changed")?;
            if matching.next().is_some() {
                return Err("The selected RTC endpoint is ambiguous".into());
            }
            Some(endpoint)
        } else {
            None
        };
        Ok(Context {
            remote: Arc::clone(&self.remote),
            core_cookie,
            session,
        })
    }

    pub(super) fn ready(&self, snapshot: &GraphSnapshot) -> bool {
        self.context(snapshot).is_ok()
    }

    #[cfg(test)]
    pub(crate) fn subscribe_owned_for_test(
        &self,
        source: NodeIdentity,
        kind: ObservationKind,
        period: Duration,
        samples: impl IntoIterator<Item = SampleSnapshot>,
    ) -> Result<Observation, String> {
        self.subscribe_with(source, kind, period, move |entry, _| {
            for sample in samples {
                entry.state.lock().unwrap().publish_raw(Arc::new(sample));
            }
            Ok(thread::spawn(move || {
                let mut state = entry.state.lock().unwrap();
                while !state.stopping {
                    state = entry.changed.wait(state).unwrap();
                }
            }))
        })
    }

    pub(super) fn subscribe_selected(
        &self,
        snapshot: &GraphSnapshot,
        request: &crate::backend::SubscriptionRequest,
        full: bool,
    ) -> Result<Observation, String> {
        let owner = self.observation_loop()?;
        self.subscribe_with_options(
            self.context(snapshot)?,
            request.source,
            request.kind,
            request.period,
            (full, request.port.clone(), request.selection),
            |entry, source| {
                Ok(SourceWorker::Native(observe_source(
                    &owner, &entry, source,
                )?))
            },
        )
    }

    #[cfg(test)]
    fn subscribe_with(
        &self,
        source: NodeIdentity,
        kind: ObservationKind,
        period: Duration,
        start: impl FnOnce(Arc<Entry>, Source) -> Result<JoinHandle<()>, String>,
    ) -> Result<Observation, String> {
        self.subscribe_with_options(
            self.context(&GraphSnapshot {
                core_cookie: Some(TEST_CORE_COOKIE),
                ..GraphSnapshot::default()
            })?,
            source,
            kind,
            period,
            (false, None, NdArraySelection::default()),
            |entry, source| start(entry, source).map(SourceWorker::Test),
        )
    }
    fn subscribe_with_options(
        &self,
        context: Context,
        source: NodeIdentity,
        kind: ObservationKind,
        period: Duration,
        options: (
            bool,
            Option<pipewireao_gui::client::PortObservation>,
            NdArraySelection,
        ),
        start: impl FnOnce(Arc<Entry>, Source) -> Result<SourceWorker, String>,
    ) -> Result<Observation, String> {
        let (full, port, selection) = options;
        selection.validate().map_err(|error| error.to_string())?;
        if kind != ObservationKind::NdArray && !selection.is_raw() {
            return Err("Classification selection requires ndarray observation".into());
        }
        if port.is_some() && (!full || kind != ObservationKind::NdArray) {
            return Err("Exact port observations require full ndarray profile".into());
        }
        let route = port
            .as_ref()
            .map(|port| {
                serde_json::to_string(&port.for_connection(ConnectionGeneration(0)))
                    .map_err(|e| e.to_string())
            })
            .transpose()?;
        if route
            .as_ref()
            .is_some_and(|route| route.len() > MAX_ROUTE_BYTES)
        {
            return Err("Port route exceeds request limit".into());
        }
        if !(POLL..=Duration::from_secs(10)).contains(&period) {
            return Err("sample period must be 20..10000 ms".into());
        }
        let source = Source {
            context,
            full,
            route,
            kind,
            id: source
                .object_id
                .try_into()
                .map_err(|_| "invalid source ID")?,
            serial: source.object_serial.ok_or("source serial is missing")?,
        };
        let subscriber = Subscriber::reserve(&self.registry)?;
        let deadline = Instant::now() + STARTUP;
        loop {
            let mut registry = self.registry.lock().unwrap_or_else(|p| p.into_inner());
            let lease = registry
                .next
                .checked_add(1)
                .ok_or("observation IDs exhausted")?;
            let entry = if let Some(entry) = registry.entries.get(&source) {
                let mut state = entry.state.lock().unwrap_or_else(|p| p.into_inner());
                if state.stopping {
                    let entry = Arc::clone(entry);
                    drop(state);
                    drop(registry);
                    let state = entry.state.lock().unwrap_or_else(|p| p.into_inner());
                    let remaining = deadline
                        .checked_duration_since(Instant::now())
                        .ok_or("shared observation teardown timed out")?;
                    let (state, _) = entry
                        .changed
                        .wait_timeout_while(state, remaining, |state| !state.retired)
                        .unwrap_or_else(|p| p.into_inner());
                    if !state.retired {
                        return Err("shared observation teardown timed out".into());
                    }
                    // Release the entry lock before reacquiring the registry.
                    // Admission retries only this exact key after completed
                    // teardown; no native observation request is retried.
                    drop(state);
                    continue;
                }
                if let Some(error) = &state.error {
                    return Err(error.clone());
                }
                state.periods.insert(lease, period);
                state.selections.insert(lease, selection);
                entry.changed.notify_one();
                Arc::clone(entry)
            } else {
                if registry.entries.len() >= MAX_SOURCES {
                    return Err("shared observation source budget exhausted".into());
                }
                let entry = Arc::new(Entry {
                    port: port.clone(),
                    state: Mutex::new(EntryState {
                        periods: BTreeMap::from([(lease, period)]),
                        selections: BTreeMap::from([(lease, selection)]),
                        ..EntryState::default()
                    }),
                    changed: Condvar::new(),
                    samples_changed: watch::Sender::new(()),
                    worker: Mutex::new(None),
                });
                // Queue admission under the registry lock. The owner opens the
                // native connection and collects samples outside that lock.
                let worker = start(Arc::clone(&entry), source.clone())?;
                *entry.worker.lock().unwrap_or_else(|p| p.into_inner()) = Some(worker);
                registry.entries.insert(source.clone(), Arc::clone(&entry));
                entry
            };
            registry.next = lease;
            return Ok(Observation {
                subscriber,
                source,
                changes: entry.samples_changed.subscribe(),
                entry,
                lease,
                selection,
            });
        }
    }
}

impl Observation {
    pub(super) fn changes(&mut self) -> &mut watch::Receiver<()> {
        &mut self.changes
    }

    pub(super) fn verify_context(&self, snapshot: &GraphSnapshot) -> Result<(), String> {
        if !self.source.context.is_current(snapshot)? {
            return Err("The native observation context is no longer available".into());
        }
        Ok(())
    }

    pub(super) fn set_period(&self, period: Duration) -> Result<(), String> {
        if !(POLL..=Duration::from_secs(10)).contains(&period) {
            return Err("Observation period must be20..10000ms".into());
        }
        let mut state = self.entry.state.lock().unwrap_or_else(|p| p.into_inner());
        if state.stopping || state.retired || state.error.is_some() {
            return Err("Observation is retired".into());
        }
        *state
            .periods
            .get_mut(&self.lease)
            .ok_or("Observation lease expired")? = period;
        self.entry.changed.notify_one();
        Ok(())
    }
    // Only the configured recorder sets the retention policy. A reader
    // joining an existing source must not briefly see an untrimmed prefix.
    fn retain_history(&self, seconds: f64, clocks: recorder::Clocks) {
        let mut state = self.entry.state.lock().unwrap_or_else(|p| p.into_inner());
        state
            .history
            .retain_window(seconds, clocks.pts, clocks.period);
        state.retention = Some((self.lease, seconds, clocks));
    }

    pub(crate) fn history(
        &self,
        frame: &pipewireao_gui::client::NdArrayFrameSnapshot,
        reader: &mut pipewireao_gui::client::HistoryReader,
    ) -> Vec<u8> {
        let state = self.entry.state.lock().unwrap_or_else(|p| p.into_inner());
        state.history.read(frame, reader)
    }
    pub(super) fn poll(&self) -> Result<Option<Arc<SampleSnapshot>>, String> {
        let state = self.entry.state.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(error) = &state.error {
            return Err(error.clone());
        }
        Ok(if self.selection.is_raw() {
            state.latest.clone()
        } else {
            state.selected.get(&self.selection).cloned()
        })
    }
}

impl Drop for Observation {
    fn drop(&mut self) {
        let last = {
            let _registry = self.subscriber.0.lock().unwrap_or_else(|p| p.into_inner());
            let mut state = self.entry.state.lock().unwrap_or_else(|p| p.into_inner());
            state.periods.remove(&self.lease);
            if state
                .retention
                .is_some_and(|(lease, ..)| lease == self.lease)
            {
                state.retention = None;
            }
            state.selections.remove(&self.lease);
            let active = state
                .selections
                .values()
                .copied()
                .collect::<std::collections::BTreeSet<_>>();
            state
                .selected
                .retain(|selection, _| active.contains(selection));
            if !active.contains(&NdArraySelection::default()) {
                state.latest = None;
            }
            let last = state.periods.is_empty();
            if last {
                state.stopping = true;
                state.latest = None;
                state.selected.clear();
            }
            self.entry.changed.notify_one();
            last
        };
        if last {
            // The slot stays reserved until the native stream has retired.
            // Other source admissions can progress while we wait.
            let worker = self
                .entry
                .worker
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .take();
            if let Some(worker) = worker {
                worker.retire();
            }
            let mut registry = self.subscriber.0.lock().unwrap_or_else(|p| p.into_inner());
            registry.entries.remove(&self.source);
            let mut state = self.entry.state.lock().unwrap_or_else(|p| p.into_inner());
            state.retired = true;
            self.entry.changed.notify_all();
        }
    }
}

impl Context {
    fn is_current(&self, snapshot: &GraphSnapshot) -> Result<bool, String> {
        let Some(core_cookie) = snapshot.core_cookie else {
            return Ok(false);
        };
        if core_cookie != self.core_cookie {
            return Err("The PipeWire core was replaced".into());
        }
        Ok(self
            .session
            .as_ref()
            .is_none_or(|endpoint| snapshot.nodes.iter().any(|node| endpoint.matches(node))))
    }
}

/// Missing sources may still arrive during initial registry enumeration. Once
/// selected, every check requires the same serial, generation, and connection.
fn verify(
    snapshot: &GraphSnapshot,
    source: &Source,
    generation: u64,
    established: bool,
) -> Result<Option<NodeIdentity>, String> {
    if snapshot.generation != generation
        || snapshot.connection_status == ConnectionStatus::Disconnected
        || (established && snapshot.connection_status != ConnectionStatus::Connected)
    {
        return Err("shared observation native connection changed or disconnected".into());
    }
    if !source.context.is_current(snapshot)? {
        return if established {
            Err("The selected native observation context changed".into())
        } else {
            Ok(None)
        };
    }
    let Some(node) = snapshot.nodes.iter().find(|node| node.id == source.id) else {
        return if established {
            Err("shared observation source disappeared".into())
        } else {
            Ok(None)
        };
    };
    if node.object_serial.is_none() && !established {
        return Ok(None);
    }
    if node.object_serial != Some(source.serial) {
        return Err("shared observation source was replaced".into());
    }
    let queue = node.device_api == "pipewireao.queue"
        && !node.queue_id.is_empty()
        && node.media_class.ends_with("/Source");
    let native = match source.kind {
        ObservationKind::Video => node.media_class == "Video/Source",
        ObservationKind::NdArray => matches!(
            node.media_class.as_str(),
            "Data/Source" | "Stream/Output/Application"
        ),
    };
    if (!source.full && !queue) || (source.full && !native) {
        return if established {
            Err("Observation source is outside its negotiated profile".into())
        } else {
            Ok(None)
        };
    }
    if let Some(route) = &source.route {
        let expected: pipewireao_gui::client::PortObservation =
            serde_json::from_str(route).map_err(|e| e.to_string())?;
        let expected = expected.for_connection(ConnectionGeneration(generation));
        if expected.source.object_id != u64::from(source.id)
            || expected.source.object_serial != Some(source.serial)
            || !expected.is_current(&snapshot.observation_snapshot())
        {
            return if established {
                Err("Exact observation port route changed".into())
            } else {
                Ok(None)
            };
        }
    }
    if snapshot.connection_status != ConnectionStatus::Connected {
        return Ok(None);
    }
    Ok(Some(NodeIdentity::with_object_serial(
        ConnectionGeneration(generation),
        u64::from(source.id),
        Some(source.serial),
    )))
}

fn observe_source(
    owner: &Arc<ObservationLoop>,
    entry: &Arc<Entry>,
    source: Source,
) -> Result<ObservationSource, String> {
    let entry = Arc::downgrade(entry);
    let remote = source.context.remote.to_string();
    let sample_byte_limit = if source.full {
        MAX_FULL_SAMPLE_BYTES
    } else {
        MAX_SAMPLE_BYTES
    };
    let mut observation = SourceObservation {
        source,
        deadline: Instant::now() + STARTUP,
        identity: None,
        period: None,
        revisions: BTreeMap::new(),
        active: BTreeSet::new(),
    };
    owner.observe(remote, sample_byte_limit, move |worker| {
        let Some(entry) = entry.upgrade() else {
            return false;
        };
        match observation.step(&entry, worker) {
            Ok(active) => active,
            Err(error) => {
                entry.fail(error);
                false
            }
        }
    })
}

struct SourceObservation {
    source: Source,
    deadline: Instant,
    identity: Option<NodeIdentity>,
    period: Option<Duration>,
    revisions: BTreeMap<NdArraySelection, u64>,
    active: BTreeSet<NdArraySelection>,
}

impl SourceObservation {
    fn step(&mut self, entry: &Entry, worker: &PipeWireWorker) -> Result<bool, String> {
        let Self {
            source,
            deadline,
            identity,
            period,
            revisions,
            active,
        } = self;
        let desired = {
            let state = entry.state.lock().unwrap_or_else(|p| p.into_inner());
            if state.stopping {
                return Ok(false);
            }
            state
                .period()
                .ok_or("shared observation has no subscribers")?
        };
        if *period != Some(desired) {
            worker.set_update_rate(desired)?;
            *period = Some(desired);
        }
        let snapshot = worker.snapshot();
        let generation = snapshot.generation;
        let current = verify(&snapshot, source, generation, identity.is_some())?;
        if let Some(current) = current {
            *identity = Some(current);
        } else if identity.is_none() && Instant::now() >= *deadline {
            return Err("shared observation source did not appear within five seconds".into());
        }
        if let Some(identity) = *identity {
            let requested = entry
                .state
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .selections
                .values()
                .copied()
                .collect::<BTreeSet<_>>();
            let observation = |selection: NdArraySelection| {
                ObservationId::new(
                    format!("bridge-shared-{}", selection.mask_bit()),
                    ViewBinding::Source,
                )
            };
            for selection in active.difference(&requested) {
                match source.kind {
                    ObservationKind::Video => {
                        worker.observe_video(generation, observation(*selection), None)?
                    }
                    ObservationKind::NdArray => worker.observe_ndarray_selected(
                        generation,
                        observation(*selection),
                        None,
                        *selection,
                    )?,
                }
            }
            for selection in requested.difference(active) {
                match source.kind {
                    ObservationKind::Video => {
                        worker.observe_video(generation, observation(*selection), Some(identity))?
                    }
                    ObservationKind::NdArray => {
                        if let Some(port) = &entry.port {
                            worker.observe_port_selected(
                                observation(*selection),
                                Box::new(port.for_connection(ConnectionGeneration(generation))),
                                *selection,
                            )?;
                        } else {
                            worker.observe_ndarray_selected(
                                generation,
                                observation(*selection),
                                Some(identity),
                                *selection,
                            )?;
                        }
                    }
                }
            }
            *active = requested;
            revisions.retain(|selection, _| active.contains(selection));
            let samples = worker.sample_poll_snapshot();
            // Reuse one client copy when several selectors match the same owned sample.
            let mut copied = BTreeMap::<u64, Arc<SampleSnapshot>>::new();
            let mut published = false;
            for selection in active.iter() {
                let previous = revisions.get(selection).copied();
                let shared = copy_for_selection(
                    &samples,
                    identity,
                    source.kind,
                    previous,
                    if source.full {
                        MAX_FULL_SAMPLE_BYTES
                    } else {
                        MAX_SAMPLE_BYTES
                    },
                    *selection,
                    &mut copied,
                )?;
                if let Some(shared) = shared {
                    revisions.insert(*selection, shared.sample_revision());
                    let mut state = entry.state.lock().unwrap_or_else(|p| p.into_inner());
                    if !state.stopping
                        && state
                            .selections
                            .values()
                            .any(|current| current == selection)
                    {
                        if selection.is_raw() {
                            state.publish_raw(shared);
                        } else {
                            state.selected.insert(*selection, shared);
                        }
                        published = true;
                    }
                }
            }
            if published {
                entry.samples_changed.send_replace(());
            }
        }
        Ok(true)
    }
}

/// Validate each route before sharing an already converted payload. A new raw
/// lease must not hide the acquisition boundary of an established selector.
pub(super) fn copy_for_selection(
    samples: &crate::pipewire_worker::SamplePollSnapshot,
    source: NodeIdentity,
    kind: ObservationKind,
    previous: Option<u64>,
    max_sample: usize,
    selection: NdArraySelection,
    copied: &mut BTreeMap<u64, Arc<SampleSnapshot>>,
) -> Result<Option<Arc<SampleSnapshot>>, String> {
    crate::backend::observation::check_invalidation(samples, source, kind, previous)?;
    let node = u32::try_from(source.object_id).map_err(|_| "Invalid source ID")?;
    // An ordered prefix belongs to raw history only, even if a selector
    // matches the same live revision.
    let share = !(selection.is_raw() && samples.ndarray_history.contains_key(&node));
    let revision = match kind {
        ObservationKind::Video => samples
            .video_frames
            .get(&node)
            .map(|frame| frame.sample_revision),
        ObservationKind::NdArray => samples
            .ndarray_frame_selected(node, selection)
            .map(|frame| frame.sample_revision),
    };
    if let Some(shared) = revision
        .filter(|revision| share && Some(*revision) != previous)
        .and_then(|revision| copied.get(&revision))
    {
        return Ok(Some(Arc::clone(shared)));
    }
    Ok(copy_selected_sample_for_limit(
        samples.clone(),
        source,
        kind,
        previous,
        max_sample,
        selection,
    )?
    .map(|sample| {
        let sample = Arc::new(sample);
        if share {
            copied.insert(sample.sample_revision(), Arc::clone(&sample));
        }
        sample
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn owned_sample(revision: u64) -> SampleSnapshot {
        SampleSnapshot::Video(pipewireao_gui::client::VideoFrameSnapshot {
            metadata_records: Vec::new(),
            trigger_classification: None,
            optical_classification: None,
            acquisition: None,
            source: source(1, 3, 9),
            sample_revision: revision,
            header: None,
            width: 1,
            height: 1,
            format: pipewireao_gui::client::VideoPixelFormat::Gray8,
            pixels: Arc::new(pipewireao_gui::client::SampleBytes::new(vec![
                revision as u8,
            ])),
        })
    }

    fn test_context() -> Context {
        Context {
            remote: "test".into(),
            core_cookie: TEST_CORE_COOKIE,
            session: None,
        }
    }

    fn source(generation: u64, id: u64, serial: u64) -> NodeIdentity {
        NodeIdentity::with_object_serial(ConnectionGeneration(generation), id, Some(serial))
    }

    // Exercise the real admission/lease state with a bounded, joinable owner.
    // Native transport and sample conversion have separate adapter tests.
    fn subscribe(
        hub: &SharedObservations,
        identity: NodeIdentity,
        kind: ObservationKind,
        millis: u64,
        active: &Arc<AtomicUsize>,
    ) -> Result<Observation, String> {
        let active = Arc::clone(active);
        hub.subscribe_with(
            identity,
            kind,
            Duration::from_millis(millis),
            move |entry, _| {
                active.fetch_add(1, Ordering::SeqCst);
                Ok(thread::spawn(move || {
                    let mut state = entry.state.lock().unwrap();
                    while !state.stopping {
                        state = entry.changed.wait(state).unwrap();
                    }
                    active.fetch_sub(1, Ordering::SeqCst);
                }))
            },
        )
    }

    #[test]
    fn independent_standalone_selections_use_one_reader_registry() {
        use crate::backend::{Backend, Config};
        use pipewireao_gui::session_bridge::{Action, Choice, Event, Request};

        let directory = tempfile::tempdir().unwrap();
        let backend = Backend::start(Config {
            remote: directory.path().join("private").to_str().unwrap().into(),
            ..Config::default()
        })
        .unwrap();
        let select = || {
            let mut connection = backend.open_sessions().unwrap();
            let generation = connection.generation();
            let choices = connection
                .request(Request {
                    generation,
                    id: 1,
                    action: Action::Refresh,
                })
                .unwrap();
            let Event::Choices { choices, .. } = choices.event else {
                panic!("expected session choices");
            };
            let Choice::Standalone { id, .. } = choices[0] else {
                panic!("expected the configured standalone choice");
            };
            let result = connection
                .request(Request {
                    generation,
                    id: 2,
                    action: Action::Select {
                        choice_id: id,
                        current_attachment: None,
                    },
                })
                .unwrap();
            let Event::Selected { selection } = result.event else {
                panic!("expected a selected attachment");
            };
            backend.select(&selection.attachment).unwrap()
        };
        let slow = select();
        let fast = select();
        assert!(!Arc::ptr_eq(&slow, &fast));
        let active = Arc::new(AtomicUsize::new(0));
        let slow = subscribe(
            &slow.observations,
            source(1, 3, 9),
            ObservationKind::Video,
            500,
            &active,
        )
        .unwrap();
        let fast = subscribe(
            &fast.observations,
            source(2, 3, 9),
            ObservationKind::Video,
            20,
            &active,
        )
        .unwrap();
        assert!(Arc::ptr_eq(&slow.entry, &fast.entry));
        assert_eq!(active.load(Ordering::SeqCst), 1);
        drop(slow);
        assert_eq!(active.load(Ordering::SeqCst), 1);
        drop(fast);
        assert_eq!(active.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn replacement_core_or_session_cannot_reuse_a_live_reader() {
        use crate::pipewire_worker::NodeSnapshot;

        let shared = SharedObservations::new("private".into());
        let record = RtcSessionRecord {
            label: "Fixture".into(),
            session_id: "12345678-1234-1234-1234-123456789abc".into(),
            owner_pid: 42,
            incarnation: 3,
            remote: "private".into(),
            node_name: "rtc.supervisor".into(),
        };
        let target = shared.for_target(&record.remote, Some(&record));
        let mut graph = GraphSnapshot {
            generation: 1,
            core_cookie: Some(TEST_CORE_COOKIE),
            connection_status: ConnectionStatus::Connected,
            nodes: vec![NodeSnapshot {
                id: 10,
                object_serial: Some(13),
                name: record.node_name.clone(),
                info_properties_received: true,
                info_properties: Arc::new(BTreeMap::from([
                    ("node.name".into(), record.node_name.clone()),
                    ("object.serial".into(), "13".into()),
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
                ])),
                ..Default::default()
            }],
            ..Default::default()
        };
        let attach = |target: &SharedObservations, graph: &GraphSnapshot| {
            target.subscribe_with_options(
                target.context(graph)?,
                source(graph.generation, 3, 9),
                ObservationKind::Video,
                POLL,
                (false, None, NdArraySelection::default()),
                |entry, _| {
                    Ok(SourceWorker::Test(thread::spawn(move || {
                        let mut state = entry.state.lock().unwrap();
                        while !state.stopping {
                            state = entry.changed.wait(state).unwrap();
                        }
                    })))
                },
            )
        };
        let original = attach(&target, &graph).unwrap();
        graph.generation += 1;
        let peer = attach(&target, &graph).unwrap();
        assert!(Arc::ptr_eq(&original.entry, &peer.entry));
        assert!(original.verify_context(&graph).is_ok());

        graph.core_cookie = Some(TEST_CORE_COOKIE + 1);
        assert!(original.verify_context(&graph).is_err());
        let core_replacement = attach(&target, &graph).unwrap();
        assert!(!Arc::ptr_eq(&original.entry, &core_replacement.entry));
        graph.core_cookie = Some(TEST_CORE_COOKIE);

        let mut replacement = record;
        replacement.incarnation += 1;
        Arc::make_mut(&mut graph.nodes[0].info_properties).insert(
            "pipewireao.rtc-control.instance".into(),
            replacement.incarnation.to_string(),
        );
        assert!(original.verify_context(&graph).is_err());
        assert!(attach(&target, &graph).is_err());
        let replacement = shared.for_target(&replacement.remote, Some(&replacement));
        let session_replacement = attach(&replacement, &graph).unwrap();
        assert!(!Arc::ptr_eq(&original.entry, &session_replacement.entry));
        assert_eq!(shared.registry.lock().unwrap().entries.len(), 3);
        drop((original, peer, core_replacement, session_replacement));
        assert!(shared.registry.lock().unwrap().entries.is_empty());
    }

    #[test]
    fn shared_clients_arbitrate_rate_and_keep_independent_latest_handles() {
        let hub = SharedObservations::new("test".into());
        let active = Arc::new(AtomicUsize::new(0));
        let slow = subscribe(
            &hub,
            source(1, 3, 9),
            ObservationKind::NdArray,
            500,
            &active,
        )
        .unwrap();
        let fast = subscribe(&hub, source(2, 3, 9), ObservationKind::NdArray, 20, &active).unwrap();
        assert!(Arc::ptr_eq(&slow.entry, &fast.entry));
        assert_eq!(hub.registry.lock().unwrap().entries.len(), 1);
        assert_eq!(slow.entry.state.lock().unwrap().period(), Some(POLL));
        fast.set_period(Duration::from_millis(200)).unwrap();
        assert_eq!(
            slow.entry.state.lock().unwrap().period(),
            Some(Duration::from_millis(200))
        );
        assert!(fast.set_period(Duration::from_millis(19)).is_err());
        fast.set_period(POLL).unwrap();
        assert_eq!(
            hub.registry.lock().unwrap().entries.len(),
            1,
            "rate changes do not rebind or duplicate the native reader"
        );

        let first = Arc::new(owned_sample(1));
        slow.entry.state.lock().unwrap().latest = Some(Arc::clone(&first));
        let retained = slow.poll().unwrap().unwrap();
        assert!(Arc::ptr_eq(&retained, &fast.poll().unwrap().unwrap()));
        fast.entry.state.lock().unwrap().latest = Some(Arc::new(owned_sample(2)));
        assert_eq!(retained.sample_revision(), 1);
        assert_eq!(slow.poll().unwrap().unwrap().sample_revision(), 2);
        drop(fast);
        assert_eq!(
            slow.entry.state.lock().unwrap().period(),
            Some(Duration::from_millis(500))
        );
        assert_eq!(active.load(Ordering::SeqCst), 1);
        drop(slow);
        assert_eq!(active.load(Ordering::SeqCst), 0);
        assert!(hub.registry.lock().unwrap().entries.is_empty());
    }

    #[test]
    fn selected_leases_share_reader_and_release_only_the_last_matching_demand() {
        use pipewireao_gui::operator_view::OpticalClassification;
        let hub = SharedObservations::new("test".into());
        let active = Arc::new(AtomicUsize::new(0));
        let raw = subscribe(&hub, source(1, 3, 9), ObservationKind::NdArray, 20, &active).unwrap();
        let selection = NdArraySelection {
            optical_classification: Some(OpticalClassification::Fringed),
            trigger_state: None,
        };
        let selected = || {
            hub.subscribe_with_options(
                test_context(),
                source(1, 3, 9),
                ObservationKind::NdArray,
                POLL,
                (false, None, selection),
                |_, _| panic!("existing source must share its owner"),
            )
        };
        let first = selected().unwrap();
        let second = selected().unwrap();
        assert!(Arc::ptr_eq(&raw.entry, &first.entry));
        assert_eq!(active.load(Ordering::SeqCst), 1);
        let frame = Arc::new(owned_sample(90));
        {
            let mut state = raw.entry.state.lock().unwrap();
            state.latest = Some(Arc::new(owned_sample(100)));
            state.selected.insert(selection, Arc::clone(&frame));
        }
        let held = first.poll().unwrap().unwrap();
        assert!(Arc::ptr_eq(&held, &second.poll().unwrap().unwrap()));
        assert_eq!(raw.poll().unwrap().unwrap().sample_revision(), 100);
        drop(first);
        assert!(
            raw.entry
                .state
                .lock()
                .unwrap()
                .selected
                .contains_key(&selection)
        );
        drop(second);
        assert!(raw.entry.state.lock().unwrap().selected.is_empty());
        assert_eq!(raw.poll().unwrap().unwrap().sample_revision(), 100);
        assert_eq!(held.sample_revision(), 90);
        drop(raw);
        assert_eq!(active.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn source_and_subscriber_limits_release_with_the_last_lease() {
        let hub = SharedObservations::new("test".into());
        let active = Arc::new(AtomicUsize::new(0));
        let mut leases = Vec::new();
        for _ in 0..MAX_SUBSCRIBERS {
            leases.push(
                subscribe(&hub, source(1, 3, 9), ObservationKind::Video, 20, &active).unwrap(),
            );
        }
        assert!(subscribe(&hub, source(2, 3, 9), ObservationKind::Video, 20, &active).is_err());
        leases.pop();
        assert!(subscribe(&hub, source(2, 3, 9), ObservationKind::Video, 20, &active).is_ok());
        leases.clear();
        for id in 1..=MAX_SOURCES {
            leases.push(
                subscribe(
                    &hub,
                    source(1, id as u64, id as u64),
                    ObservationKind::Video,
                    20,
                    &active,
                )
                .unwrap(),
            );
        }
        assert!(subscribe(&hub, source(1, 1, 1), ObservationKind::NdArray, 20, &active).is_err());
        assert!(subscribe(&hub, source(2, 1, 1), ObservationKind::Video, 20, &active).is_ok());
        drop(leases);
        assert!(hub.registry.lock().unwrap().entries.is_empty());
    }

    #[test]
    fn failure_is_latched_until_all_leases_release_and_discards_latest() {
        let hub = SharedObservations::new("test".into());
        let active = Arc::new(AtomicUsize::new(0));
        let mut first =
            subscribe(&hub, source(1, 3, 9), ObservationKind::Video, 20, &active).unwrap();
        let mut second =
            subscribe(&hub, source(2, 3, 9), ObservationKind::Video, 100, &active).unwrap();
        assert_eq!(active.load(Ordering::SeqCst), 1);
        first.entry.state.lock().unwrap().latest = Some(Arc::new(owned_sample(1)));
        assert!(!first.changes().has_changed().unwrap());
        assert!(!second.changes().has_changed().unwrap());
        first.entry.fail("source replaced".into());
        assert!(first.changes().has_changed().unwrap());
        assert!(second.changes().has_changed().unwrap());
        first.entry.fail("later error".into());
        assert_eq!(first.poll().unwrap_err(), "source replaced");
        assert!(first.entry.state.lock().unwrap().latest.is_none());
        drop(first);
        assert!(subscribe(&hub, source(3, 3, 9), ObservationKind::Video, 20, &active).is_err());
        assert_eq!(second.poll().unwrap_err(), "source replaced");
        drop(second);
        assert!(hub.registry.lock().unwrap().entries.is_empty());
        assert_eq!(active.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn native_verification_uses_its_own_generation_and_never_rebinds() {
        let requested = Source {
            context: test_context(),
            kind: ObservationKind::Video,
            id: 3,
            serial: 9,
            full: false,
            route: None,
        };
        let mut snapshot = GraphSnapshot {
            generation: 22,
            core_cookie: Some(TEST_CORE_COOKIE),
            connection_status: ConnectionStatus::Connected,
            ..GraphSnapshot::default()
        };
        assert!(verify(&snapshot, &requested, 22, false).unwrap().is_none());
        assert!(verify(&snapshot, &requested, 22, true).is_err());
        snapshot.nodes.push(crate::pipewire_worker::NodeSnapshot {
            id: 3,
            ..Default::default()
        });
        assert!(verify(&snapshot, &requested, 22, false).unwrap().is_none());
        assert!(verify(&snapshot, &requested, 22, true).is_err());
        snapshot.nodes[0].object_serial = Some(9);
        assert!(verify(&snapshot, &requested, 22, false).unwrap().is_none());
        assert!(verify(&snapshot, &requested, 22, true).is_err());
        snapshot.nodes.clear();
        snapshot.nodes.push(crate::pipewire_worker::NodeSnapshot {
            id: 3,
            object_serial: Some(9),
            media_class: "Video/Source".into(),
            device_api: "pipewireao.queue".into(),
            queue_id: "test-queue".into(),
            ..Default::default()
        });
        assert_eq!(
            verify(&snapshot, &requested, 22, false).unwrap(),
            Some(source(22, 3, 9))
        );
        assert!(verify(&snapshot, &requested, 21, false).is_err());
        snapshot.nodes[0].object_serial = Some(10);
        assert!(verify(&snapshot, &requested, 22, false).is_err());
        assert!(verify(&snapshot, &requested, 22, true).is_err());
        snapshot.nodes[0].object_serial = Some(9);
        snapshot.connection_status = ConnectionStatus::Disconnected;
        assert!(verify(&snapshot, &requested, 22, false).is_err());
        assert!(verify(&snapshot, &requested, 22, true).is_err());
    }

    #[test]
    fn selected_ndarray_source_and_route_remain_exact_before_first_sample() {
        let snapshot = GraphSnapshot {
            generation: 22,
            core_cookie: Some(TEST_CORE_COOKIE),
            connection_status: ConnectionStatus::Connected,
            nodes: vec![crate::pipewire_worker::NodeSnapshot {
                id: 3,
                object_serial: Some(9),
                media_class: "Data/Source".into(),
                device_api: "pipewireao.queue".into(),
                queue_id: "test-queue".into(),
                info_properties: Arc::new(BTreeMap::from([
                    ("queue.storage".into(), "copy".into()),
                    ("queue.overflow".into(), "drop-oldest".into()),
                    ("queue.max-buffers".into(), "1".into()),
                ])),
                ..Default::default()
            }],
            ports: vec![crate::pipewire_worker::PortSnapshot {
                id: 4,
                object_serial: Some(10),
                node_id: 3,
                name: "output".into(),
                direction: pipewire::spa::utils::Direction::Output,
            }],
            ..Default::default()
        };
        let port = pipewireao_gui::client::PortObservation::resolve(
            &snapshot.observation_snapshot(),
            source(22, 3, 9),
            4,
        )
        .unwrap();
        let requested = Source {
            context: test_context(),
            kind: ObservationKind::NdArray,
            id: 3,
            serial: 9,
            full: true,
            route: Some(
                serde_json::to_string(&port.for_connection(ConnectionGeneration(0))).unwrap(),
            ),
        };
        // The owner sets identity on admission, before accepting a frame. Its
        // strict verification therefore applies even with revision == None.
        assert_eq!(
            verify(&snapshot, &requested, 22, true).unwrap(),
            Some(source(22, 3, 9))
        );
        for change in 0..8 {
            let mut stale = snapshot.clone();
            match change {
                0 => stale.generation += 1,
                1 => stale.connection_status = ConnectionStatus::Disconnected,
                2 => stale.nodes.clear(),
                3 => stale.nodes[0].object_serial = Some(11),
                4 => stale.nodes[0].media_class = "Data/Sink".into(),
                5 => stale.ports.clear(),
                6 => stale.ports[0].object_serial = Some(12),
                7 => stale.nodes[0].queue_id = "replacement-queue".into(),
                _ => unreachable!(),
            }
            assert!(
                verify(&stale, &requested, 22, true).is_err(),
                "change {change}"
            );
        }
    }

    #[test]
    fn failed_start_does_not_consume_a_slot_or_subscriber() {
        let hub = SharedObservations::new("test".into());
        let result = hub.subscribe_with(source(1, 3, 9), ObservationKind::Video, POLL, |_, _| {
            Err("thread creation failed".into())
        });
        assert!(result.is_err());
        let registry = hub.registry.lock().unwrap();
        assert!(registry.entries.is_empty());
        assert_eq!(registry.subscribers, 0);
    }

    #[test]
    fn same_source_admission_waits_for_teardown_without_blocking_other_sources() {
        let hub = SharedObservations::new("test".into());
        let (retiring, retired) = std::sync::mpsc::sync_channel(1);
        let (release, released) = std::sync::mpsc::sync_channel(1);
        let first = hub
            .subscribe_with(source(1, 3, 9), ObservationKind::Video, POLL, |entry, _| {
                Ok(thread::spawn(move || {
                    let mut state = entry.state.lock().unwrap();
                    while !state.stopping {
                        state = entry.changed.wait(state).unwrap();
                    }
                    drop(state);
                    retiring.send(()).unwrap();
                    let _ = released.recv_timeout(Duration::from_secs(10));
                }))
            })
            .unwrap();
        let active = Arc::new(AtomicUsize::new(0));
        let other = subscribe(&hub, source(1, 4, 10), ObservationKind::Video, 20, &active).unwrap();
        let dropper = thread::spawn(move || drop(first));
        retired.recv_timeout(Duration::from_secs(5)).unwrap();
        let waiting_hub = hub.clone();
        let waiting_active = Arc::clone(&active);
        let (admitted, admission) = std::sync::mpsc::sync_channel(1);
        let waiter = thread::spawn(move || {
            admitted
                .send(subscribe(
                    &waiting_hub,
                    source(2, 3, 9),
                    ObservationKind::Video,
                    20,
                    &waiting_active,
                ))
                .unwrap();
        });
        // Wait for the caller's actual reservation, rather than sleeping and
        // assuming it has reached subscribe. It cannot finish while teardown
        // is held, and must not start a second owner in the occupied slot.
        let deadline = Instant::now() + STARTUP;
        loop {
            if hub.registry.lock().unwrap().subscribers == 3 {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "waiting admission did not reserve its subscriber slot"
            );
            thread::yield_now();
        }
        assert_eq!(active.load(Ordering::SeqCst), 1);
        assert!(matches!(
            admission.try_recv(),
            Err(std::sync::mpsc::TryRecvError::Empty)
        ));
        let occupied_sources = (0..MAX_SOURCES - 2)
            .map(|index| {
                subscribe(
                    &hub,
                    source(1, 5 + index as u64, 11 + index as u64),
                    ObservationKind::Video,
                    20,
                    &active,
                )
                .unwrap()
            })
            .collect::<Vec<_>>();
        assert!(
            subscribe(
                &hub,
                source(1, 1000, 1000),
                ObservationKind::Video,
                20,
                &active
            )
            .is_err()
        );
        drop(occupied_sources);
        // Pending and retiring subscribers count toward the same finite cap.
        let extra = (0..MAX_SUBSCRIBERS - 3)
            .map(|_| {
                subscribe(&hub, source(3, 4, 10), ObservationKind::Video, 20, &active).unwrap()
            })
            .collect::<Vec<_>>();
        assert_eq!(hub.registry.lock().unwrap().subscribers, MAX_SUBSCRIBERS);
        let rejected = subscribe(&hub, source(3, 3, 9), ObservationKind::Video, 20, &active);
        assert!(
            matches!(rejected, Err(error) if error == "shared observation subscriber budget exhausted")
        );
        drop(extra);
        // An unrelated existing source stays usable while the first joins.
        let shared =
            subscribe(&hub, source(2, 4, 10), ObservationKind::Video, 20, &active).unwrap();
        assert!(shared.poll().unwrap().is_none());
        release.send(()).unwrap();
        let replacement = admission.recv_timeout(STARTUP).unwrap().unwrap();
        waiter.join().unwrap();
        dropper.join().unwrap();
        assert_eq!(active.load(Ordering::SeqCst), 2);
        drop((other, shared, replacement));
        assert_eq!(active.load(Ordering::SeqCst), 0);
        let registry = hub.registry.lock().unwrap();
        assert!(registry.entries.is_empty());
        assert_eq!(registry.subscribers, 0);
    }

    #[test]
    fn retiring_admission_timeout_releases_only_its_subscriber_reservation() {
        let hub = SharedObservations::new("test".into());
        let (retiring, retired) = std::sync::mpsc::sync_channel(1);
        let (release, released) = std::sync::mpsc::sync_channel(1);
        let first = hub
            .subscribe_with(source(1, 3, 9), ObservationKind::Video, POLL, |entry, _| {
                Ok(thread::spawn(move || {
                    let mut state = entry.state.lock().unwrap();
                    while !state.stopping {
                        state = entry.changed.wait(state).unwrap();
                    }
                    drop(state);
                    retiring.send(()).unwrap();
                    let _ = released.recv_timeout(Duration::from_secs(10));
                }))
            })
            .unwrap();
        let dropper = thread::spawn(move || drop(first));
        retired.recv_timeout(STARTUP).unwrap();
        let start = Instant::now();
        let result = hub.subscribe_with(source(2, 3, 9), ObservationKind::Video, POLL, |_, _| {
            panic!("a retiring source must not start a second reader")
        });
        assert!(matches!(result, Err(error) if error == "shared observation teardown timed out"));
        assert!(start.elapsed() >= STARTUP);
        {
            let registry = hub.registry.lock().unwrap();
            assert_eq!(registry.subscribers, 1);
            assert_eq!(registry.entries.len(), 1);
        }
        release.send(()).unwrap();
        dropper.join().unwrap();
        let registry = hub.registry.lock().unwrap();
        assert_eq!(registry.subscribers, 0);
        assert!(registry.entries.is_empty());
    }
}
