//! Browser controls retain the native adapter and its exact verified authority.
use std::{
    collections::BTreeMap,
    num::NonZeroUsize,
    path::PathBuf,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

use crate::{
    artifact_loader::stage_parameter_values,
    pipewire_worker::{ConnectionStatus, GraphSnapshot, NodeSnapshot},
    rtc_adapter::{OperationPermit, RtcAdapter, WorkerBudget},
};
use pipewireao_gui::{
    artifact::ParameterBinding,
    client::{ConnectionGeneration, NodeIdentity, PropertyKey},
    operator_view::{ConfigLimits, OperatorViewDocument, OperatorViewSpec},
    property_editor::validate_rtc_scalar,
    rtc::*,
    rtc_bridge::{self, Action, Event, Response},
};

// Full browser clients already share a bounded sixteen-connection session
// broker. Give their active/retiring RTC attachments the same host-wide bound;
// the native GUI retains its separate two-worker active/retiring budget.
pub(crate) const MAX_RTC_CLIENTS: usize = 16;
static NEXT_GENERATION: AtomicU64 = AtomicU64::new(1);
static OPERATION: OnceLock<Arc<AtomicBool>> = OnceLock::new();

/// Share native admission with full-profile engineering operations. Its resource
/// is retained by the worker until readback/barrier completion or teardown.
pub(super) fn reserve_operation() -> Result<OperationPermit, String> {
    OperationPermit::reserve(operation_admission())
}

pub(super) fn operation_admission() -> Arc<AtomicBool> {
    Arc::clone(OPERATION.get_or_init(|| Arc::new(AtomicBool::new(false))))
}

/// Process-wide admission shared by every browser control connection.
pub(super) struct Control {
    remote: PathBuf,
    document: OperatorViewDocument,
    busy: Arc<AtomicBool>,
    workers: Arc<WorkerBudget>,
    profile: rtc_bridge::Profile,
    registry: Option<Arc<crate::management::PreparedRegistry>>,
    selected_record: Option<RtcSessionRecord>,
}

impl Control {
    pub(super) fn new(
        remote: String,
        document: OperatorViewDocument,
        workers: Arc<WorkerBudget>,
    ) -> Result<Arc<Self>, String> {
        Self::with_profile(remote, document, rtc_bridge::Profile::Restricted, workers)
    }

    /// Construct the explicitly selected transport profile. It never enables a client.
    pub(super) fn with_profile(
        remote: String,
        document: OperatorViewDocument,
        profile: rtc_bridge::Profile,
        workers: Arc<WorkerBudget>,
    ) -> Result<Arc<Self>, String> {
        Ok(Arc::new(Self {
            profile,
            workers,
            registry: None,
            selected_record: None,
            remote: super::instrument::absolute_remote(&remote)?,
            document,
            busy: operation_admission(),
        }))
    }

    /// Full-profile attachment sharing only host-owned prepared resources with management.
    pub(super) fn with_registry(
        remote: String,
        document: OperatorViewDocument,
        registry: Arc<crate::management::PreparedRegistry>,
        workers: Arc<WorkerBudget>,
    ) -> Result<Arc<Self>, String> {
        let mut control = Self::with_profile(remote, document, rtc_bridge::Profile::Full, workers)?;
        Arc::get_mut(&mut control)
            .ok_or("RTC control construction failed")?
            .registry = Some(registry);
        Ok(control)
    }

    /// Bind an explicit discovered record rather than resolving a potentially
    /// ambiguous label again. Fresh retained native verification still occurs.
    pub(super) fn with_registry_selected(
        remote: String,
        document: OperatorViewDocument,
        registry: Arc<crate::management::PreparedRegistry>,
        record: RtcSessionRecord,
        workers: Arc<WorkerBudget>,
    ) -> Result<Arc<Self>, String> {
        let mut control = Self::with_registry(remote, document, registry, workers)?;
        if std::path::Path::new(&record.remote) != control.remote.as_path()
            || control
                .document
                .session()
                .is_none_or(|session| session.label != record.label)
        {
            return Err("Selected record differs from configured host context".into());
        }
        Arc::get_mut(&mut control)
            .ok_or("RTC construction failed")?
            .selected_record = Some(record);
        Ok(control)
    }

    pub(super) fn attach(self: &Arc<Self>) -> Result<Attachment, String> {
        let mut generation = NEXT_GENERATION.load(Ordering::Acquire);
        loop {
            let next = generation
                .checked_add(1)
                .ok_or("RTC generations exhausted")?;
            match NEXT_GENERATION.compare_exchange_weak(
                generation,
                next,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => break,
                Err(actual) => generation = actual,
            }
        }
        let label = self
            .document
            .session()
            .ok_or("Configuration does not select an RTC session")?
            .label
            .clone();
        let admission = Arc::clone(&self.busy);
        let mut adapter = if let Some(record) = &self.selected_record {
            RtcAdapter::select_guarded(record.clone(), generation, admission, &self.workers)?
        } else {
            RtcAdapter::select_configured(
                self.remote.clone(),
                label,
                generation,
                admission,
                &self.workers,
            )?
        };
        adapter.join_on_drop();
        let mut model = RtcModel::new();
        model.connect_generation(generation);
        Ok(Attachment {
            control: Arc::clone(self),
            generation,
            adapter: Some(adapter),
            model,
            selected: None,
            resolved: None,
            graph: GraphSnapshot::default(),
            enabled: false,
            last_id: 0,
            last_native_id: 0,
            pending: None,
            response: None,
            context_response: None,
            last_context: None,
            loops: CorrectionLoops::default(),
            loop_graphs: BTreeMap::new(),
        })
    }
}

/// One connection; read-only until its explicit Enable action.
pub(super) struct Attachment {
    control: Arc<Control>,
    generation: u64,
    adapter: Option<RtcAdapter>,
    model: RtcModel,
    selected: Option<RtcSelectedSession>,
    resolved: Option<OperatorViewDocument>,
    graph: GraphSnapshot,
    enabled: bool,
    last_id: u64,
    last_native_id: u64,
    pending: Option<PendingRequest>,
    response: Option<Response>,
    context_response: Option<Response>,
    last_context: Option<String>,
    loops: CorrectionLoops,
    loop_graphs: BTreeMap<String, NodeIdentity>,
}

struct PendingRequest {
    id: u64,
    browser_id: String,
    native_id: String,
    /// Graph identity at admission of a Properties read.
    properties_graph: Option<(String, NodeIdentity)>,
}

impl Attachment {
    /// The server must use this profile for both request and response codecs.
    pub(super) fn profile(&self) -> rtc_bridge::Profile {
        self.control.profile
    }

    pub(super) fn generation(&self) -> u64 {
        self.generation
    }

    pub(super) fn update_graph(&mut self, graph: &GraphSnapshot) {
        let prior = self.loop_graphs.len();
        self.loop_graphs
            .retain(|name, identity| graph_identity(graph, name) == Some(*identity));
        if let Some(pending) = &mut self.pending
            && pending
                .properties_graph
                .as_ref()
                .is_some_and(|(name, identity)| graph_identity(graph, name) != Some(*identity))
        {
            pending.properties_graph = None;
        }
        if graph.generation != self.graph.generation || self.loop_graphs.len() != prior {
            if let Some(registry) = &self.control.registry {
                registry.retire(self.generation);
            }
            // Replacement retires local recovery proof even when names match.
            self.loops = CorrectionLoops::default();
            if let Some(Response {
                event: Event::Loops(controls),
                ..
            }) = &mut self.response
            {
                for control in controls {
                    control.choices.clear();
                }
            }
        }
        self.graph = graph.clone();
    }

    fn response(&self, id: u64, event: Event) -> Response {
        Response {
            generation: self.generation,
            id,
            event,
        }
    }

    fn retire(&mut self) {
        if let Some(registry) = &self.control.registry {
            registry.retire(self.generation);
        }
        self.enabled = false;
        self.context_response = None;
        self.last_context = None;
        self.resolved = None;
        self.selected = None;
        self.adapter.take();
        self.model.disconnect();
    }

    pub(super) fn poll(&mut self) -> Option<Response> {
        if let Some(response) = self.response.take() {
            return Some(response);
        }
        if let Some(response) = self.context_response.take() {
            return Some(response);
        }
        let adapter = self.adapter.as_ref()?;
        if self.selected.is_none() {
            let selection = adapter.poll_session()?;
            return Some(match selection {
                Ok(selected) => {
                    self.resolved = adapter
                        .instrument_definition()
                        .and_then(Result::ok)
                        .and_then(|definition| {
                            self.control
                                .document
                                .resolve_instrument(&definition, limits())
                                .ok()
                        });
                    self.selected = Some(selected.clone());
                    self.response(0, Event::Selected(selected))
                }
                Err(error) => {
                    self.retire();
                    self.response(0, Event::Rejected(error.detail))
                }
            });
        }
        let event = adapter.poll()?;
        if matches!(
            &event,
            RtcEvent::Reply {
                reply: RtcReply {
                    response: Err(_),
                    ..
                },
                ..
            }
        ) {
            self.enabled = false;
        }
        let retired = matches!(
            event,
            RtcEvent::Unknown { .. } | RtcEvent::NotSent { .. } | RtcEvent::ConnectionLost { .. }
        );
        self.model.apply(event.clone());
        let snapshot = self.model.snapshot();
        if let RtcEvent::Reply { generation, reply } = &event
            && *generation == self.generation
            && let Some(pending) = &self.pending
            && pending.native_id == reply.id
            && let Some((name, identity)) = &pending.properties_graph
            && graph_identity(&self.graph, name) == Some(*identity)
            && matches!(&snapshot.last, Some(RtcLastOutcome::Accepted {
                request,
                result: RtcResult::Properties { graph, .. },
                ..
            }) if request.id == pending.native_id && graph == name)
        {
            self.loop_graphs.insert(name.clone(), *identity);
        }
        let snapshot = self.update_loops(snapshot);
        if self.control.profile == rtc_bridge::Profile::Full {
            self.response = Some(self.response(0, Event::Loops(self.loop_controls(&snapshot))));
        }
        let (id, event) = if matches!(event, RtcEvent::ConnectionLost { .. }) {
            self.pending.take();
            (0, event)
        } else if let Some(pending) = self.pending.take() {
            (pending.id, external_event(event, &pending.browser_id))
        } else {
            (0, event)
        };
        if retired || !snapshot.connected {
            self.retire();
        }
        Some(self.response(id, Event::Rtc(event)))
    }

    pub(super) fn request(&mut self, request: rtc_bridge::Request) -> Result<(), String> {
        if request.generation != self.generation {
            return Err("Stale RTC connection generation".into());
        }
        if request.id == 0 || request.id <= self.last_id {
            return Err("RTC request IDs must increase".into());
        }
        self.last_id = request.id;
        if self.response.is_some() {
            return Err("RTC response is pending".into());
        }
        let adapter = self
            .adapter
            .as_ref()
            .filter(|adapter| adapter.is_verified())
            .ok_or("RTC session is unverified or disconnected")?;
        let selected = self.selected.as_ref().ok_or("RTC selection is pending")?;
        let correlation_id = request.id;
        let (browser, artifact) = match request.action {
            Action::PreparedParameter { mut request, token } => {
                if self.control.profile != rtc_bridge::Profile::Full {
                    return Err("Prepared artifacts require full profile".into());
                }
                if self.pending.is_some() {
                    return Err("RTC request is pending".into());
                }
                self.validate_identity(&request, selected)?;
                self.require_mutation()?;
                let RtcCommand::Parameter { graph, .. } = &request.command else {
                    return Err("Prepared artifact requires parameter".into());
                };
                self.require_graph(graph)?;
                let node = exact_node(&self.graph, |node| node.name == *graph)?;
                let serial = node
                    .object_serial
                    .ok_or("Current graph serial is unavailable")?;
                let registry = Arc::clone(
                    self.control
                        .registry
                        .as_ref()
                        .ok_or("Prepared artifact service unavailable")?,
                );
                let operation = OperationPermit::reserve(Arc::clone(&self.control.busy))?;
                let fence = pipewireao_gui::simulator_settings::SessionFence {
                    generation: self.generation,
                    session_id: selected.record.session_id.clone(),
                };
                let (command, artifact) =
                    registry.resolve(token, &fence, serial, &request.command)?;
                request.command = command;
                self.submit(correlation_id, request, Some(artifact), Some(operation))?;
                registry.consume(token);
                return Ok(());
            }
            Action::Loop {
                request: browser,
                loop_id,
                graph_serial,
                intent,
            } => {
                if self.control.profile != rtc_bridge::Profile::Full {
                    return Err("Loop intent requires full profile".into());
                }
                if self.pending.is_some() {
                    return Err("RTC request is pending".into());
                }
                self.validate_identity(&browser, selected)?;
                self.require_mutation()?;
                let operation = OperationPermit::reserve(Arc::clone(&self.control.busy))?;
                let binding = self
                    .control
                    .document
                    .session()
                    .and_then(|session| {
                        session
                            .correction_loops
                            .iter()
                            .find(|binding| binding.id == loop_id)
                    })
                    .ok_or("Correction loop is not configured")?;
                self.require_graph(&binding.graph)?;
                let node = exact_node(&self.graph, |node| node.name == binding.graph)?;
                if node.object_serial != Some(graph_serial)
                    || graph_identity(&self.graph, &binding.graph)
                        .as_ref()
                        .is_none_or(|identity| {
                            self.loop_graphs.get(&binding.graph) != Some(identity)
                        })
                    || node.property_error.is_some()
                {
                    return Err("Loop graph changed; refresh owner observations before selecting the action again".into());
                }
                let snapshot = self.update_loops(self.model.snapshot());
                let mut candidate = self.loops.clone();
                let command =
                    candidate.resolve_loop_intent(&loop_id, &intent, &snapshot, host_clock_ns())?;
                if command != browser.command {
                    return Err(
                        "Recovery proof or loop command changed; inspect the current state".into(),
                    );
                }
                self.submit(correlation_id, browser, None, Some(operation))?;
                self.loops = candidate;
                return Ok(());
            }
            Action::Enable(enable) => {
                self.enabled = enable;
                self.response = Some(self.response(request.id, Event::Enabled(enable)));
                return Ok(());
            }
            Action::Command(browser) => {
                if self.pending.is_some() {
                    return Err("RTC request is pending".into());
                }
                self.validate_identity(&browser, selected)?;
                self.validate_command(&browser.command)?;
                (browser, None)
            }
            Action::DmOffset {
                mut request,
                view_id,
                source,
                values,
            } => {
                if self.pending.is_some() {
                    return Err("RTC request is pending".into());
                }
                self.validate_identity(&request, selected)?;
                self.require_mutation()?;
                let binding = self.dm_binding(&request.command, &view_id, source, &values)?;
                // Admission precedes both staging and native submission. Its lifetime
                // transfers to the native worker, including detached/retiring work.
                let operation = OperationPermit::reserve(Arc::clone(&self.control.busy))?;
                let artifact = stage_parameter_values(&binding, &values)?;
                if let RtcCommand::Parameter { path, .. } = &mut request.command {
                    *path = artifact.path().to_string_lossy().into_owned();
                }
                return self.submit(correlation_id, request, Some(artifact), Some(operation));
            }
        };
        // Initial Status must complete attachment even if another GUI is reading.
        // Every later read and all mutations retain immediate busy rejection.
        let initial_status = self.last_native_id == 0
            && !self.model.snapshot().fresh_status
            && matches!(browser.command, RtcCommand::Status);
        let operation = if initial_status {
            None
        } else {
            Some(OperationPermit::reserve(Arc::clone(&self.control.busy))?)
        };
        // Keep borrow above limited to identity/readiness validation.
        let _ = adapter;
        self.submit(request.id, browser, artifact, operation)
    }

    fn submit(
        &mut self,
        id: u64,
        browser: RtcRequest,
        artifact: Option<Arc<crate::artifact_loader::StagedFile>>,
        operation: Option<OperationPermit>,
    ) -> Result<(), String> {
        let counter = native_counter(&browser.id, self.generation)?;
        let properties_graph = match &browser.command {
            RtcCommand::Properties { graph } => {
                graph_identity(&self.graph, graph).map(|identity| (graph.clone(), identity))
            }
            _ => None,
        };
        let mut native = self.model.request(browser.command)?;
        native.session_id = self
            .selected
            .as_ref()
            .map(|selected| selected.record.session_id.clone());
        let adapter = self.adapter.as_ref().ok_or("RTC transport is retired")?;
        let submitted = match operation {
            Some(operation) => adapter.submit_guarded(native.clone(), artifact, Some(operation)),
            None if artifact.is_none() => {
                adapter.submit_initial_status(native.clone(), Arc::clone(&self.control.busy))
            }
            None => Err("RTC artifacts require immediate operation admission".into()),
        };
        if let Err(detail) = submitted {
            self.model.apply(RtcEvent::NotSent {
                generation: self.generation,
                id: native.id,
                detail: detail.clone(),
            });
            self.retire();
            return Err(detail);
        }
        self.last_native_id = counter;
        self.pending = Some(PendingRequest {
            id,
            browser_id: browser.id,
            native_id: native.id,
            properties_graph,
        });
        Ok(())
    }

    fn loop_snapshot(&self, mut snapshot: RtcSnapshot) -> RtcSnapshot {
        snapshot
            .properties
            .retain(|graph, _| self.loop_graphs.contains_key(graph));
        if matches!(&snapshot.last, Some(RtcLastOutcome::Accepted {
            result: RtcResult::Properties { graph, .. }, ..
        }) if !self.loop_graphs.contains_key(graph))
        {
            snapshot.last = None;
        }
        snapshot
    }

    fn loop_controls(&self, snapshot: &RtcSnapshot) -> Vec<rtc_bridge::LoopControl> {
        let mut controls =
            rtc_bridge::LoopControl::from_observations(&self.loops, snapshot, host_clock_ns());
        for (control, binding) in controls.iter_mut().zip(self.loops.bindings()) {
            if let Some(identity) = self.loop_graphs.get(&binding.graph) {
                for choice in &mut control.choices {
                    choice.graph_serial = identity.object_serial;
                }
            }
        }
        controls
    }

    fn update_loops(&mut self, snapshot: RtcSnapshot) -> RtcSnapshot {
        let snapshot = self.loop_snapshot(snapshot);
        self.loops.update_session(&snapshot);
        self.loops.configure(
            self.control
                .document
                .session()
                .map_or(&[], |session| session.correction_loops.as_slice()),
            self.selected.is_some() && self.graph.connection_status == ConnectionStatus::Connected,
            false,
        );
        self.loops.update_recovery(&snapshot, host_clock_ns());
        if let Some(registry) = &self.control.registry {
            if let Some(selected) = &self.selected
                && snapshot.fresh_status
            {
                let graphs = self
                    .loop_graphs
                    .iter()
                    .filter_map(|(name, identity)| {
                        identity.object_serial.map(|serial| (name.clone(), serial))
                    })
                    .collect();
                if registry
                    .update(self.generation, selected, &self.control.document, &graphs)
                    .is_ok()
                    && let Some((fence, capability)) = registry.capability(self.generation)
                    && self.last_context.as_ref() != Some(&capability)
                {
                    self.last_context = Some(capability.clone());
                    self.context_response =
                        Some(self.response(0, Event::ManagementContext { fence, capability }));
                }
            } else {
                registry.retire(self.generation);
            }
        }
        snapshot
    }

    fn validate_identity(
        &self,
        request: &RtcRequest,
        selected: &RtcSelectedSession,
    ) -> Result<(), String> {
        if request.generation != self.generation
            || native_counter(&request.id, self.generation)? <= self.last_native_id
        {
            return Err("Stale RTC request identity".into());
        }
        let initial_status = matches!(request.command, RtcCommand::Status)
            && self.model.snapshot().session_id.is_none()
            && request.session_id.is_none();
        if !initial_status && request.session_id.as_deref() != Some(&selected.record.session_id) {
            return Err("RTC request session differs from the verified native session".into());
        }
        Ok(())
    }

    fn require_graph(&self, graph: &str) -> Result<(), String> {
        if self
            .control
            .document
            .session()
            .is_none_or(|session| !session.graphs.iter().any(|name| name == graph))
        {
            return Err("RTC graph is not configured".into());
        }
        Ok(())
    }

    fn require_mutation(&self) -> Result<(), String> {
        if !self.enabled {
            return Err("RTC controls are read-only; explicit opt-in is required".into());
        }
        if !self.model.snapshot().fresh_status {
            return Err("Fresh RTC Status is required".into());
        }
        if self.graph.connection_status != ConnectionStatus::Connected {
            return Err("Native graph observation is unavailable".into());
        }
        Ok(())
    }

    fn validate_command(&self, command: &RtcCommand) -> Result<(), String> {
        match command {
            command if rtc_bridge::lifecycle(command) => {
                if self.control.profile != rtc_bridge::Profile::Full {
                    return Err("Lifecycle requires the full RTC profile".into());
                }
                self.require_mutation()?;
                let snapshot = self.model.snapshot();
                match command {
                    RtcCommand::SessionStart | RtcCommand::Reset
                        if snapshot.state != Some(RtcState::Ready) =>
                    {
                        return Err("RTC must be Ready".into());
                    }
                    RtcCommand::SessionStop if snapshot.state != Some(RtcState::Running) => {
                        return Err("RTC must be Running".into());
                    }
                    RtcCommand::StartGroup { group } | RtcCommand::StopGroup { group }
                        if !snapshot
                            .groups
                            .as_ref()
                            .is_some_and(|groups| groups.contains_key(group)) =>
                    {
                        return Err("Fresh advertised execution group is required".into());
                    }
                    _ => {}
                }
                Ok(())
            }
            RtcCommand::Status | RtcCommand::Groups => Ok(()),
            RtcCommand::Properties { graph }
            | RtcCommand::PropertyGeneration { graph, .. }
            | RtcCommand::ParameterGeneration { graph, .. } => self.require_graph(graph),
            RtcCommand::PropertiesSet { graph, values } => {
                self.require_graph(graph)?;
                self.require_mutation()?;
                if self.control.profile == rtc_bridge::Profile::Full
                    && values.keys().any(|name| {
                        name.starts_with("pipewireao-recovery:")
                            || self.control.document.session().is_some_and(|session| {
                                session.correction_loops.iter().any(|binding| {
                                    binding.graph == *graph && binding.property == *name
                                })
                            })
                    })
                {
                    return Err("Configured loop controls require a proof-bound loop intent".into());
                }
                if values.is_empty() || values.len() > 1024 {
                    return Err("Invalid scalar transaction extent".into());
                }
                let node = exact_node(&self.graph, |node| node.name == *graph)?;
                if node.object_serial.is_none() || node.property_error.is_some() {
                    return Err("Native scalar metadata is unavailable".into());
                }
                let infos = node
                    .prop_info
                    .iter()
                    .map(|(_, bytes)| crate::native_property::parse_prop_info(bytes))
                    .collect::<Result<Vec<_>, _>>()?;
                let snapshot = self.model.snapshot();
                let observed = snapshot
                    .properties
                    .get(graph)
                    .ok_or("Fresh owner Properties are required")?;
                for (name, scalar) in values {
                    let mut matches = infos.iter().filter(|info| {
                        info.key == PropertyKey::Name(name.clone()) && info.name == *name
                    });
                    let info = matches
                        .next()
                        .ok_or("Scalar is not advertised by the exact native node")?;
                    if matches.next().is_some() {
                        return Err("Ambiguous native scalar advertisement".into());
                    }
                    validate_rtc_scalar(
                        info,
                        observed
                            .get(name)
                            .ok_or("Owner scalar observation is absent")?,
                        scalar,
                    )?;
                }
                Ok(())
            }
            _ => Err("RTC command is outside browser controls".into()),
        }
    }

    fn dm_binding(
        &self,
        command: &RtcCommand,
        view_id: &str,
        source: NodeIdentity,
        values: &[f32],
    ) -> Result<ParameterBinding, String> {
        let document = self
            .resolved
            .as_ref()
            .ok_or("Verified instrument definition is unavailable")?;
        let view = document
            .views()
            .iter()
            .find_map(|view| match view {
                OperatorViewSpec::DeformableMirrorActuatorMap(view)
                    if view.id == view_id && view.instrument.is_some() =>
                {
                    Some(view)
                }
                _ => None,
            })
            .ok_or("Configured instrument DM view is unavailable")?;
        let control = view
            .native_shape_control
            .as_ref()
            .ok_or("DM shape control is unavailable")?;
        let binding = &control.parameter;
        self.require_graph(&binding.graph)?;
        let RtcCommand::Parameter {
            graph,
            parameter,
            element_type,
            dimensions,
            schema,
            path,
        } = command
        else {
            return Err("DM offset requires a parameter command".into());
        };
        if graph != &binding.graph
            || parameter != &binding.parameter
            || element_type != "F32_LE"
            || dimensions != &binding.shape
            || schema != &binding.schema
            || !path.is_empty()
            || values.len() > rtc_bridge::MAX_VALUES
            || values.len() != binding.extent()?.element_count()
            || values.iter().any(|v| !v.is_finite())
        {
            return Err("DM offset differs from its verified configured parameter".into());
        }
        let offset = view
            .native_engineering_offset
            .as_ref()
            .ok_or("DM engineering-offset source is unavailable")?;
        let node = exact_node(&self.graph, |node| {
            node.name == offset.source.node_name && node.media_name == offset.source.media_name
        })?;
        if source.object_id != u64::from(node.id)
            || source.object_serial.is_none()
            || source.object_serial != node.object_serial
            || node.device_api != "pipewireao.queue"
            || node.queue_id.is_empty()
            || !node.media_class.ends_with("/Source")
        {
            return Err("DM source differs from the current native queue identity".into());
        }
        Ok(binding.clone())
    }
}

fn native_counter(id: &str, generation: u64) -> Result<u64, String> {
    id.strip_prefix(&format!("gui-{generation}-"))
        .and_then(|id| id.parse::<u64>().ok())
        .filter(|id| *id > 0)
        .ok_or_else(|| "Invalid RTC model request identity".into())
}

fn exact_node(
    graph: &GraphSnapshot,
    predicate: impl Fn(&NodeSnapshot) -> bool,
) -> Result<&NodeSnapshot, String> {
    let mut nodes = graph.nodes.iter().filter(|node| predicate(node));
    let node = nodes
        .next()
        .ok_or("Configured native node is unavailable")?;
    if nodes.next().is_some() {
        return Err("Configured native node is ambiguous".into());
    }
    Ok(node)
}

fn graph_identity(graph: &GraphSnapshot, name: &str) -> Option<NodeIdentity> {
    if graph.connection_status != ConnectionStatus::Connected {
        return None;
    }
    let node = exact_node(graph, |node| node.name == name).ok()?;
    let serial = node.object_serial?;
    Some(NodeIdentity::with_object_serial(
        ConnectionGeneration(graph.generation),
        u64::from(node.id),
        Some(serial),
    ))
}

fn external_event(mut event: RtcEvent, id: &str) -> RtcEvent {
    match &mut event {
        RtcEvent::Reply { reply, .. } => reply.id = id.into(),
        RtcEvent::Unknown { id: request, .. } | RtcEvent::NotSent { id: request, .. } => {
            *request = id.into()
        }
        RtcEvent::ConnectionLost { .. } => (),
    }
    event
}

fn limits() -> ConfigLimits {
    ConfigLimits {
        max_views: NonZeroUsize::new(64).unwrap(),
        max_identifier_bytes: NonZeroUsize::new(96).unwrap(),
        max_title_bytes: NonZeroUsize::new(160).unwrap(),
    }
}

#[cfg(test)]
#[path = "rtc/tests.rs"]
mod tests;

/// Same host epoch as owner recovery evidence; remote clocks never authorize it.
fn host_clock_ns() -> Option<u64> {
    use nix::time::{ClockId, clock_gettime};
    let now = clock_gettime(ClockId::CLOCK_MONOTONIC).ok()?;
    u64::try_from(now.tv_sec())
        .ok()?
        .checked_mul(1_000_000_000)?
        .checked_add(u64::try_from(now.tv_nsec()).ok()?)
}

impl Drop for Attachment {
    fn drop(&mut self) {
        if let Some(registry) = &self.control.registry {
            registry.retire(self.generation);
        }
    }
}
