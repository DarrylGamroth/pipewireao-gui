//! PipeWire graph connections and owned snapshots.

#[path = "pipewire_worker/observation_loop.rs"]
mod observation_loop;
pub mod profiling;
pub use observation_loop::{ObservationLoop, ObservationSource};

#[path = "pipewire_worker/registry.rs"]
mod registry;
#[path = "pipewire_worker/sample_observation.rs"]
mod sample_observation;

use registry::RegistryBindings;
use sample_observation::{
    LatestSamples, SampleObservationState, retire_all_sample_observations, set_sample_observation,
    set_selected_sample_observation, update_sample_observations,
};
pub use sample_observation::{
    NdArrayFrameSnapshot, SampleInvalidation, SampleMemoryStats, SamplePollSnapshot,
    VideoPixelFormat, sample_memory_stats,
};
#[cfg(any(test, feature = "test-support"))]
pub use sample_observation::{NdArrayObservationGroup, ReusableBytes, VideoFrameSnapshot};

use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, HashMap},
    os::fd::{AsFd, AsRawFd, RawFd},
    rc::Rc,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, AtomicUsize, Ordering},
        mpsc::{self, Receiver, SyncSender, TryRecvError, TrySendError},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use nix::sys::{
    time::TimeSpec,
    timerfd::{ClockId, Expiration, TimerFd, TimerFlags, TimerSetTimeFlags},
};
use pipewire::{self as pw, spa};
use spa::{support::system::IoFlags, utils::Direction};

#[cfg(test)]
use pipewireao_gui::client::ViewBinding;
use pipewireao_gui::client::{
    LocalRequestId, NdArraySelection, NodeIdentity, ObservationId, ObservationKind,
    PortObservation, SourceCommand,
};
#[cfg(test)]
use std::collections::HashSet;

/// Wakes a consumer after publishing owned native snapshots.
/// Callbacks run on the native worker and must only signal the consumer,
/// returning promptly without acquiring native snapshot locks.
pub type NativeNotifier = Arc<dyn Fn() + Send + Sync>;

const REQUEST_CAPACITY: usize = 32;
const REQUEST_POLL_INTERVAL: Duration = Duration::from_millis(20);
// Remote synchronization is preferred, but shutdown must not depend on a live
// server. On expiry, normal owner teardown quiesces local callbacks/streams.
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(2);
const DEFAULT_UPDATE_RATE: Duration = pipewireao_gui::client::DEFAULT_OBSERVATION_UPDATE_RATE;
static NEXT_GENERATION: AtomicU64 = AtomicU64::new(1);

/// Allocate an identity for a native connection or a protocol peer.
pub fn next_connection_generation() -> u64 {
    NEXT_GENERATION.fetch_add(1, Ordering::Relaxed)
}

struct SharedTimerFd(Arc<TimerFd>);

