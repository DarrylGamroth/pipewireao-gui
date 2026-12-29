//! Native RTC adapter using the public owner's bounded client and discovery API.
//! The shared GUI model handles owned DTOs, never SPA PODs or native resources.
#[cfg(test)]
#[path = "rtc_adapter/codec.rs"]
mod codec; // Retired JSON grammar fixtures only, never the selected transport.
use crate::native_rtc::control::{Command, ExecutionResult, Outcome};
use crate::native_rtc::session::client::{self as selection, Connection};
use crate::native_rtc::session::discovery::{self as discovery, DiscoveryEntry, SessionRecord};
use crate::native_rtc::session::transport::{Binding, Client, ClientError, Reply};
use crate::native_rtc::{ExecutionGroupState, LifecycleState, ScalarValue};
use pipewireao_gui::operator_view::instrument::InstrumentDefinition;
use pipewireao_gui::rtc::*;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const POLL_INTERVAL: Duration = Duration::from_millis(20);
const MAX_WORKERS: usize = 2;
static ACTIVE_WORKERS: AtomicUsize = AtomicUsize::new(0);
#[cfg(any(test, feature = "test-support"))]
pub static WORKER_TEST: std::sync::Mutex<()> = std::sync::Mutex::new(());
/// A host's bounded count of active and retiring native RTC workers.
/// Each worker keeps its permit through native completion and destruction.
pub struct WorkerBudget {
    active: AtomicUsize,
    limit: usize,
}
impl WorkerBudget {
    #[allow(
        dead_code,
        reason = "Protocol hosts construct their own bounded worker budget"
    )]
    pub fn new(limit: usize) -> Arc<Self> {
        Arc::new(Self {
            active: AtomicUsize::new(0),
            limit,
        })
    }
    fn reserve(self: &Arc<Self>) -> Result<WorkerPermit, String> {
        self.active
            .try_update(Ordering::AcqRel, Ordering::Acquire, |count| {
                count.checked_add(1).filter(|_| count < self.limit)
            })
            .map(|_| WorkerPermit {
                host: Some(Arc::clone(self)),
            })
            .map_err(|_| {
                "RTC client capacity reached; disconnect an unused GUI or wait for cleanup".into()
            })
    }
}
struct WorkerPermit {
    host: Option<Arc<WorkerBudget>>,
}
impl WorkerPermit {
    fn reserve() -> Result<Self, String> {
        ACTIVE_WORKERS
            .try_update(Ordering::AcqRel, Ordering::Acquire, |count| {
                (count < MAX_WORKERS).then_some(count + 1)
            })
            .map(|_| Self { host: None })
            .map_err(|_| "RTC worker capacity is occupied; wait for bounded cleanup".into())
    }
}
impl Drop for WorkerPermit {
    fn drop(&mut self) {
        let active = self
            .host
            .as_ref()
            .map_or(&ACTIVE_WORKERS, |host| &host.active);
        active.fetch_sub(1, Ordering::AcqRel);
    }
}
/// Admission held by a queued or executing native operation, even after detach.
#[derive(Debug)]
pub struct OperationPermit {
    busy: Arc<AtomicBool>,
    #[cfg(test)]
    before_release: Option<(mpsc::SyncSender<()>, mpsc::Receiver<()>)>,
}
impl OperationPermit {
    #[allow(dead_code)] // Used by the browser-control binary.
    pub fn reserve(busy: Arc<AtomicBool>) -> Result<Self, String> {
        busy.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| "RTC operation is busy".to_owned())?;
        Ok(Self {
            busy,
            #[cfg(test)]
            before_release: None,
        })
    }

    /// Wait for admission before a read-only verification, within its original deadline.
    pub fn wait(
        admission: Arc<AtomicBool>,
        deadline: Instant,
        stopped: impl Fn() -> bool,
    ) -> Result<Self, String> {
        loop {
            if stopped() {
                return Err("RTC attachment canceled before native verification".into());
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err("RTC attachment timed out waiting for another RTC operation".into());
            }
            if let Ok(permit) = OperationPermit::reserve(Arc::clone(&admission)) {
                if stopped() {
                    return Err("RTC attachment canceled before native verification".into());
                }
                if Instant::now() >= deadline {
                    return Err("RTC attachment timed out waiting for another RTC operation".into());
                }
                return Ok(permit);
            }
            thread::sleep(remaining.min(POLL_INTERVAL));
        }
    }
}
impl Drop for OperationPermit {
    fn drop(&mut self) {
        #[cfg(test)]
        if let Some((arrived, resume)) = &self.before_release {
            let _ = arrived.send(());
            let _ = resume.recv_timeout(Duration::from_secs(5));
        }
        self.busy.store(false, Ordering::Release);
    }
}

