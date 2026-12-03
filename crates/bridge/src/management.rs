//! Host resources behind typed GUI management. Native paths and leases stay here.
use crate::{
    artifact_loader::{ArtifactJob, ImportResult, PreparedArtifact, StagedFile},
    configuration_service::{ConfigurationService, ServiceError},
    files::FileService,
};
#[cfg(test)]
use pipewireao_gui::management;
use pipewireao_gui::{
    artifact::{ArtifactPreview, CatalogSelection, ParameterBinding, validate_catalog_binding},
    configuration::{CatalogArtifact, CatalogPage},
    management::{Action, ErrorKind, Event, PreparedToken, Request, Response},
    operator_view::OperatorViewDocument,
    rtc::{RtcCommand, RtcSelectedSession},
    simulator_settings::{self, SessionFence},
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    fs::File,
    io::Read,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
    time::Instant,
};

const MAX_CONTEXTS: usize = 64;
const MAX_PREPARED: usize = 64;
const MAX_SESSIONS: usize = 16;
const MAX_DEPLOYMENT_JOBS: usize = 64;
static NEXT_GENERATION: AtomicU64 = AtomicU64::new(1);
static SESSIONS: AtomicUsize = AtomicUsize::new(0);
#[derive(Clone)]
struct Context {
    fence: SessionFence,
    label: String,
    remote: String,
    bindings: Vec<ParameterBinding>,
    graphs: BTreeMap<String, u64>,
    capability: String,
}
struct Prepared {
    context: Context,
    graph_serial: u64,
    selection: CatalogSelection,
    artifact: PreparedArtifact,
}
#[derive(Default)]
struct Registry {
    contexts: HashMap<u64, Context>,
    prepared: HashMap<PreparedToken, Prepared>,
}
/// Shared only by the opted-in full RTC and management services.
#[derive(Default)]
pub struct PreparedRegistry(Mutex<Registry>);
impl PreparedRegistry {
    pub fn new() -> Self {
        Self::default()
    }
    /// Publish native-verified attachment and graph identities. This cannot be
    /// called by a browser request; replacement retires all affected preparations.
    pub fn update(
        &self,
        generation: u64,
        selected: &RtcSelectedSession,
        document: &OperatorViewDocument,
        graphs: &BTreeMap<String, u64>,
    ) -> Result<(), String> {
        let session = document
            .session()
            .ok_or("Configured RTC session is unavailable")?;
        if selected.record.label != session.label {
            return Err("Verified session differs from configuration".into());
        }
        let mut context = Context {
            fence: SessionFence {
                generation,
                session_id: selected.record.session_id.clone(),
            },
            label: session.label.clone(),
            remote: selected.record.remote.clone(),
            bindings: document.parameters().to_vec(),
            graphs: graphs.clone(),
            capability: String::new(),
        };
        let mut registry = self.0.lock().map_err(|_| "Prepared registry unavailable")?;
        if !registry.contexts.contains_key(&generation) && registry.contexts.len() >= MAX_CONTEXTS {
            return Err("Prepared context limit reached".into());
        }
        context.capability = match registry
            .contexts
            .get(&generation)
            .filter(|old| old.fence == context.fence)
        {
            Some(old) => old.capability.clone(),
            None => {
                let mut bytes = [0u8; 24];
                File::open("/dev/urandom")
                    .and_then(|mut source| source.read_exact(&mut bytes))
                    .map_err(|_| "Cannot create management context capability")?;
                bytes.iter().map(|byte| format!("{byte:02x}")).collect()
            }
        };
        registry.prepared.retain(|_, prepared| {
            prepared.context.fence.generation != generation
                || (prepared.context.fence == context.fence
                    && prepared.context.capability == context.capability
                    && context.bindings.contains(&prepared.selection.binding)
                    && context.graphs.get(&prepared.selection.binding.graph)
                        == Some(&prepared.graph_serial))
        });
        registry.contexts.insert(generation, context);
        Ok(())
    }
    /// Secret is issued only to the owning full RTC WebSocket, never discovery/HTTP.
    pub(super) fn capability(&self, generation: u64) -> Option<(SessionFence, String)> {
        let registry = self.0.lock().ok()?;
        let context = registry.contexts.get(&generation)?;
        Some((context.fence.clone(), context.capability.clone()))
    }
    fn context_bound(
        &self,
        fence: &SessionFence,
        binding: Option<&ParameterBinding>,
        capability: &str,
    ) -> Result<Context, String> {
        let context = self.context(fence, binding)?;
        if capability.len() != 48
            || context.capability.len() != capability.len()
            || context
                .capability
                .bytes()
                .zip(capability.bytes())
                .fold(0u8, |different, (left, right)| different | (left ^ right))
                != 0
        {
            return Err(
                "Management context capability does not match the retained RTC attachment".into(),
            );
        }
        Ok(context)
    }
    pub fn retire(&self, generation: u64) {
        if let Ok(mut registry) = self.0.lock() {
            registry.contexts.remove(&generation);
            registry
                .prepared
                .retain(|_, prepared| prepared.context.fence.generation != generation);
        }
    }
    fn context(
        &self,
        fence: &SessionFence,
        binding: Option<&ParameterBinding>,
    ) -> Result<Context, String> {
        let registry = self.0.lock().map_err(|_| "Prepared registry unavailable")?;
        let context = registry
            .contexts
            .get(&fence.generation)
            .filter(|context| context.fence == *fence)
            .ok_or("Verified RTC context changed; reconnect before preparing")?;
        if let Some(binding) = binding {
            binding.validate()?;
            if !context.bindings.contains(binding) || !context.graphs.contains_key(&binding.graph) {
                return Err(
                    "Exact declared parameter and current graph observation required".into(),
                );
            }
        }
        Ok(context.clone())
    }
    fn insert(
        &self,
        context: &Context,
        selection: CatalogSelection,
        artifact: PreparedArtifact,
    ) -> Result<PreparedToken, String> {
        if artifact.binding != selection.binding {
            return Err("Prepared payload declaration differs from its selection".into());
        }
        let current = self.context(&context.fence, Some(&selection.binding))?;
        let graph_serial = *context
            .graphs
            .get(&selection.binding.graph)
            .ok_or("Prepared graph identity unavailable")?;
        if current.graphs.get(&selection.binding.graph) != Some(&graph_serial) {
            return Err("Graph changed during preparation".into());
        }
        let mut registry = self.0.lock().map_err(|_| "Prepared registry unavailable")?;
        if !registry
            .contexts
            .get(&context.fence.generation)
            .is_some_and(|active| {
                active.fence == context.fence
                    && active.capability == context.capability
                    && active.bindings.contains(&selection.binding)
                    && active.graphs.get(&selection.binding.graph) == Some(&graph_serial)
            })
        {
            return Err("Prepared context changed during completion".into());
        }
        registry.prepared.retain(|_, prepared| {
            prepared.context.fence != context.fence
                || prepared.selection.binding != selection.binding
        });
        if registry.prepared.len() >= MAX_PREPARED {
            return Err("Prepared artifact limit reached".into());
        }
        let mut source = File::open("/dev/urandom").map_err(|e| e.to_string())?;
        let token = loop {
            let mut bytes = [0; 8];
            source.read_exact(&mut bytes).map_err(|e| e.to_string())?;
            let token = u64::from_le_bytes(bytes);
            if token != 0 && !registry.prepared.contains_key(&token) {
                break token;
            }
        };
        registry.prepared.insert(
            token,
            Prepared {
                context: current,
                graph_serial,
                selection,
                artifact,
            },
        );
        Ok(token)
    }
    /// Resolve once at native dispatch. No browser path is accepted.
    pub fn resolve(
        &self,
        token: PreparedToken,
        fence: &SessionFence,
        graph_serial: u64,
        command: &RtcCommand,
    ) -> Result<(RtcCommand, Arc<StagedFile>), String> {
        let registry = self.0.lock().map_err(|_| "Prepared registry unavailable")?;
        let prepared = registry
            .prepared
            .get(&token)
            .ok_or("Unknown or retired prepared artifact")?;
        let context = registry
            .contexts
            .get(&fence.generation)
            .filter(|context| context.fence == *fence)
            .ok_or("Prepared session changed")?;
        let binding = &prepared.selection.binding;
        if prepared.context.fence != *fence
            || prepared.context.capability != context.capability
            || prepared.graph_serial != graph_serial
            || context.graphs.get(&binding.graph) != Some(&graph_serial)
            || !context.bindings.contains(binding)
        {
            return Err("Prepared artifact context changed".into());
        }
        let expected = RtcCommand::Parameter {
            graph: binding.graph.clone(),
            parameter: binding.parameter.clone(),
            element_type: "F32_LE".into(),
            dimensions: binding.shape.clone(),
            schema: binding.schema.clone(),
            path: String::new(),
        };
        if *command != expected {
            return Err("Parameter differs from its prepared declaration".into());
        }
        let mut native = expected;
        if let RtcCommand::Parameter { path, .. } = &mut native {
            *path = prepared.artifact.file.path().to_string_lossy().into_owned();
        }
        Ok((native, Arc::clone(&prepared.artifact.file)))
    }
    pub fn consume(&self, token: PreparedToken) {
        if let Ok(mut registry) = self.0.lock() {
            registry.prepared.remove(&token);
        }
    }
}