impl AsRawFd for SharedTimerFd {
    fn as_raw_fd(&self) -> RawFd {
        self.0.as_fd().as_raw_fd()
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ClientInfoSnapshot {
    pub id: u32,
    pub object_serial: Option<u64>,
    pub info_properties: Arc<BTreeMap<String, String>>,
}

#[derive(Clone, Debug, Default)]
pub struct NodeSnapshot {
    pub id: u32,
    pub object_serial: Option<u64>,
    pub client_id: Option<u32>,
    pub name: String,
    pub media_class: String,
    pub device_api: String,
    pub media_name: String,
    pub queue_id: String,
    pub link_group: String,
    pub state: String,
    pub info_properties: Arc<BTreeMap<String, String>>,
    pub info_properties_received: bool,
    pub prop_info: Arc<Vec<(u32, Vec<u8>)>>,
    /// Complete indexed Props enumeration, replaced at its core barrier.
    pub props: Arc<Vec<(u32, Vec<u8>)>>,
    pub prop_info_revision: u64,
    pub props_revision: u64,
    pub property_error_revision: u64,
    pub property_error: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PortSnapshot {
    pub id: u32,
    pub object_serial: Option<u64>,
    pub node_id: u32,
    pub name: String,
    pub direction: Direction,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LinkSnapshot {
    pub id: u32,
    pub object_serial: Option<u64>,
    pub output_node_id: u32,
    pub output_port_id: u32,
    pub input_node_id: u32,
    pub input_port_id: u32,
    pub state: String,
}

impl NodeSnapshot {
    #[cfg(test)]
    pub fn is_video_source(&self) -> bool {
        self.media_class == "Video/Source"
    }
}

#[derive(Clone, Debug)]
pub struct GraphSnapshot {
    pub generation: u64,
    /// Server instance cookie shared by connections to this PipeWire core.
    pub core_cookie: Option<u32>,
    pub revision: u64,
    pub connection_status: ConnectionStatus,
    pub clients: Vec<ClientInfoSnapshot>,
    pub nodes: Vec<NodeSnapshot>,
    pub ports: Vec<PortSnapshot>,
    pub links: Vec<LinkSnapshot>,
    pub diagnostic: Option<String>,
}

impl Default for GraphSnapshot {
    fn default() -> Self {
        Self {
            generation: 0,
            core_cookie: None,
            revision: 0,
            connection_status: ConnectionStatus::Connecting,
            clients: Vec::new(),
            nodes: Vec::new(),
            ports: Vec::new(),
            links: Vec::new(),
            diagnostic: None,
        }
    }
}

/// A read handle for the latest immutable graph published by a native worker.
#[derive(Clone, Default)]
pub struct GraphSnapshots(Arc<Mutex<Arc<GraphSnapshot>>>);

impl GraphSnapshots {
    fn new(snapshot: GraphSnapshot) -> Self {
        Self(Arc::new(Mutex::new(Arc::new(snapshot))))
    }

    pub fn latest(&self) -> Arc<GraphSnapshot> {
        Arc::clone(&self.0.lock().unwrap_or_else(|p| p.into_inner()))
    }

    fn replace(&self, snapshot: GraphSnapshot) {
        let previous = std::mem::replace(
            &mut *self.0.lock().unwrap_or_else(|p| p.into_inner()),
            Arc::new(snapshot),
        );
        drop(previous);
    }
}

#[cfg(test)]
impl GraphSnapshot {
    /// Follow queue topology from a rendered sample to its property authority.
    pub fn control_source_for(&self, video_node_id: u32) -> Option<&NodeSnapshot> {
        let video = self.nodes.iter().find(|node| node.id == video_node_id)?;
        if !video.prop_info.is_empty() {
            return Some(video);
        }
        let queue_inputs = transport_input_nodes(self.nodes.iter(), video);
        let mut controls = self.links.iter().filter_map(|link| {
            queue_inputs.contains(&link.input_node_id).then(|| {
                self.nodes
                    .iter()
                    .find(|node| node.id == link.output_node_id && !node.prop_info.is_empty())
            })?
        });
        let first = controls.next()?;
        controls.next().is_none().then_some(first)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ConnectionStatus {
    Connecting,
    Connected,
    Disconnected,
}

enum Request {
    ObservePort {
        observation: ObservationId,
        port: Box<PortObservation>,
        selection: NdArraySelection,
    },
    SetProperty {
        request: LocalRequestId,
        source: NodeIdentity,
        prop_info_revision: u64,
        props_revision: u64,
        props: Vec<u8>,
        retained: Option<Arc<dyn std::any::Any + Send + Sync>>,
    },
    ObserveVideo {
        generation: u64,
        observation: ObservationId,
        source: Option<NodeIdentity>,
    },
    ObserveNdArray {
        generation: u64,
        observation: ObservationId,
        source: Option<NodeIdentity>,
        selection: NdArraySelection,
    },
    InvokeSourceCommand {
        request: LocalRequestId,
        source: NodeIdentity,
        command: SourceCommand,
        retained: Option<Arc<dyn std::any::Any + Send + Sync>>,
    },
    SetUpdateRate(Duration),
    Shutdown,
}

#[derive(Debug)]
pub struct NativeRequestResult {
    pub request: LocalRequestId,
    pub result: Result<(), String>,
}

#[derive(Default)]
struct ResultReservations {
    count: AtomicUsize,
}

impl ResultReservations {
    fn reserve(&self) -> Result<(), String> {
        self.count
            .try_update(Ordering::AcqRel, Ordering::Acquire, |count| {
                (count < REQUEST_CAPACITY).then_some(count + 1)
            })
            .map(|_| ())
            .map_err(|_| "PipeWire request result queue is full".to_owned())
    }

    fn release(&self, count: usize) {
        if count == 0 {
            return;
        }
        let previous = self.count.fetch_sub(count, Ordering::AcqRel);
        assert!(
            previous >= count,
            "request result reservations cannot be released more than once"
        );
    }
}

pub struct PipeWireWorker {
    profiler: profiling::Source,
    requests: SyncSender<Request>,
    request_results: Receiver<NativeRequestResult>,
    result_reservations: ResultReservations,
    latest: GraphSnapshots,
    samples: Arc<Mutex<LatestSamples>>,
    retirement: Option<Retirement>,
}

enum Retirement {
    Thread(JoinHandle<()>),
    Observation {
        retired: Receiver<()>,
        _owner: Arc<ObservationLoop>,
    },
}

struct ConnectionInputs {
    generation: u64,
    remote: String,
    requests: Receiver<Request>,
    request_results: SyncSender<NativeRequestResult>,
    latest: GraphSnapshots,
    samples: Arc<Mutex<LatestSamples>>,
    notifier: NativeNotifier,
}

impl PipeWireWorker {
    #[cfg(any(test, feature = "test-support"))]
    pub fn for_test() -> Self {
        let (requests, _) = mpsc::sync_channel(REQUEST_CAPACITY);
        let (_, request_results) = mpsc::sync_channel(REQUEST_CAPACITY);
        Self {
            profiler: Default::default(),
            requests,
            request_results,
            result_reservations: ResultReservations::default(),
            latest: GraphSnapshots::default(),
            samples: Arc::new(Mutex::new(LatestSamples::default())),
            retirement: None,
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    #[allow(
        dead_code,
        reason = "Used by bridge admission tests in the shared native worker module"
    )]
    pub fn for_test_snapshot(snapshot: GraphSnapshot) -> Self {
        let worker = Self::for_test();
        worker.latest.replace(snapshot);
        worker
    }

    pub fn start(notifier: NativeNotifier, remote: String) -> Result<Self, String> {
        Self::start_with_sample_byte_limit(
            notifier,
            remote,
            sample_observation::MAX_SAMPLE_BYTE_COUNT,
        )
    }

    /// Fix capture storage bounds before any native observation can be requested.
    pub fn start_with_sample_byte_limit(
        notifier: NativeNotifier,
        remote: String,
        sample_byte_limit: usize,
    ) -> Result<Self, String> {
        let (mut worker, inputs) = Self::new_connection(notifier, remote, sample_byte_limit)?;
        let thread = thread::Builder::new()
            .name("pipewireao-gui-worker".into())
            .spawn(move || worker_main(inputs))
            .map_err(|error| format!("failed to start PipeWire worker: {error}"))?;
        worker.retirement = Some(Retirement::Thread(thread));
        Ok(worker)
    }

    fn new_connection(
        notifier: NativeNotifier,
        remote: String,
        sample_byte_limit: usize,
    ) -> Result<(Self, ConnectionInputs), String> {
        if remote.is_empty() {
            return Err("PipeWire remote name must not be empty".into());
        }
        let (requests, request_receiver) = mpsc::sync_channel(REQUEST_CAPACITY);
        let (request_result_sender, request_results) = mpsc::sync_channel(REQUEST_CAPACITY);
        let generation = next_connection_generation();
        let latest = GraphSnapshots::new(GraphSnapshot {
            generation,
            ..GraphSnapshot::default()
        });
        let samples = Arc::new(Mutex::new(LatestSamples::with_sample_byte_limit(
            sample_byte_limit,
        )?));
        let profiler = profiling::Source {
            remote: remote.clone(),
            notify: Some(notifier.clone()),
            active: Default::default(),
        };
        let inputs = ConnectionInputs {
            generation,
            remote,
            requests: request_receiver,
            request_results: request_result_sender,
            latest: latest.clone(),
            samples: Arc::clone(&samples),
            notifier,
        };
        Ok((
            Self {
                profiler,
                requests,
                request_results,
                result_reservations: ResultReservations::default(),
                latest,
                samples,
                retirement: None,
            },
            inputs,
        ))
    }

    pub fn snapshot(&self) -> GraphSnapshot {
        (*self.latest.latest()).clone()
    }

    pub fn snapshots(&self) -> GraphSnapshots {
        self.latest.clone()
    }

    #[cfg(test)]
    pub(crate) fn video_frame(&self, node_id: u32) -> Option<VideoFrameSnapshot> {
        self.samples
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .video_frame(node_id)
    }

    #[cfg(test)]
    pub(crate) fn ndarray_frame(&self, node_id: u32) -> Option<NdArrayFrameSnapshot> {
        self.samples
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .ndarray_frame(node_id)
    }

    pub fn sample_poll_snapshot(&self) -> SamplePollSnapshot {
        self.samples
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .poll_snapshot()
    }

    pub fn set_property(
        &self,
        request: LocalRequestId,
        source: NodeIdentity,
        prop_info_revision: u64,
        props_revision: u64,
        props: Vec<u8>,
    ) -> Result<(), String> {
        self.set_property_retaining(
            request,
            source,
            prop_info_revision,
            props_revision,
            props,
            None,
        )
    }
    /// Retain backend admission through complete readback or native teardown.
    pub fn set_property_retaining(
        &self,
        request: LocalRequestId,
        source: NodeIdentity,
        prop_info_revision: u64,
        props_revision: u64,
        props: Vec<u8>,
        retained: Option<Arc<dyn std::any::Any + Send + Sync>>,
    ) -> Result<(), String> {
        let request = Request::SetProperty {
            retained,
            request,
            source,
            prop_info_revision,
            props_revision,
            props,
        };
        self.submit_with_result(request)
    }

    pub fn request_results(&self) -> Vec<NativeRequestResult> {
        let results = self.request_results.try_iter().collect::<Vec<_>>();
        self.result_reservations.release(results.len());
        results
    }

    pub fn observe_video(
        &self,
        generation: u64,
        observation: ObservationId,
        source: Option<NodeIdentity>,
    ) -> Result<(), String> {
        let request = Request::ObserveVideo {
            generation,
            observation,
            source,
        };
        match self.requests.try_send(request) {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(_)) => Err("PipeWire control request queue is full".into()),
            Err(TrySendError::Disconnected(_)) => Err("PipeWire worker has stopped".into()),
        }
    }

    pub fn observe_ndarray(
        &self,
        generation: u64,
        observation: ObservationId,
        source: Option<NodeIdentity>,
    ) -> Result<(), String> {
        self.observe_ndarray_selected(generation, observation, source, NdArraySelection::default())
    }

    pub fn observe_ndarray_selected(
        &self,
        generation: u64,
        observation: ObservationId,
        source: Option<NodeIdentity>,
        selection: NdArraySelection,
    ) -> Result<(), String> {
        match self.requests.try_send(Request::ObserveNdArray {
            generation,
            observation,
            source,
            selection,
        }) {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(_)) => Err("PipeWire control request queue is full".into()),
            Err(TrySendError::Disconnected(_)) => Err("PipeWire worker has stopped".into()),
        }
    }

    pub fn observe_port(
        &self,
        observation: ObservationId,
        port: Box<PortObservation>,
    ) -> Result<(), String> {
        self.observe_port_selected(observation, port, NdArraySelection::default())
    }

    pub fn observe_port_selected(
        &self,
        observation: ObservationId,
        port: Box<PortObservation>,
        selection: NdArraySelection,
    ) -> Result<(), String> {
        match self.requests.try_send(Request::ObservePort {
            observation,
            port,
            selection,
        }) {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(_)) => Err("PipeWire control request queue is full".into()),
            Err(TrySendError::Disconnected(_)) => Err("PipeWire worker has stopped".into()),
        }
    }

    pub fn set_update_rate(&self, update_rate: Duration) -> Result<(), String> {
        match self.requests.try_send(Request::SetUpdateRate(update_rate)) {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(_)) => Err("PipeWire control request queue is full".into()),
            Err(TrySendError::Disconnected(_)) => Err("PipeWire worker has stopped".into()),
        }
    }

    pub fn invoke_source_command(
        &self,
        request: LocalRequestId,
        source: NodeIdentity,
        command: SourceCommand,
    ) -> Result<(), String> {
        self.invoke_source_command_retaining(request, source, command, None)
    }
    /// Retain backend admission through the server barrier or native teardown.
    pub fn invoke_source_command_retaining(
        &self,
        request: LocalRequestId,
        source: NodeIdentity,
        command: SourceCommand,
        retained: Option<Arc<dyn std::any::Any + Send + Sync>>,
    ) -> Result<(), String> {
        self.submit_with_result(Request::InvokeSourceCommand {
            retained,
            request,
            source,
            command,
        })
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn invoke_source_command_for_test(
        &self,
        source: NodeIdentity,
        command: SourceCommand,
    ) -> Result<(), String> {
        self.invoke_source_command(LocalRequestId(0), source, command)
    }

    fn submit_with_result(&self, request: Request) -> Result<(), String> {
        self.result_reservations.reserve()?;
        match self.requests.try_send(request) {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(_)) => {
                self.result_reservations.release(1);
                Err("PipeWire control request queue is full".into())
            }
            Err(TrySendError::Disconnected(_)) => {
                self.result_reservations.release(1);
                Err("PipeWire worker has stopped".into())
            }
        }
    }
}

impl Drop for PipeWireWorker {
    fn drop(&mut self) {
        if let Some(retirement) = self.retirement.take() {
            let _ = self.requests.send(Request::Shutdown);
            match retirement {
                Retirement::Thread(thread) => {
                    let _ = thread.join();
                }
                Retirement::Observation { retired, _owner } => {
                    let _ = retired.recv();
                }
            }
        }
    }
}

struct PipeWireGraphState {
    generation: u64,
    core_cookie: Option<u32>,
    revision: u64,
    connection_status: ConnectionStatus,
    clients: HashMap<u32, ClientInfoSnapshot>,
    nodes: HashMap<u32, NodeSnapshot>,
    ports: HashMap<u32, PortSnapshot>,
    links: HashMap<u32, LinkSnapshot>,
    diagnostic: Option<String>,
}

impl GraphSnapshot {
    /// Same owned route projection used by native exact-port admission.
    #[allow(dead_code, reason = "Used by the bridge target's exact-port admission")]
    pub fn observation_snapshot(&self) -> pipewireao_gui::client::ClientSnapshot {
        observation_snapshot(
            self.generation,
            self.connection_status,
            self.nodes.iter(),
            self.ports.iter(),
            self.links.iter(),
        )
    }
}
fn observation_snapshot<'a>(
    generation: u64,
    connection_status: ConnectionStatus,
    nodes: impl Iterator<Item = &'a NodeSnapshot>,
    ports: impl Iterator<Item = &'a PortSnapshot>,
    links: impl Iterator<Item = &'a LinkSnapshot>,
) -> pipewireao_gui::client::ClientSnapshot {
    use pipewireao_gui::client;
    let mut snapshot = client::ClientSnapshot::default();
    snapshot.connection_generation = Some(client::ConnectionGeneration(generation));
    snapshot.connection_status = match connection_status {
        ConnectionStatus::Connected => client::ConnectionStatus::Connected,
        ConnectionStatus::Connecting => client::ConnectionStatus::Connecting,
        ConnectionStatus::Disconnected => client::ConnectionStatus::Disconnected,
    };
    snapshot.nodes = nodes
        .map(|node| client::NodeSnapshot {
            identity: Some(NodeIdentity::with_object_serial(
                client::ConnectionGeneration(generation),
                u64::from(node.id),
                node.object_serial,
            )),
            name: node.name.clone(),
            media_name: node.media_name.clone(),
            media_class: node.media_class.clone(),
            device_api: node.device_api.clone(),
            queue_id: node.queue_id.clone(),
            info_properties: Arc::clone(&node.info_properties),
            ..client::NodeSnapshot::default()
        })
        .collect();
    snapshot.ports = ports
        .map(|port| client::PortSnapshot {
            id: u64::from(port.id),
            object_serial: port.object_serial,
            node_id: u64::from(port.node_id),
            name: port.name.clone(),
            direction: if port.direction == Direction::Output {
                client::PortDirection::Output
            } else {
                client::PortDirection::Input
            },
        })
        .collect();
    snapshot.links = links
        .map(|link| client::LinkSnapshot {
            id: u64::from(link.id),
            object_serial: link.object_serial,
            output_node_id: u64::from(link.output_node_id),
            output_port_id: u64::from(link.output_port_id),
            input_node_id: u64::from(link.input_node_id),
            input_port_id: u64::from(link.input_port_id),
            state: link.state.clone(),
        })
        .collect();
    snapshot
}

impl PipeWireGraphState {
    /// Owned route projection shared with bridge port admission.
    fn observation_snapshot(&self) -> pipewireao_gui::client::ClientSnapshot {
        observation_snapshot(
            self.generation,
            self.connection_status,
            self.nodes.values(),
            self.ports.values(),
            self.links.values(),
        )
    }
    fn snapshot(&mut self) -> GraphSnapshot {
        self.revision = self.revision.wrapping_add(1);
        let mut clients: Vec<_> = self.clients.values().cloned().collect();
        clients.sort_by_key(|client| client.id);
        let mut nodes: Vec<_> = self.nodes.values().cloned().collect();
        nodes.sort_by(|left, right| left.name.cmp(&right.name).then(left.id.cmp(&right.id)));
        let mut ports: Vec<_> = self.ports.values().cloned().collect();
        ports.sort_by_key(|port| (port.node_id, port.direction.as_raw(), port.id));
        let mut links: Vec<_> = self.links.values().cloned().collect();
        links.sort_by_key(|link| link.id);
        GraphSnapshot {
            generation: self.generation,
            core_cookie: self.core_cookie,
            revision: self.revision,
            connection_status: self.connection_status,
            clients,
            nodes,
            ports,
            links,
            diagnostic: self.diagnostic.clone(),
        }
    }
}

enum RetainedUntil {
    Props {
        info_revision: u64,
        props_revision: u64,
    },
    Barrier(spa::utils::result::AsyncSeq),
}
struct RetainedEngineering {
    source: NodeIdentity,
    until: RetainedUntil,
    _resource: Arc<dyn std::any::Any + Send + Sync>,
}
fn engineering_props_complete(node: &NodeSnapshot) -> bool {
    let Ok(info) = node
        .prop_info
        .iter()
        .map(|(_, bytes)| crate::native_property::parse_prop_info(bytes))
        .collect::<Result<Vec<_>, _>>()
    else {
        return false;
    };
    let mut keys = std::collections::BTreeSet::new();
    node.props.iter().all(|(_, bytes)| {
        crate::native_property::parse_props(bytes, &info)
            .is_ok_and(|values| values.into_iter().all(|(key, _)| keys.insert(key)))
    })
}

fn retire_engineering_barrier(
    pending: &mut BTreeMap<LocalRequestId, RetainedEngineering>,
    sequence: spa::utils::result::AsyncSeq,
) {
    pending.retain(
        |_, entry| !matches!(entry.until,RetainedUntil::Barrier(expected) if expected==sequence),
    );
}

fn retire_observed_engineering(
    pending: &mut BTreeMap<LocalRequestId, RetainedEngineering>,
    model: &PipeWireGraphState,
) {
    pending.retain(|_, entry| match entry.until {
        RetainedUntil::Props {
            info_revision,
            props_revision,
        } => !model
            .nodes
            .get(&(entry.source.object_id as u32))
            .is_some_and(|node| {
                entry.source.connection_generation.0 == model.generation
                    && entry.source.object_serial == node.object_serial
                    && node.prop_info_revision == info_revision
                    && node.props_revision > props_revision
                    && node.property_error.is_none()
                    && engineering_props_complete(node)
            }),
        RetainedUntil::Barrier(_) => true,
    });
}

fn worker_main(inputs: ConnectionInputs) {
    let generation = inputs.generation;
    let latest = inputs.latest.clone();
    let notifier = Arc::clone(&inputs.notifier);
    let remote = inputs.remote.clone();
    let result = (|| {
        let main_loop = pw::main_loop::MainLoopRc::new(None).map_err(display_error)?;
        let context = observation_context(&main_loop)?;
        let weak = main_loop.downgrade();
        let _connection = attach_connection(&main_loop, &context, inputs, Some(weak))?;
        main_loop.run();
        Ok::<(), String>(())
    })();
    if let Err(error) = result {
        publish_connection_status(
            &latest,
            &notifier,
            generation,
            ConnectionStatus::Disconnected,
            Some(format!(
                "could not connect to PipeWire remote {remote}: {error}"
            )),
        );
    }
}

fn observation_context(
    main_loop: &pw::main_loop::MainLoopRc,
) -> Result<pw::context::ContextRc, String> {
    let mut properties = pw::properties::PropertiesBox::new();
    properties.insert("application.name", "PipeWireAO GUI");
    pw::context::ContextRc::new(main_loop, Some(properties)).map_err(display_error)
}

struct Connection<'l> {
    _requests: pw::loop_::TimerSource<'l>,
    _samples: pw::loop_::IoSource<'l, SharedTimerFd>,
    _done_listener: pw::core::Listener,
    _core_listener: pw::core::Listener,
    _registry: pw::registry::RegistryRc,
    _core: pw::core::CoreRc,
    _retained: Rc<RefCell<BTreeMap<LocalRequestId, RetainedEngineering>>>,
    stop: Rc<Cell<bool>>,
    finished: Rc<Cell<bool>>,
    fail: Rc<dyn Fn(String)>,
}