/// One bounded read-only discovery scan, outside egui.
pub struct RtcDiscovery {
    events: mpsc::Receiver<Result<Vec<RtcSessionEntry>, String>>,
}
impl RtcDiscovery {
    #[cfg(any(test, feature = "test-support"))]
    pub fn pending_test_discovery() -> Self {
        let (_, events) = mpsc::sync_channel(1);
        Self { events }
    }
    pub fn start() -> Result<Self, String> {
        let permit = WorkerPermit::reserve()?;
        let (sender, events) = mpsc::sync_channel(1);
        thread::Builder::new()
            .name("rtc-discovery".into())
            .spawn(move || {
                let _permit = permit;
                let result = std::env::var_os("XDG_RUNTIME_DIR")
                    .ok_or_else(|| "XDG_RUNTIME_DIR is required".into())
                    .and_then(|path| discovery::list_sessions(&PathBuf::from(path)))
                    .map(|entries| entries.into_iter().map(entry_dto).collect());
                let _ = sender.try_send(result);
            })
            .map_err(|e| e.to_string())?;
        Ok(Self { events })
    }
    pub fn poll(&self) -> Option<Result<Vec<RtcSessionEntry>, String>> {
        self.events.try_recv().ok()
    }
}
enum Session {
    Selected(Box<Connection>),
    Locator(Box<Client>),
    #[cfg(any(test, feature = "test-support"))]
    Fake(test_support::FakeSession),
}
impl Session {
    fn publish_settings(&self, json: &str) {
        match self {
            Self::Selected(c) => c.publish_settings(json),
            Self::Locator(c) => c.publish_settings(json),
            #[cfg(any(test, feature = "test-support"))]
            Self::Fake(_) => {}
        }
    }

    fn instrument_definition(&self) -> Option<Result<InstrumentDefinition, String>> {
        match self {
            Self::Selected(c) => c.instrument_definition(),
            Self::Locator(c) => c.instrument_definition(),
            #[cfg(any(test, feature = "test-support"))]
            Self::Fake(_) => None,
        }
    }

    fn poll_health(&mut self) -> Result<(), String> {
        match self {
            Self::Selected(c) => c.poll_health(),
            Self::Locator(c) => c.poll_health(),
            #[cfg(any(test, feature = "test-support"))]
            Self::Fake(c) => c.poll_health(),
        }
    }

    fn request(
        &mut self,
        command: &Command,
        deadline: Instant,
        stopped: impl Fn() -> bool,
    ) -> Result<Reply, ClientError> {
        match self {
            Self::Selected(c) => c.request_with_observation_retry(command, deadline, stopped),
            Self::Locator(c) => c.request_with_observation_retry(command, deadline, stopped),
            #[cfg(any(test, feature = "test-support"))]
            Self::Fake(c) => c.request(command, deadline),
        }
    }

    fn session_id(&self) -> Option<String> {
        match self {
            Self::Selected(c) => Some(c.selected.record.session_id.clone()),
            Self::Locator(c) => c.live_uuid(),
            #[cfg(any(test, feature = "test-support"))]
            Self::Fake(_) => None,
        }
    }
}
/// One retained, verified native client; disconnect sends no owner-stop.
pub struct RtcAdapter {
    generation: u64,
    instrument: Arc<Mutex<Option<Result<InstrumentDefinition, String>>>>,
    requests: mpsc::SyncSender<QueuedRequest>,
    events: mpsc::Receiver<RtcEvent>,
    selection: mpsc::Receiver<Result<RtcSelectedSession, RtcSessionEntry>>,
    busy: AtomicBool,
    ready: AtomicBool,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
    join_on_drop: bool,
}
#[derive(Debug)]
enum Admission {
    Held(OperationPermit),
    Waiting {
        busy: Arc<AtomicBool>,
        deadline: Instant,
    },
}
#[derive(Debug)]
struct QueuedRequest {
    request: RtcRequest,
    artifact: Option<Arc<crate::artifact_loader::StagedFile>>,
    // Drop the immutable artifact before releasing native operation admission.
    admission: Option<Admission>,
}
#[cfg(any(test, feature = "test-support"))]
pub struct TestRtcPeer {
    receiver: mpsc::Receiver<QueuedRequest>,
    sender: mpsc::SyncSender<RtcEvent>,
}

#[cfg(any(test, feature = "test-support"))]
impl TestRtcPeer {
    pub fn take_request(&self) -> Option<RtcRequest> {
        self.receiver.try_recv().ok().map(|queued| queued.request)
    }

    pub fn send(&self, event: RtcEvent) {
        self.sender.try_send(event).expect("empty test event slot");
    }
}