struct SessionPermit;
impl SessionPermit {
    fn reserve() -> Result<Self, String> {
        SESSIONS
            .try_update(Ordering::AcqRel, Ordering::Acquire, |count| {
                (count < MAX_SESSIONS).then_some(count + 1)
            })
            .map_err(|_| "Management session limit reached")?;
        Ok(Self)
    }
}
impl Drop for SessionPermit {
    fn drop(&mut self) {
        SESSIONS.fetch_sub(1, Ordering::AcqRel);
    }
}
enum Pending {
    Catalog(u64),
    Get {
        id: u64,
        selection: CatalogSelection,
        context: Context,
    },
    Register {
        id: u64,
    },
    Simulator {
        id: u64,
        request: simulator_settings::Request,
    },
    Artifact {
        id: u64,
        selection: CatalogSelection,
        context: Context,
        job: ArtifactJob,
    },
}
/// One authenticated management WebSocket owns exactly one service session.
pub struct ManagementSession {
    rtc_controls: bool,
    generation: u64,
    last_id: u64,
    document: OperatorViewDocument,
    registry: Arc<PreparedRegistry>,
    files: FileService,
    bound_rtc: Option<(SessionFence, String)>,
    sessions: Option<Arc<crate::sessions::SessionBroker>>,
    current_attachment: Option<String>,
    target_remote: Option<String>,
    configuration: Option<ConfigurationService>,
    simulator: Option<ConfigurationService>,
    pending: Option<Pending>,
    response: Option<Response>,
    jobs: HashMap<String, (SessionFence, simulator_settings::Job)>,
    _permit: SessionPermit,
}
impl ManagementSession {
    #[cfg(test)]
    pub fn new(
        document: OperatorViewDocument,
        registry: Arc<PreparedRegistry>,
    ) -> Result<Self, String> {
        Self::with_optional_sessions(document, registry, None, None, None, true)
    }
    pub fn with_sessions(
        document: OperatorViewDocument,
        registry: Arc<PreparedRegistry>,
        sessions: Arc<crate::sessions::SessionBroker>,
        current_attachment: Option<String>,
        remote: String,
        rtc_controls: bool,
    ) -> Result<Self, String> {
        let remote = super::instrument::absolute_remote(&remote)?
            .to_string_lossy()
            .into_owned();
        Self::with_optional_sessions(
            document,
            registry,
            Some(sessions),
            current_attachment,
            Some(remote),
            rtc_controls,
        )
    }
    fn with_optional_sessions(
        document: OperatorViewDocument,
        registry: Arc<PreparedRegistry>,
        sessions: Option<Arc<crate::sessions::SessionBroker>>,
        current_attachment: Option<String>,
        target_remote: Option<String>,
        rtc_controls: bool,
    ) -> Result<Self, String> {
        let permit = SessionPermit::reserve()?;
        let generation = NEXT_GENERATION
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |value| {
                value.checked_add(1)
            })
            .map_err(|_| "Management generations exhausted")?;
        Ok(Self {
            rtc_controls,
            generation,
            last_id: 0,
            document,
            registry,
            files: FileService::new(),
            bound_rtc: None,
            sessions,
            current_attachment,
            target_remote,
            configuration: rtc_controls
                .then(|| ConfigurationService::configured().ok())
                .flatten(),
            simulator: rtc_controls
                .then(|| ConfigurationService::simulator().ok())
                .flatten(),
            pending: None,
            response: None,
            jobs: HashMap::new(),
            _permit: permit,
        })
    }
    pub fn generation(&self) -> u64 {
        self.generation
    }
    pub fn hello(&self) -> Response {
        self.response(
            0,
            Event::Ready {
                catalog_available: self.configuration.is_some(),
                simulator_available: self.simulator.is_some(),
            },
        )
    }
    fn validate_target(&self, context: &Context) -> Result<(), String> {
        if self
            .document
            .session()
            .is_none_or(|session| session.label != context.label)
        {
            return Err("RTC context label differs from this management configuration".into());
        }
        if let Some(remote) = &self.target_remote
            && std::path::Path::new(remote) != std::path::Path::new(&context.remote)
        {
            return Err("RTC context remote differs from this management target".into());
        }
        if let Some(attachment) = &self.current_attachment {
            let target = self
                .sessions
                .as_ref()
                .ok_or("Session broker unavailable")?
                .resolve(attachment)?;
            let record = target
                .record()
                .ok_or("Standalone observation cannot borrow RTC management authority")?;
            if record.session_id != context.fence.session_id
                || std::path::Path::new(&record.remote) != std::path::Path::new(&context.remote)
                || std::path::Path::new(target.remote()) != std::path::Path::new(&context.remote)
            {
                return Err(
                    "RTC context differs from the immutable selected session target".into(),
                );
            }
        }
        Ok(())
    }
    fn bound_context(
        &self,
        fence: &SessionFence,
        binding: Option<&ParameterBinding>,
    ) -> Result<Context, String> {
        let (bound, capability) = self
            .bound_rtc
            .as_ref()
            .filter(|(bound, _)| bound == fence)
            .ok_or("Management socket is not bound to this RTC attachment")?;
        let context = self.registry.context_bound(bound, binding, capability)?;
        self.validate_target(&context)?;
        Ok(context)
    }
    fn response(&self, id: u64, event: Event) -> Response {
        Response {
            generation: self.generation,
            id,
            event,
        }
    }
    fn reject(&mut self, id: u64, kind: ErrorKind, detail: String) {
        self.response = Some(self.response(id, Event::Error { kind, detail }));
    }
    /// Admission errors establish not-sent; owner endpoint failures are polled as
    /// explicit rejection, unavailable reads, or unknown mutating outcomes.
    pub fn request(&mut self, request: Request) -> Result<(), String> {
        if request.generation != self.generation || request.id == 0 || request.id <= self.last_id {
            return Err("Stale management request identity".into());
        }
        self.last_id = request.id;
        if self.pending.is_some() || self.response.is_some() {
            return Err("Management request already pending".into());
        }
        let id = request.id;
        if !self.rtc_controls && !matches!(request.action, Action::File { .. }) {
            self.reject(
                id,
                ErrorKind::Unavailable,
                "RTC management requires host permission".into(),
            );
            return Ok(());
        }
        if matches!(
            request.action,
            Action::Catalog { .. } | Action::Prepare { .. } | Action::Import { .. }
        ) && self.configuration.is_none()
        {
            self.reject(
                id,
                ErrorKind::Unavailable,
                "Configuration owner unavailable".into(),
            );
            return Ok(());
        }
        if matches!(request.action, Action::Simulator { .. }) && self.simulator.is_none() {
            self.reject(
                id,
                ErrorKind::Unavailable,
                "Simulator management owner unavailable".into(),
            );
            return Ok(());
        }
        match request.action {
            Action::BindRtc { fence, capability } => {
                let context = self.registry.context_bound(&fence, None, &capability)?;
                self.validate_target(&context)?;
                self.bound_rtc = Some((fence.clone(), capability));
                self.response = Some(self.response(id, Event::RtcBound { fence }));
            }
            Action::Reconnect { handle, fence } => {
                if !self
                    .bound_rtc
                    .as_ref()
                    .is_some_and(|(bound, _)| *bound == fence)
                {
                    return Err("Reconnect belongs to another management attachment".into());
                }
                let (locator, uuid) = self.lookup_reconnect(&handle, &fence)?;
                let selection = self
                    .sessions
                    .as_ref()
                    .ok_or("Session discovery is unavailable")?
                    .reconnect(&locator, &uuid, self.current_attachment.as_deref())?;
                self.response = Some(self.response(id, Event::SessionSelected { selection }));
            }
            Action::File { request } => {
                let response = self.files.process(request)?;
                self.response = Some(self.response(id, Event::File { response }));
            }
            Action::Catalog { after } => {
                self.configuration
                    .as_mut()
                    .ok_or("Configuration owner unavailable")?
                    .request(
                        "list",
                        json!({"limit":50,"after_sequence":after.unwrap_or(0)}),
                    )?;
                self.pending = Some(Pending::Catalog(id));
            }
            Action::Prepare { selection, fence } => {
                let context = self.bound_context(&fence, Some(&selection.binding))?;
                if !self.document.parameters().contains(&selection.binding)
                    || selection.id.is_empty()
                    || selection.id.len() > 4096
                {
                    return Err("Invalid catalog selection".into());
                }
                self.configuration
                    .as_mut()
                    .ok_or("Configuration owner unavailable")?
                    .request(
                        "get",
                        json!({"id":selection.id,"layout":selection.binding.layout}),
                    )?;
                self.pending = Some(Pending::Get {
                    id,
                    selection,
                    context,
                });
            }
            Action::Import {
                file,
                dataset,
                binding,
            } => {
                binding.validate()?;
                let label = &self
                    .document
                    .session()
                    .ok_or("Catalog operations require an explicit operator session scope")?
                    .label;
                if !self.document.parameters().contains(&binding) {
                    return Err("Parameter declaration changed".into());
                }
                let lease = self.files.completed_file(file)?;
                let hdu = dataset
                    .checked_add(1)
                    .filter(|hdu| *hdu <= 1024)
                    .ok_or("Invalid FITS HDU")?;
                let arguments = json!({"path":lease.path(),"type":"Float32","shape":binding.shape,"hdu":hdu,"axes":(1..=binding.shape.len()).collect::<Vec<_>>(),"label":binding.title,"scope":{"session_label":label,"graph":binding.graph,"parameter":binding.parameter},"schema":binding.schema,"metadata":{"units":binding.units}});
                self.configuration
                    .as_mut()
                    .ok_or("Configuration owner unavailable")?
                    .request_retaining("register", arguments, Some(lease))?;
                self.pending = Some(Pending::Register { id });
            }
            Action::Simulator { request } => {
                match &request {
                    simulator_settings::Request::Describe(fence) => {
                        self.bound_context(fence, None)?;
                    }
                    simulator_settings::Request::Rebuild { fence, .. } => {
                        self.bound_context(fence, None)?;
                        // One owner request is pending at a time. Admitting it
                        // reserves this slot until its receipt is accepted.
                        if self.jobs.len() >= MAX_DEPLOYMENT_JOBS {
                            return Err("Deployment receipt limit reached".into());
                        }
                    }
                    simulator_settings::Request::Job(job) => {
                        if !self.jobs.contains_key(job) {
                            return Err("Unknown connection-owned deployment job".into());
                        }
                    }
                }
                if !self.document.views().iter().any(|view|matches!(view,pipewireao_gui::operator_view::OperatorViewSpec::NodeProperties(view) if view.simulator_settings)){return Err("Simulator settings are not configured".into());}
                self.simulator
                    .as_mut()
                    .ok_or("Simulator management owner unavailable")?
                    .request(request.operation(), request.arguments())?;
                self.pending = Some(Pending::Simulator { id, request });
            }
        }
        Ok(())
    }
    pub(super) fn wake_at(&self, pending_poll_at: Instant) -> Option<Instant> {
        let pending = self.pending.is_some() || self.response.is_some();
        self.files
            .next_deadline()
            .into_iter()
            .chain(pending.then_some(pending_poll_at))
            .min()
    }

    pub fn poll(&mut self) -> Option<Response> {
        self.files.expire_stalled(Instant::now());
        if let Some(response) = self.response.take() {
            return Some(response);
        }
        let pending = self.pending.as_ref()?;
        if let Pending::Artifact { job, .. } = pending {
            let result = job.poll()?;
            let Some(Pending::Artifact {
                id,
                selection,
                context,
                ..
            }) = self.pending.take()
            else {
                unreachable!()
            };
            let result = result.and_then(|result| match result {
                ImportResult::Prepared(artifact) => {
                    self.bound_context(&context.fence, Some(&selection.binding))?;
                    let preview = artifact.preview.clone();
                    let token = self
                        .registry
                        .insert(&context, selection.clone(), *artifact)?;
                    Ok(Event::Prepared {
                        token,
                        selection,
                        preview,
                    })
                }
                _ => Err("Unexpected artifact preparation result".into()),
            });
            return Some(self.response(
                id,
                result.unwrap_or_else(|detail| Event::Error {
                    kind: ErrorKind::Rejected,
                    detail,
                }),
            ));
        }
        let simulator = matches!(pending, Pending::Simulator { .. });
        let result = if simulator {
            self.simulator.as_mut()?.poll()?
        } else {
            self.configuration.as_mut()?.poll()?
        };
        let pending = self.pending.take().unwrap();
        let id = match &pending {
            Pending::Catalog(id)
            | Pending::Get { id, .. }
            | Pending::Register { id }
            | Pending::Simulator { id, .. }
            | Pending::Artifact { id, .. } => *id,
        };
        match result {
            Err(error) => {
                let (kind, detail) = match error {
                    ServiceError::Rejected(detail) => (ErrorKind::Rejected, detail),
                    ServiceError::Unavailable(detail) => (
                        if matches!(
                            pending,
                            Pending::Register { .. }
                                | Pending::Simulator {
                                    request: simulator_settings::Request::Rebuild { .. },
                                    ..
                                }
                        ) {
                            ErrorKind::Unknown
                        } else {
                            ErrorKind::Unavailable
                        },
                        detail,
                    ),
                };
                self.reject(id, kind, detail);
            }
            Ok(value) => {
                let mutating = matches!(
                    pending,
                    Pending::Register { .. }
                        | Pending::Simulator {
                            request: simulator_settings::Request::Rebuild { .. },
                            ..
                        }
                );
                if let Err(detail) = self.accept(pending, value) {
                    self.reject(
                        id,
                        if mutating {
                            ErrorKind::Unknown
                        } else {
                            ErrorKind::Rejected
                        },
                        detail,
                    );
                }
            }
        }
        self.response.take()
    }
    fn accept(&mut self, pending: Pending, value: Value) -> Result<(), String> {
        match pending {
            Pending::Catalog(id) => {
                let page: CatalogPage = serde_json::from_value(value).map_err(|e| e.to_string())?;
                if page.items.len() > 100 {
                    return Err("Catalog owner page exceeds limit".into());
                }
                self.response = Some(self.response(id, Event::Catalog { page }));
            }
            Pending::Register { id } => {
                let artifact: CatalogArtifact =
                    serde_json::from_value(value).map_err(|e| e.to_string())?;
                self.response = Some(self.response(id, Event::Registered { artifact }));
            }
            Pending::Get {
                id,
                selection,
                context,
            } => {
                self.bound_context(&context.fence, Some(&selection.binding))?;
                let artifact: CatalogArtifact =
                    serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
                if artifact.id != selection.id {
                    return Err("Owner returned a different artifact identity".into());
                }
                validate_catalog_binding(&artifact, &value, &selection.binding, &context.label)?;
                let path = value
                    .get("prepared_path")
                    .and_then(Value::as_str)
                    .ok_or("Owner omitted immutable materialization")?;
                let preview = ArtifactPreview {
                    file: format!("{} · {}", artifact.label(), artifact.id),
                    dataset: "Stored artifact".into(),
                    source_type: "Float32".into(),
                    shape: selection.binding.shape.clone(),
                    units: selection.binding.units.clone(),
                    attributes: BTreeMap::from([
                        ("Artifact ID".into(), artifact.id),
                        ("Content OID".into(), artifact.content_oid),
                        ("Commit OID".into(), artifact.commit_oid),
                        ("Object format".into(), artifact.object_format),
                    ]),
                };
                let mut job =
                    ArtifactJob::catalog(PathBuf::from(path), selection.binding.clone(), preview)?;
                job.join_on_drop();
                self.pending = Some(Pending::Artifact {
                    id,
                    selection,
                    context,
                    job,
                });
            }
            Pending::Simulator { id, request } => match request {
                simulator_settings::Request::Describe(fence) => {
                    self.bound_context(&fence, None)?;
                    let description: simulator_settings::Description =
                        serde_json::from_value(value).map_err(|e| e.to_string())?;
                    if description.session_id != fence.session_id {
                        return Err("Simulator description session changed".into());
                    }
                    self.response =
                        Some(self.response(id, Event::SimulatorDescription { description }));
                }
                request => {
                    let mut job: simulator_settings::Job =
                        serde_json::from_value(value).map_err(|e| e.to_string())?;
                    let fence = match request {
                        simulator_settings::Request::Rebuild { fence, .. } => fence,
                        simulator_settings::Request::Job(ref id) => {
                            if job.id != *id {
                                return Err("Owner returned a different deployment job".into());
                            }
                            self.jobs.get(id).ok_or("Unknown deployment job")?.0.clone()
                        }
                        _ => unreachable!(),
                    };
                    if self.jobs.len() >= MAX_DEPLOYMENT_JOBS && !self.jobs.contains_key(&job.id) {
                        return Err("Deployment receipt limit reached".into());
                    }
                    self.jobs.insert(job.id.clone(), (fence, job.clone()));
                    job.locator = job
                        .locator
                        .as_ref()
                        .map(|_| format!("management-job:{}", job.id));
                    self.response = Some(self.response(id, Event::SimulatorJob { job }));
                }
            },
            Pending::Artifact { .. } => return Err("Unexpected artifact owner result".into()),
        }
        Ok(())
    }
    /// Resolve an explicit opaque reconnect choice on the host. The caller must
    /// discover and freshly verify the replacement session before attachment.
    pub fn lookup_reconnect(
        &self,
        handle: &str,
        fence: &SessionFence,
    ) -> Result<(String, String), String> {
        let id = handle
            .strip_prefix("management-job:")
            .ok_or("Invalid reconnect handle")?;
        let (original, job) = self.jobs.get(id).ok_or("Unknown deployment receipt")?;
        if original != fence || job.state != simulator_settings::JobState::Complete {
            return Err("Deployment context changed or job is incomplete".into());
        }
        Ok((
            job.locator
                .clone()
                .ok_or("Owner omitted replacement locator")?,
            job.session_id
                .clone()
                .ok_or("Owner omitted replacement identity")?,
        ))
    }
}
#[cfg(test)]
mod tests;