fn attach_connection<'l>(
    main_loop: &'l pw::main_loop::MainLoopRc,
    context: &pw::context::ContextRc,
    inputs: ConnectionInputs,
    quit_on_finish: Option<pw::main_loop::MainLoopWeak>,
) -> Result<Connection<'l>, String> {
    let ConnectionInputs {
        generation,
        remote,
        requests,
        request_results,
        latest,
        samples,
        notifier,
    } = inputs;
    let (latest, samples, notifier) = (&latest, &samples, &notifier);
    publish_connection_status(
        latest,
        notifier,
        generation,
        ConnectionStatus::Connecting,
        None,
    );
    let stop = Rc::new(Cell::new(false));
    let finished = Rc::new(Cell::new(false));
    let finished_flag = Rc::clone(&finished);
    let finish = Rc::new(move || {
        finished_flag.set(true);
        if let Some(main_loop) = quit_on_finish.as_ref().and_then(|weak| weak.upgrade()) {
            main_loop.quit();
        }
    });
    // Declared before native connections/listeners: unresolved resources retire
    // after the entire native connection has been destroyed on shutdown.
    let retained_engineering = Rc::new(RefCell::new(
        BTreeMap::<LocalRequestId, RetainedEngineering>::new(),
    ));
    let mut properties = pw::properties::PropertiesBox::new();
    properties.insert(*pw::keys::REMOTE_NAME, remote.as_str());
    let core = context
        .connect_rc(Some(properties))
        .map_err(|error| format!("could not connect to PipeWire remote {remote}: {error}"))?;
    let registry = core.get_registry_rc().map_err(display_error)?;
    let model = Rc::new(RefCell::new(PipeWireGraphState {
        generation,
        core_cookie: None,
        revision: 0,
        // The first core info event identifies the remote. Until then a
        // profile subscription cannot verify that it bound the same core.
        connection_status: ConnectionStatus::Connecting,
        clients: HashMap::new(),
        nodes: HashMap::new(),
        ports: HashMap::new(),
        links: HashMap::new(),
        diagnostic: None,
    }));
    publish(&model, latest, notifier);

    let stopped = Rc::new(Cell::new(false));
    let update_timer = Arc::new(
        TimerFd::new(ClockId::CLOCK_MONOTONIC, TimerFlags::TFD_CLOEXEC).map_err(display_error)?,
    );
    arm_update_timer(&update_timer, DEFAULT_UPDATE_RATE)?;
    let finish_for_failure = Rc::clone(&finish);
    let model_for_failure = Rc::clone(&model);
    let latest_for_failure = latest.clone();
    let samples_for_failure = Arc::clone(samples);
    let notifier_for_failure = notifier.clone();
    let fail_connection: Rc<dyn Fn(String)> = Rc::new(move |diagnostic| {
        {
            let mut model = model_for_failure.borrow_mut();
            model.connection_status = ConnectionStatus::Disconnected;
            model.core_cookie = None;
            model.diagnostic = Some(diagnostic);
            model.clients.clear();
            model.nodes.clear();
            model.ports.clear();
            model.links.clear();
        }
        samples_for_failure
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clear();
        publish(
            &model_for_failure,
            &latest_for_failure,
            &notifier_for_failure,
        );
        finish_for_failure();
    });
    let fail_connection_for_error = Rc::clone(&fail_connection);
    let model_for_error = Rc::clone(&model);
    let node_proxy_ids = Rc::new(RefCell::new(HashMap::<u32, u32>::new()));
    let node_proxy_ids_for_error = Rc::clone(&node_proxy_ids);
    let latest_for_error = latest.clone();
    let notifier_for_error = notifier.clone();
    let model_for_info = Rc::clone(&model);
    let latest_for_info = latest.clone();
    let notifier_for_info = notifier.clone();
    let _core_listener = core
        .add_listener_local()
        .info(move |info| {
            let mut model = model_for_info.borrow_mut();
            if model.connection_status != ConnectionStatus::Disconnected
                && model.core_cookie != Some(info.cookie())
            {
                model.core_cookie = Some(info.cookie());
                model.connection_status = ConnectionStatus::Connected;
                drop(model);
                publish(&model_for_info, &latest_for_info, &notifier_for_info);
            }
        })
        .error(move |id, _seq, result, message| {
            if id != 0 {
                let node_id = node_proxy_ids_for_error
                    .borrow()
                    .get(&id)
                    .copied()
                    .unwrap_or(id);
                let diagnostic = format!(
                    "PipeWire object {node_id} rejected an operation ({result}): {message}"
                );
                let mut model = model_for_error.borrow_mut();
                if let Some(node) = model.nodes.get_mut(&node_id) {
                    node.property_error_revision = node.property_error_revision.wrapping_add(1);
                    node.property_error = Some(diagnostic.clone());
                }
                model.diagnostic = Some(diagnostic);
                drop(model);
                publish(&model_for_error, &latest_for_error, &notifier_for_error);
                return;
            }
            fail_connection_for_error(format!("PipeWire core error {result}: {message}"));
        })
        .register();

    let sample_observations = Rc::new(SampleObservationState::new(Arc::clone(samples)));
    let observations_for_done = Rc::clone(&sample_observations);
    let stopped_for_done = Rc::clone(&stopped);
    let finish_for_done = Rc::clone(&finish);
    let core_for_done = core.clone();
    let model_for_done = Rc::clone(&model);
    let latest_for_done = latest.clone();
    let notifier_for_done = notifier.clone();
    let retained_for_done = Rc::clone(&retained_engineering);
    let _core_done_listener = core
        .add_listener_local()
        .done(move |id, sequence| {
            if id != pw::core::PW_ID_CORE {
                return;
            }
            retire_engineering_barrier(&mut retained_for_done.borrow_mut(), sequence);
            if let Some(diagnostic) =
                observations_for_done.advance_retiring_observations(&core_for_done, sequence)
            {
                model_for_done.borrow_mut().diagnostic = Some(diagnostic);
                publish(&model_for_done, &latest_for_done, &notifier_for_done);
            }
            if stopped_for_done.get() && !observations_for_done.has_retiring_observations() {
                finish_for_done();
            }
        })
        .register();

    let registry_bindings = RegistryBindings::new(
        &registry,
        core.clone(),
        node_proxy_ids,
        Rc::clone(&sample_observations),
        Rc::clone(&model),
        latest.clone(),
        notifier.clone(),
        Rc::clone(&fail_connection),
    );

    let requests_for_timer = requests;
    let retained_for_timer = Rc::clone(&retained_engineering);
    let observations_for_timer = Rc::clone(&sample_observations);
    let core_for_timer = core.clone();
    let model_for_timer = Rc::clone(&model);
    let latest_for_timer = latest.clone();
    let notifier_for_timer = notifier.clone();
    let request_results_for_timer = request_results.clone();
    let stopped_for_timer = Rc::clone(&stopped);
    let update_timer_for_requests = Arc::clone(&update_timer);
    let collection_rate = Rc::new(Cell::new(DEFAULT_UPDATE_RATE));
    let collection_rate_for_requests = Rc::clone(&collection_rate);
    let collection_rate_for_samples = Rc::clone(&collection_rate);
    let stop_for_timer = Rc::clone(&stop);
    let observations_for_samples = Rc::clone(&sample_observations);
    let core_for_samples = core.clone();
    let model_for_samples = Rc::clone(&model);
    let latest_for_samples = latest.clone();
    let notifier_for_samples = notifier.clone();
    let _update_timer_source = main_loop.loop_().add_io(
        SharedTimerFd(Arc::clone(&update_timer)),
        IoFlags::IN,
        move |timer| {
            if let Err(error) = timer.0.wait() {
                model_for_samples.borrow_mut().diagnostic =
                    Some(format!("sample update timer failed: {error}"));
                publish(
                    &model_for_samples,
                    &latest_for_samples,
                    &notifier_for_samples,
                );
                return;
            }
            update_sample_observations(
                &core_for_samples,
                &observations_for_samples,
                &model_for_samples,
                &latest_for_samples,
                &notifier_for_samples,
                collection_rate_for_samples.get(),
            );
            let rate = observations_for_samples.collection_period();
            if rate != collection_rate_for_samples.get() {
                if let Err(error) = arm_update_timer(&timer.0, rate) {
                    model_for_samples.borrow_mut().diagnostic = Some(error);
                } else {
                    collection_rate_for_samples.set(rate);
                }
            }
        },
    );
    let shutdown_deadline = Cell::new(None::<Instant>);
    let timer = main_loop.loop_().add_timer(move |_| {
        registry_bindings.poll_node_properties();
        loop {
            if stopped_for_timer.get() {
                break;
            }
            let request = if stop_for_timer.get() {
                Ok(Request::Shutdown)
            } else {
                requests_for_timer.try_recv()
            };
            match request {
                Ok(Request::Shutdown) | Err(TryRecvError::Disconnected) => {
                    stopped_for_timer.set(true);
                    if shutdown_deadline.get().is_none() {
                        shutdown_deadline.set(Some(Instant::now() + SHUTDOWN_TIMEOUT));
                    }
                    if let Err(error) =
                        retire_all_sample_observations(&core_for_timer, &observations_for_timer)
                    {
                        model_for_timer.borrow_mut().diagnostic = Some(error);
                    }
                    if !observations_for_timer.has_retiring_observations() {
                        finish();
                    }
                    break;
                }
                Ok(Request::SetProperty {
                    request,
                    source,
                    prop_info_revision,
                    props_revision,
                    props,
                    retained,
                }) => {
                    let node_id = registry_bindings.property_node_id(
                        generation,
                        source,
                        prop_info_revision,
                        props_revision,
                        &model_for_timer.borrow(),
                    );
                    let result =
                        node_id.and_then(|node_id| registry_bindings.set_property(node_id, props));
                    if result.is_ok()
                        && let Some(resource) = retained
                    {
                        retained_for_timer.borrow_mut().insert(
                            request,
                            RetainedEngineering {
                                source,
                                until: RetainedUntil::Props {
                                    info_revision: prop_info_revision,
                                    props_revision,
                                },
                                _resource: resource,
                            },
                        );
                    }
                    if let Err(error) = &result {
                        model_for_timer.borrow_mut().diagnostic = Some(error.clone());
                        publish(&model_for_timer, &latest_for_timer, &notifier_for_timer);
                    }
                    request_results_for_timer
                        .try_send(NativeRequestResult { request, result })
                        .expect("each result-bearing request reserves one result queue slot");
                    notifier_for_timer();
                }
                Ok(Request::ObserveVideo {
                    generation: request_generation,
                    observation,
                    source,
                }) => {
                    let result = if request_generation != generation {
                        Err("discarded a stale video observation request after reconnect".into())
                    } else {
                        source
                            .map(|source| {
                                registry_bindings.source_node_id(
                                    generation,
                                    source,
                                    &model_for_timer.borrow(),
                                )
                            })
                            .transpose()
                            .and_then(|node_id| {
                                set_sample_observation(
                                    &core_for_timer,
                                    &observations_for_timer,
                                    ObservationKind::Video,
                                    observation,
                                    node_id,
                                    &model_for_timer.borrow().nodes,
                                    None,
                                )
                            })
                    };
                    if let Err(error) = result {
                        model_for_timer.borrow_mut().diagnostic = Some(error);
                    }
                    publish(&model_for_timer, &latest_for_timer, &notifier_for_timer);
                }
                Ok(Request::ObservePort {
                    observation,
                    port,
                    selection,
                }) => {
                    let current = model_for_timer.borrow().observation_snapshot();
                    let valid = port.is_current(&current);
                    let result = set_selected_sample_observation(
                        &core_for_timer,
                        &observations_for_timer,
                        ObservationKind::NdArray,
                        observation,
                        valid.then_some(port.source.object_id as u32),
                        &model_for_timer.borrow().nodes,
                        valid.then_some(*port),
                        selection,
                    );
                    if let Err(error) = result {
                        model_for_timer.borrow_mut().diagnostic = Some(error);
                    } else if !valid {
                        model_for_timer.borrow_mut().diagnostic =
                            Some("selected port observation is stale or unavailable".into());
                    }
                    publish(&model_for_timer, &latest_for_timer, &notifier_for_timer);
                }
                Ok(Request::ObserveNdArray {
                    generation: request_generation,
                    observation,
                    source,
                    selection,
                }) => {
                    let result = if request_generation != generation {
                        Err("discarded a stale ndarray observation request after reconnect".into())
                    } else {
                        source
                            .map(|source| {
                                registry_bindings.source_node_id(
                                    generation,
                                    source,
                                    &model_for_timer.borrow(),
                                )
                            })
                            .transpose()
                            .and_then(|node_id| {
                                set_selected_sample_observation(
                                    &core_for_timer,
                                    &observations_for_timer,
                                    ObservationKind::NdArray,
                                    observation,
                                    node_id,
                                    &model_for_timer.borrow().nodes,
                                    None,
                                    selection,
                                )
                            })
                    };
                    if let Err(error) = result {
                        model_for_timer.borrow_mut().diagnostic = Some(error);
                    }
                    publish(&model_for_timer, &latest_for_timer, &notifier_for_timer);
                }
                Ok(Request::SetUpdateRate(rate)) => {
                    observations_for_timer.set_display_period(rate);
                    let rate = observations_for_timer.collection_period();
                    if let Err(error) = arm_update_timer(&update_timer_for_requests, rate) {
                        model_for_timer.borrow_mut().diagnostic = Some(error);
                        publish(&model_for_timer, &latest_for_timer, &notifier_for_timer);
                    } else {
                        collection_rate_for_requests.set(rate);
                    }
                }
                Ok(Request::InvokeSourceCommand {
                    request,
                    source,
                    command,
                    retained,
                }) => {
                    let node_id = registry_bindings.source_node_id(
                        generation,
                        source,
                        &model_for_timer.borrow(),
                    );
                    let result = node_id.and_then(|node_id| {
                        registry_bindings.invoke_source_command(node_id, command)
                    });
                    if result.is_ok()
                        && let Some(resource) = retained
                    {
                        // Failed barriers remain held until native connection teardown.
                        let until = core_for_timer
                            .sync(0)
                            .map(RetainedUntil::Barrier)
                            .unwrap_or(RetainedUntil::Props {
                                info_revision: u64::MAX,
                                props_revision: u64::MAX,
                            });
                        retained_for_timer.borrow_mut().insert(
                            request,
                            RetainedEngineering {
                                source,
                                until,
                                _resource: resource,
                            },
                        );
                    }
                    if let Err(error) = &result {
                        model_for_timer.borrow_mut().diagnostic = Some(error.clone());
                    }
                    request_results_for_timer
                        .try_send(NativeRequestResult { request, result })
                        .expect("each result-bearing request reserves one result queue slot");
                    publish(&model_for_timer, &latest_for_timer, &notifier_for_timer);
                }
                Err(TryRecvError::Empty) => break,
            }
        }

        retire_observed_engineering(
            &mut retained_for_timer.borrow_mut(),
            &model_for_timer.borrow(),
        );
        let rate = observations_for_timer.collection_period();
        if rate != collection_rate_for_requests.get() {
            if let Err(error) = arm_update_timer(&update_timer_for_requests, rate) {
                model_for_timer.borrow_mut().diagnostic = Some(error);
            } else {
                collection_rate_for_requests.set(rate);
            }
        }
        if stopped_for_timer.get()
            && (!observations_for_timer.has_retiring_observations()
                || shutdown_deadline
                    .get()
                    .is_some_and(|deadline| Instant::now() >= deadline))
        {
            finish();
        }
    });
    timer
        .update_timer(Some(REQUEST_POLL_INTERVAL), Some(REQUEST_POLL_INTERVAL))
        .into_result()
        .map_err(display_error)?;

    Ok(Connection {
        _requests: timer,
        _samples: _update_timer_source,
        _done_listener: _core_done_listener,
        _core_listener,
        _registry: registry,
        _core: core,
        _retained: retained_engineering,
        stop,
        finished,
        fail: fail_connection,
    })
}