impl RtcAdapter {
    #[cfg(any(test, feature = "test-support"))]
    #[allow(dead_code)] // Used by the bridge binary's host tests.
    pub fn bridge_test_adapter() -> (
        Self,
        mpsc::Receiver<Instant>,
        mpsc::SyncSender<()>,
        Arc<AtomicUsize>,
    ) {
        let deadline = Instant::now() + Duration::from_secs(2);
        while ACTIVE_WORKERS.load(Ordering::Acquire) >= MAX_WORKERS {
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(2));
        }
        test_support::fake_adapter()
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn pending_test_adapter(generation: u64) -> Self {
        let (mut adapter, peer) = Self::test_peer(generation);
        let stopped = adapter.stop.clone();
        adapter.worker = Some(thread::spawn(move || {
            while !stopped.load(Ordering::Acquire) {
                thread::sleep(Duration::from_millis(2));
            }
            drop(peer);
        }));
        adapter
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn test_peer(generation: u64) -> (Self, TestRtcPeer) {
        let (requests, receiver) = mpsc::sync_channel(1);
        let (sender, events) = mpsc::sync_channel(1);
        let (_, selection) = mpsc::channel();
        let adapter = Self {
            generation,
            instrument: Arc::new(Mutex::new(None)),
            requests,
            events,
            selection,
            busy: AtomicBool::new(false),
            ready: AtomicBool::new(true),
            stop: Arc::new(AtomicBool::new(false)),
            worker: None,
            join_on_drop: false,
        };
        (adapter, TestRtcPeer { receiver, sender })
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn queue_test_event(&mut self, event: RtcEvent) {
        let (sender, receiver) = mpsc::sync_channel(1);
        sender.try_send(event).expect("empty test event slot");
        self.events = receiver;
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn queue_test_selection(&mut self, session: RtcSelectedSession) {
        let (sender, receiver) = mpsc::sync_channel(1);
        sender
            .try_send(Ok(session))
            .expect("empty test selection slot");
        self.selection = receiver;
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn set_test_instrument(&self, definition: Option<Result<InstrumentDefinition, String>>) {
        *self.instrument.lock().unwrap() = definition;
    }
    /// Retire this host-owned client before its loading library can unload.
    /// Native GUI clients keep their existing prompt detach by default.
    #[allow(dead_code)] // Used by bridge hosts; native GUI keeps prompt detach.
    pub fn join_on_drop(&mut self) {
        self.join_on_drop = true;
    }

    /// Explicit saved JSON locator-file attachment, never a Unix control socket.
    pub fn start(path: PathBuf, generation: u64) -> Result<Self, String> {
        if path.as_os_str().is_empty() {
            return Err("RTC locator path is empty".into());
        }
        Self::spawn(generation, move |deadline| {
            let inaccessible = |detail: String| {
                Box::new(RtcSessionEntry {
                    record: None,
                    verification: RtcSessionVerification::Inaccessible,
                    detail: bounded_detail(&detail),
                })
            };
            let binding = Binding::from_locator(&path).map_err(inaccessible)?;
            let mut client = Client::connect(binding.clone(), deadline).map_err(inaccessible)?;
            let reply = client
                .request_with_observation_retry(&Command::Status, deadline, || false)
                .map_err(|e| inaccessible(e.to_string()))?;
            let (lifecycle, query_token) = match reply {
                Reply::SessionCompletion(completion) => {
                    if completion.header.result != 0
                        || completion.header.operation != 3
                        || !matches!(&completion.result, Ok(ExecutionResult::Status { .. }))
                    {
                        return Err(inaccessible("direct native Status rejected".into()));
                    }
                    (
                        selection::session_lifecycle(&completion),
                        completion.header.token,
                    )
                }
                _ => return Err(inaccessible("direct native Status rejected".into())),
            };
            let actual = client
                .owner_binding()
                .ok_or_else(|| inaccessible("owner disappeared after Status".into()))?;
            let uuid = client
                .live_uuid()
                .ok_or_else(|| inaccessible("native UUID unavailable".into()))?;
            let record = SessionRecord {
                label: actual.name.clone(),
                session_id: uuid,
                owner_pid: actual.pid,
                incarnation: actual.instance,
                remote: binding.remote,
                node_name: actual.name,
            };
            let selected = RtcSelectedSession {
                record: record_dto(record),
                global_id: actual.global_id,
                object_serial: actual.serial,
                query_token,
                lifecycle: lifecycle_dto(lifecycle),
            };
            Ok((Session::Locator(Box::new(client)), selected))
        })
    }
    pub fn select(record: RtcSessionRecord, generation: u64) -> Result<Self, String> {
        Self::select_record(record, generation, None, None)
    }
    /// Exact discovered candidate, retaining process admission through native verification.
    #[allow(
        dead_code,
        reason = "The bridge supplies the global control admission permit"
    )]
    pub fn select_guarded(
        record: RtcSessionRecord,
        generation: u64,
        admission: Arc<AtomicBool>,
        workers: &Arc<WorkerBudget>,
    ) -> Result<Self, String> {
        Self::select_record(record, generation, Some(admission), Some(workers))
    }
    fn select_record(
        record: RtcSessionRecord,
        generation: u64,
        admission: Option<Arc<AtomicBool>>,
        workers: Option<&Arc<WorkerBudget>>,
    ) -> Result<Self, String> {
        let permit = workers.map_or_else(WorkerPermit::reserve, |workers| workers.reserve())?;
        Self::spawn_with_permit(generation, permit, admission, move |deadline| {
            let connection = selection::select_direct_session(&record_native(record), deadline)
                .map_err(|entry| Box::new(entry_dto(entry)))?;
            let selected = selected_dto(&connection.selected);
            Ok((Session::Selected(Box::new(connection)), selected))
        })
    }
    /// One configured local candidate, selected and verified on its retained worker.
    #[allow(dead_code)] // Used by the browser-control binary.
    pub fn select_configured(
        remote: PathBuf,
        label: String,
        generation: u64,
        admission: Arc<AtomicBool>,
        workers: &Arc<WorkerBudget>,
    ) -> Result<Self, String> {
        Self::spawn_with_permit(
            generation,
            workers.reserve()?,
            Some(admission),
            move |deadline| {
                let failure = |detail: String| {
                    Box::new(RtcSessionEntry {
                        record: None,
                        verification: RtcSessionVerification::Inaccessible,
                        detail: bounded_detail(&detail),
                    })
                };
                let runtime = std::env::var_os("XDG_RUNTIME_DIR")
                    .ok_or_else(|| failure("XDG_RUNTIME_DIR is required".into()))?;
                let entries = discovery::list_sessions(&PathBuf::from(runtime)).map_err(failure)?;
                let mut candidates = entries
                    .iter()
                    .filter_map(|e| e.record.as_ref())
                    .filter(|r| {
                        r.label == label && std::path::Path::new(&r.remote) == remote.as_path()
                    });
                let record = candidates.next().ok_or_else(|| {
                    failure("No configured session on the exact bridge remote".into())
                })?;
                if candidates.next().is_some() {
                    return Err(failure(
                        "Configured session label is ambiguous on the exact bridge remote".into(),
                    ));
                }
                let connection = selection::select_direct_session(record, deadline)
                    .map_err(|entry| Box::new(entry_dto(entry)))?;
                let selected = selected_dto(&connection.selected);
                Ok((Session::Selected(Box::new(connection)), selected))
            },
        )
    }

    fn spawn(
        generation: u64,
        connect: impl FnOnce(Instant) -> Result<(Session, RtcSelectedSession), Box<RtcSessionEntry>>
        + Send
        + 'static,
    ) -> Result<Self, String> {
        Self::spawn_with_permit(generation, WorkerPermit::reserve()?, None, connect)
    }

    fn spawn_with_permit(
        generation: u64,
        permit: WorkerPermit,
        admission: Option<Arc<AtomicBool>>,
        connect: impl FnOnce(Instant) -> Result<(Session, RtcSelectedSession), Box<RtcSessionEntry>>
        + Send
        + 'static,
    ) -> Result<Self, String> {
        let (requests, receiver) = mpsc::sync_channel::<QueuedRequest>(1);
        let (sender, events) = mpsc::sync_channel(1);
        let (selected_sender, selection) = mpsc::sync_channel(1);
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = Arc::clone(&stop);
        let instrument = Arc::new(Mutex::new(None));
        let worker_instrument = Arc::clone(&instrument);
        let worker = thread::Builder::new()
            .name("rtc-client".into())
            .spawn(move || {
                let _permit = permit;
                if worker_stop.load(Ordering::Acquire) {
                    return;
                }
                let deadline = Instant::now() + REQUEST_TIMEOUT;
                // Only initial read-only verification waits for shared admission.
                // Mutation submission still reserves immediately and rejects busy.
                let operation = match admission {
                    Some(admission) => {
                        match OperationPermit::wait(admission, deadline, || {
                            worker_stop.load(Ordering::Acquire)
                        }) {
                            Ok(permit) => Some(permit),
                            Err(detail) => {
                                let _ = selected_sender.try_send(Err(RtcSessionEntry {
                                    record: None,
                                    verification: RtcSessionVerification::Inaccessible,
                                    detail,
                                }));
                                return;
                            }
                        }
                    }
                    None => None,
                };
                if worker_stop.load(Ordering::Acquire) {
                    return;
                }
                let selected = connect(deadline);
                drop(operation);
                let mut session = match selected {
                    Ok((session, selected)) => {
                        *worker_instrument.lock().expect("instrument snapshot mutex") =
                            session.instrument_definition();
                        if worker_stop.load(Ordering::Acquire)
                            || selected_sender.try_send(Ok(selected)).is_err()
                        {
                            return;
                        }
                        session
                    }
                    Err(error) => {
                        let _ = selected_sender.try_send(Err(*error));
                        return;
                    }
                };
                while !worker_stop.load(Ordering::Acquire) {
                    let mut queued = match receiver.recv_timeout(POLL_INTERVAL) {
                        Ok(r) => r,
                        Err(mpsc::RecvTimeoutError::Timeout) => {
                            if let Err(detail) = session.poll_health() {
                                // Revoke admission before publishing loss behind a queued reply.
                                worker_stop.store(true, Ordering::Release);
                                let mut event = RtcEvent::ConnectionLost {
                                    generation,
                                    detail: bounded_detail(&detail),
                                };
                                loop {
                                    match sender.try_send(event) {
                                        Ok(()) | Err(mpsc::TrySendError::Disconnected(_)) => return,
                                        Err(mpsc::TrySendError::Full(pending)) => event = pending,
                                    }
                                    thread::sleep(POLL_INTERVAL);
                                }
                            }
                            continue;
                        }
                        Err(mpsc::RecvTimeoutError::Disconnected) => return,
                    };
                    let request = queued.request;
                    if worker_stop.load(Ordering::Acquire) {
                        return;
                    }
                    let command = match command_native(&request.command) {
                        Ok(c) => c,
                        Err(detail) => {
                            drop(queued.artifact);
                            drop(queued.admission);
                            let _ = sender.try_send(RtcEvent::NotSent {
                                generation: request.generation,
                                id: request.id,
                                detail,
                            });
                            return;
                        }
                    };
                    if worker_stop.load(Ordering::Acquire) {
                        return;
                    }
                    let deadline = match queued.admission.take() {
                        Some(Admission::Waiting { busy, deadline }) => {
                            match OperationPermit::wait(busy, deadline, || {
                                worker_stop.load(Ordering::Acquire)
                            }) {
                                Ok(permit) => {
                                    queued.admission = Some(Admission::Held(permit));
                                    deadline
                                }
                                Err(detail) => {
                                    let _ = sender.try_send(RtcEvent::NotSent {
                                        generation: request.generation,
                                        id: request.id,
                                        detail,
                                    });
                                    return;
                                }
                            }
                        }
                        Some(Admission::Held(permit)) => {
                            queued.admission = Some(Admission::Held(permit));
                            Instant::now() + REQUEST_TIMEOUT
                        }
                        None => Instant::now() + REQUEST_TIMEOUT,
                    };
                    if worker_stop.load(Ordering::Acquire) {
                        return;
                    }
                    let session_id = session.session_id();
                    if let Some(file) = &queued.artifact {
                        file.retain_on_drop(true);
                    }
                    let result =
                        session.request(&command, deadline, || worker_stop.load(Ordering::Acquire));
                    let (event, retired) = match result {
                        Ok(reply) => match reply_dto(&request, session_id, reply) {
                            Ok(reply) => (
                                RtcEvent::Reply {
                                    generation: request.generation,
                                    reply,
                                },
                                false,
                            ),
                            Err(detail) => (
                                RtcEvent::Unknown {
                                    generation: request.generation,
                                    id: request.id,
                                    detail,
                                },
                                true,
                            ),
                        },
                        Err(ClientError::BeforeSend(detail)) => (
                            RtcEvent::NotSent {
                                generation: request.generation,
                                id: request.id,
                                detail,
                            },
                            true,
                        ),
                        Err(ClientError::UnknownOutcome(detail)) => (
                            RtcEvent::Unknown {
                                generation: request.generation,
                                id: request.id,
                                detail,
                            },
                            true,
                        ),
                    };
                    if let Some(file) = &queued.artifact {
                        let submitted = matches!(
                            &event,
                            RtcEvent::Reply {
                                reply: RtcReply {
                                    accepted: Some(true),
                                    response: Ok((
                                        RtcOutcome::Submitted,
                                        RtcResult::Parameter { .. }
                                    )),
                                    ..
                                },
                                ..
                            }
                        );
                        let not_sent = matches!(
                            &event,
                            RtcEvent::NotSent { .. }
                                | RtcEvent::Reply {
                                    reply: RtcReply {
                                        accepted: Some(false),
                                        ..
                                    },
                                    ..
                                }
                        );
                        file.retain_on_drop(!(submitted || not_sent));
                        if submitted && let Some(json) = &file.settings {
                            session.publish_settings(json);
                        }
                    }
                    // A consumer can submit the next operation as soon as it receives the event.
                    // Dispose of the artifact under admission, including on detach.
                    drop(queued.artifact);
                    drop(queued.admission);
                    if worker_stop.load(Ordering::Acquire) {
                        return;
                    }
                    if sender.try_send(event).is_err() || retired {
                        return;
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Self {
            generation,
            instrument,
            requests,
            events,
            selection,
            busy: AtomicBool::new(false),
            ready: AtomicBool::new(false),
            stop,
            worker: Some(worker),
            join_on_drop: false,
        })
    }
    pub fn is_verified(&self) -> bool {
        self.ready.load(Ordering::Acquire) && !self.stop.load(Ordering::Acquire)
    }
    /// Definition remains tied to this adapter's exact verified native binding.
    pub fn instrument_definition(&self) -> Option<Result<InstrumentDefinition, String>> {
        if !self.ready.load(Ordering::Acquire) || self.stop.load(Ordering::Acquire) {
            return None;
        }
        self.instrument
            .lock()
            .expect("instrument snapshot mutex")
            .clone()
    }
    pub fn poll_session(&self) -> Option<Result<RtcSelectedSession, RtcSessionEntry>> {
        let event = self.selection.try_recv().ok()?;
        if event.is_ok() {
            self.ready.store(true, Ordering::Release);
        }
        Some(event)
    }
    /// Queue one explicit request without native I/O on egui.
    pub fn submit(&self, request: RtcRequest) -> Result<(), String> {
        self.submit_with_artifact(request, None)
    }

    pub fn submit_with_artifact(
        &self,
        request: RtcRequest,
        artifact: Option<Arc<crate::artifact_loader::StagedFile>>,
    ) -> Result<(), String> {
        self.submit_guarded(request, artifact, None)
    }

    /// Keep process-wide native admission through execution and artifact disposition.
    pub fn submit_guarded(
        &self,
        request: RtcRequest,
        artifact: Option<Arc<crate::artifact_loader::StagedFile>>,
        operation: Option<OperationPermit>,
    ) -> Result<(), String> {
        self.enqueue(QueuedRequest {
            request,
            artifact,
            admission: operation.map(Admission::Held),
        })
    }

    /// Wait only for the host's first Status, before any native submission.
    /// Its original deadline includes admission waiting and any busy Status retries.
    #[allow(
        dead_code,
        reason = "Bridge hosts defer initial Status; the native GUI keeps direct admission"
    )]
    pub fn submit_initial_status(
        &self,
        request: RtcRequest,
        busy: Arc<AtomicBool>,
    ) -> Result<(), String> {
        if !matches!(request.command, RtcCommand::Status) {
            return Err("Only the initial read-only Status may wait for admission".into());
        }
        self.enqueue(QueuedRequest {
            request,
            artifact: None,
            admission: Some(Admission::Waiting {
                busy,
                deadline: Instant::now() + REQUEST_TIMEOUT,
            }),
        })
    }

    fn enqueue(&self, queued: QueuedRequest) -> Result<(), String> {
        if !self.ready.load(Ordering::Acquire) || self.stop.load(Ordering::Acquire) {
            return Err("RTC session is unverified or disconnected".into());
        }
        self.busy
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| "RTC adapter request slot is occupied".to_owned())?;
        self.requests.try_send(queued).map_err(|e| {
            self.busy.store(false, Ordering::Release);
            e.to_string()
        })
    }
    pub fn poll(&self) -> Option<RtcEvent> {
        let event = self.events.try_recv().ok()?;
        self.busy.store(false, Ordering::Release);
        if matches!(
            event,
            RtcEvent::Unknown { .. } | RtcEvent::NotSent { .. } | RtcEvent::ConnectionLost { .. }
        ) {
            self.ready.store(false, Ordering::Release);
        }
        Some(event)
    }
}
impl pipewireao_gui::rtc::RtcAdapter for RtcAdapter {
    type Artifact = Arc<crate::artifact_loader::StagedFile>;

    fn capabilities(&self) -> RtcCapabilities {
        RtcCapabilities::NATIVE
    }

    fn busy(&self) -> bool {
        !self.is_verified() || self.busy.load(Ordering::Acquire)
    }

    fn submit(
        &mut self,
        action: RtcAdapterRequest,
        artifact: Option<Self::Artifact>,
    ) -> Result<(), String> {
        self.capabilities().check(&action)?;
        let RtcAdapterRequest::Command(request) = action else {
            return Err(
                "Native RTC accepts commands; prepare offset artifacts in the native host".into(),
            );
        };
        if request.generation != self.generation {
            return Err("RTC request generation does not match selection".into());
        }
        match artifact {
            Some(file) => self.submit_with_artifact(request, Some(file)),
            None => RtcAdapter::submit(self, request),
        }
    }

    fn poll(&mut self) -> Result<Vec<RtcAdapterEvent>, String> {
        // One selection and a fixed event budget; never chase a producing worker.
        let mut events = Vec::new();
        if let Some(selection) = self.poll_session() {
            events.push(match selection {
                Ok(session) => RtcAdapterEvent::Selected {
                    generation: self.generation,
                    session,
                },
                Err(entry) => RtcAdapterEvent::SelectionFailed {
                    generation: self.generation,
                    entry,
                },
            });
        }
        for _ in 0..16 {
            let Some(event) = RtcAdapter::poll(self) else {
                break;
            };
            events.push(RtcAdapterEvent::Rtc(event));
        }
        Ok(events)
    }
}

impl Drop for RtcAdapter {
    fn drop(&mut self) {
        self.ready.store(false, Ordering::Release);
        self.stop.store(true, Ordering::Release);
        // Disconnect before joining: ConnectionLost can be waiting behind a
        // full event slot. No consumer can drain it once destruction begins.
        let (_, disconnected) = mpsc::channel();
        drop(std::mem::replace(&mut self.events, disconnected));
        if let Some(worker) = self.worker.take() {
            // An already-sent operation resolves/cleans up within its accepted deadline.
            // Its result is discarded. Globally at most two active/retired workers exist.
            if self.join_on_drop || worker.is_finished() {
                let _ = worker.join();
            }
        }
    }
}
fn bounded_detail(detail: &str) -> String {
    DiscoveryEntry::new(None, discovery::Verification::Malformed, detail).detail
}
pub fn record_native(r: RtcSessionRecord) -> SessionRecord {
    SessionRecord {
        label: r.label,
        session_id: r.session_id,
        owner_pid: r.owner_pid,
        incarnation: r.incarnation,
        remote: r.remote,
        node_name: r.node_name,
    }
}
fn record_dto(r: SessionRecord) -> RtcSessionRecord {
    RtcSessionRecord {
        label: r.label,
        session_id: r.session_id,
        owner_pid: r.owner_pid,
        incarnation: r.incarnation,
        remote: r.remote,
        node_name: r.node_name,
    }
}
fn entry_dto(e: DiscoveryEntry) -> RtcSessionEntry {
    use discovery::Verification as V;
    RtcSessionEntry {
        record: e.record.map(record_dto),
        detail: e.detail,
        verification: match e.verification {
            V::Unverified => RtcSessionVerification::Unverified,
            V::Verified => RtcSessionVerification::Verified,
            V::Inaccessible => RtcSessionVerification::Inaccessible,
            V::Replaced => RtcSessionVerification::Replaced,
            V::Malformed => RtcSessionVerification::Malformed,
        },
    }
}
fn lifecycle_dto(v: selection::SessionLifecycle) -> RtcSessionLifecycle {
    use selection::SessionLifecycle as L;
    match v {
        L::Fault => RtcSessionLifecycle::Fault,
        L::Offline => RtcSessionLifecycle::Offline,
        L::Configuring => RtcSessionLifecycle::Configuring,
        L::SessionReady => RtcSessionLifecycle::SessionReady,
        L::Running => RtcSessionLifecycle::Running,
    }
}
fn selected_dto(s: &selection::SelectedSession) -> RtcSelectedSession {
    RtcSelectedSession {
        record: record_dto(s.record.clone()),
        global_id: s.status.global_id,
        object_serial: s.status.object_serial,
        query_token: s.status.query_token,
        lifecycle: lifecycle_dto(s.status.lifecycle),
    }
}
fn command_native(command: &RtcCommand) -> Result<Command, String> {
    use RtcCommand as C;
    Ok(match command {
        C::Status => Command::Status,
        C::Groups => Command::Groups,
        C::Properties { graph } => Command::Properties(graph.clone()),
        C::PropertyGeneration { graph, node } => {
            Command::PropertyGeneration(graph.clone(), node.clone())
        }
        C::ParameterGeneration { graph, node } => {
            Command::ParameterGeneration(graph.clone(), node.clone())
        }
        C::SessionStart => Command::SessionStart,
        C::SessionStop => Command::SessionStop,
        C::Reset => Command::Reset,
        C::StartGroup { group } => Command::StartGroup(group.clone()),
        C::StopGroup { group } => Command::StopGroup(group.clone()),
        C::PropertiesSet {
            graph,
            values,
            guard,
        } => Command::PropertiesSet(
            graph.clone(),
            values
                .iter()
                .map(|(name, value)| Ok((name.clone(), scalar_native(value)?)))
                .collect::<Result<BTreeMap<_, _>, String>>()?,
            guard.clone(),
        ),
        C::Parameter {
            graph,
            parameter,
            element_type,
            dimensions,
            schema,
            path,
        } => Command::Parameter {
            graph: graph.clone(),
            parameter: parameter.clone(),
            element_type: element_type.clone(),
            shape: dimensions.clone(),
            schema: schema.clone(),
            path: PathBuf::from(path),
        },
    })
}
fn scalar_native(value: &RtcScalar) -> Result<ScalarValue, String> {
    use RtcScalar as S;
    Ok(match value {
        S::Bool(v) => ScalarValue::Bool(*v),
        S::Int(v) => ScalarValue::Int(*v),
        S::Long(v) => ScalarValue::Long(*v),
        S::Float(v) if v.is_finite() => ScalarValue::float(*v),
        S::Double(v) if v.is_finite() => ScalarValue::double(*v),
        S::Id(v) => ScalarValue::Id(*v),
        S::String(v) => ScalarValue::String(v.clone()),
        _ => return Err("RTC scalar must be finite".into()),
    })
}
fn scalar_dto(v: ScalarValue) -> RtcScalar {
    match v {
        ScalarValue::Bool(v) => RtcScalar::Bool(v),
        ScalarValue::Int(v) => RtcScalar::Int(v),
        ScalarValue::Long(v) => RtcScalar::Long(v),
        ScalarValue::Float(v) => RtcScalar::Float(f32::from_bits(v)),
        ScalarValue::Double(v) => RtcScalar::Double(f64::from_bits(v)),
        ScalarValue::Id(v) => RtcScalar::Id(v),
        ScalarValue::String(v) => RtcScalar::String(v),
    }
}
fn state_dto(v: LifecycleState) -> RtcState {
    match v {
        LifecycleState::Offline => RtcState::Offline,
        LifecycleState::Configuring => RtcState::Configuring,
        LifecycleState::Ready => RtcState::Ready,
        LifecycleState::Running => RtcState::Running,
        LifecycleState::Fault => RtcState::Fault,
    }
}
fn group_dto(v: ExecutionGroupState) -> RtcGroupState {
    match v {
        ExecutionGroupState::Stopped => RtcGroupState::Stopped,
        ExecutionGroupState::Running => RtcGroupState::Running,
    }
}
fn generation(requested: i64, active: Option<i64>) -> Result<RtcGeneration, String> {
    Ok(RtcGeneration {
        requested: u64::try_from(requested).map_err(|_| "invalid requested generation")?,
        active: active
            .map(u64::try_from)
            .transpose()
            .map_err(|_| "invalid active generation")?,
    })
}
fn result_dto(result: ExecutionResult) -> Result<(RtcOutcome, RtcResult), String> {
    let outcome = match result.outcome() {
        Outcome::Observed => RtcOutcome::Observed,
        Outcome::Requested => RtcOutcome::Requested,
        Outcome::Completed => RtcOutcome::Completed,
        Outcome::Submitted => RtcOutcome::Submitted,
        Outcome::Active => RtcOutcome::Active,
        Outcome::Accepted => return Err("GUI has no owner Quit intent".into()),
    };
    let result = match result {
        ExecutionResult::Status {
            lifecycle_state,
            status,
        } => RtcResult::Status {
            lifecycle_state: state_dto(lifecycle_state),
            running: status.running,
            owned_nodes: status.owned_nodes as u64,
            owned_links: status.owned_links as u64,
            discarded_buffers: status.discarded_buffers,
        },
        ExecutionResult::Groups { groups } => {
            RtcResult::Groups(groups.into_iter().map(|(n, s)| (n, group_dto(s))).collect())
        }
        ExecutionResult::Properties { graph, properties } => RtcResult::Properties {
            graph,
            values: properties
                .into_iter()
                .map(|(n, v)| (n, scalar_dto(v)))
                .collect(),
        },
        ExecutionResult::PropertyGeneration {
            graph,
            node,
            generation: v,
        } => RtcResult::PropertyGeneration {
            graph,
            node,
            generation: generation(v.requested, v.active)?,
        },
        ExecutionResult::ParameterGeneration {
            graph,
            node,
            generation: v,
        } => RtcResult::ParameterGeneration {
            graph,
            node,
            generation: generation(v.requested, Some(v.active))?,
        },
        ExecutionResult::GroupState {
            group,
            requested,
            observed,
        } => RtcResult::Group {
            group,
            requested: group_dto(requested),
            observed: observed.map(group_dto),
        },
        ExecutionResult::SessionStart { state }
        | ExecutionResult::SessionStop { state }
        | ExecutionResult::Reset { state }
        | ExecutionResult::SourceEnded { state } => RtcResult::Session {
            state: state_dto(state),
        },
        ExecutionResult::PropertiesSet {
            graph,
            generations,
            active_adoption_observed,
        } => RtcResult::PropertiesSet {
            graph,
            generations: generations
                .into_iter()
                .map(|r| {
                    Ok((
                        r.node,
                        r.generation
                            .map(|v| generation(v.requested, v.active))
                            .transpose()?,
                    ))
                })
                .collect::<Result<BTreeMap<_, _>, String>>()?,
            active_adoption_observed,
        },
        ExecutionResult::Parameter {
            graph,
            parameter,
            generation: v,
        } => RtcResult::Parameter {
            graph,
            parameter,
            generation: v
                .map(|v| generation(v.requested, Some(v.active)))
                .transpose()?,
            active_adoption_observed: false,
        },
        ExecutionResult::Quit => return Err("GUI has no owner Quit intent".into()),
    };
    Ok((outcome, result))
}
fn reply_dto(
    request: &RtcRequest,
    verified_session_id: Option<String>,
    reply: Reply,
) -> Result<RtcReply, String> {
    match reply {
        Reply::SessionCompletion(completion) => {
            let state = state_dto(completion.lifecycle);
            let response = match completion.result {
                Ok(result) => Ok(result_dto(result)?),
                Err(error) => Err(RtcRejection {
                    field: error.field,
                    message: error.message,
                }),
            };
            Ok(RtcReply {
                accepted: Some(true),
                id: request.id.clone(),
                session_id: verified_session_id,
                state: Some(state),
                response,
            })
        }
        Reply::SessionRejection(rejection) => Ok(RtcReply {
            accepted: Some(false),
            id: request.id.clone(),
            session_id: verified_session_id,
            state: Some(state_dto(rejection.lifecycle)),
            response: Err(RtcRejection {
                field: rejection.error.field,
                message: rejection.error.message,
            }),
        }),
        Reply::SessionAdministrativeCompletion(_) => {
            Err("unexpected direct-session administrative reply".into())
        }
    }
}
#[cfg(test)]
#[path = "rtc_adapter/live_tests.rs"]
mod live_tests;
#[cfg(test)]
#[path = "rtc_adapter/tests.rs"]
mod tests;

#[cfg(any(test, feature = "test-support"))]
#[path = "rtc_adapter/test_support.rs"]
mod test_support;