#[cfg(test)]
fn transport_input_nodes<'a>(
    nodes: impl Iterator<Item = &'a NodeSnapshot>,
    video: &NodeSnapshot,
) -> HashSet<u32> {
    if video.queue_id.is_empty() {
        return HashSet::new();
    }
    nodes
        .filter(|node| {
            node.id != video.id
                && node.queue_id == video.queue_id
                && node.media_class == "Video/Sink"
        })
        .map(|node| node.id)
        .collect()
}

fn arm_update_timer(timer: &TimerFd, rate: Duration) -> Result<(), String> {
    let interval = TimeSpec::from_duration(rate);
    timer
        .set(
            Expiration::IntervalDelayed(interval, interval),
            TimerSetTimeFlags::empty(),
        )
        .map_err(|error| format!("could not set sample update rate: {error}"))
}

fn publish(
    model: &Rc<RefCell<PipeWireGraphState>>,
    latest: &GraphSnapshots,
    notifier: &NativeNotifier,
) {
    latest.replace(model.borrow_mut().snapshot());
    notifier();
}

fn publish_connection_status(
    latest: &GraphSnapshots,
    notifier: &NativeNotifier,
    generation: u64,
    connection_status: ConnectionStatus,
    diagnostic: Option<String>,
) {
    let revision = latest.latest().revision.wrapping_add(1);
    latest.replace(GraphSnapshot {
        generation,
        revision,
        connection_status,
        diagnostic,
        ..GraphSnapshot::default()
    });
    notifier();
}

fn display_error(error: impl std::fmt::Display) -> String {
    error.to_string()
}

#[cfg(test)]
#[path = "pipewire_worker/tests.rs"]
mod tests;
