use super::{
    assembly::{self, Assembler},
    events,
    projection::{self, Registry, SampleChunk},
};
use crate::{
    bridge_pod::{self, Value},
    bridge_properties,
    bridge_protocol::{self, Header, Kind},
    browser_transport::Inbox,
    client::*,
};
use js_sys::{Array, ArrayBuffer, Uint8Array};
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
    sync::Arc,
};
use wasm_bindgen::{JsCast, closure::Closure};
use web_sys::{BinaryType, CloseEvent, Event, MessageEvent, WebSocket};

const OUTBOX_BYTES: u32 = 64 * 1024;
const SAMPLE_REQUEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);
const SOCKET_FAILED: &str = "Bridge WebSocket failed";

struct Socket {
    ws: WebSocket,
    inbox: Rc<RefCell<Inbox>>,
    _message: Closure<dyn FnMut(MessageEvent)>,
    _error: Closure<dyn FnMut(Event)>,
    _close: Closure<dyn FnMut(CloseEvent)>,
    session: projection::Session,
    registry: Option<Registry>,
    request_id: u64,
}
impl Socket {
    fn open(
        url: &str,
        token: &str,
        full_profile: bool,
        notifier: Rc<dyn Fn()>,
    ) -> Result<Self, String> {
        let protocols = Array::new();
        protocols.push(
            &if full_profile {
                crate::engineering::FULL_PROTOCOL
            } else {
                "pipewireao-bridge.v5"
            }
            .into(),
        );
        if !token.is_empty() {
            protocols.push(&format!("token.{token}").into());
        }
        let ws = WebSocket::new_with_str_sequence(url, &protocols)
            .map_err(|_| "could not open bridge WebSocket")?;
        ws.set_binary_type(BinaryType::Arraybuffer);
        let inbox = Rc::new(RefCell::new(events::inbox(full_profile)));
        let message_inbox = Rc::clone(&inbox);
        let message_ws = ws.clone();
        let message_notify = Rc::clone(&notifier);
        let message = Closure::wrap(Box::new(move |event: MessageEvent| {
            let mut inbox = message_inbox.borrow_mut();
            if inbox.failure.is_some() {
                return;
            }
            let result = (|| {
                let data = event
                    .data()
                    .dyn_into::<ArrayBuffer>()
                    .map_err(|_| "bridge sent non-binary data".to_owned())?;
                let bytes = Uint8Array::new(&data);
                let len = bytes.length() as usize;
                inbox.push(event.time_stamp() / 1000.0, len, || bytes.to_vec())
            })();
            if let Err(error) = result {
                inbox.fail(error);
                let _ = message_ws.close();
            }
            drop(inbox);
            message_notify();
        }) as Box<dyn FnMut(MessageEvent)>);
        ws.set_onmessage(Some(message.as_ref().unchecked_ref()));
        let error_inbox = Rc::clone(&inbox);
        let error_notify = Rc::clone(&notifier);
        let error = Closure::new(move |_: Event| {
            error_inbox.borrow_mut().fail(SOCKET_FAILED.into());
            error_notify();
        });
        let close_inbox = Rc::clone(&inbox);
        let close = Closure::new(move |event: CloseEvent| {
            let reason: String = event
                .reason()
                .chars()
                .take(123)
                .filter(|c| !c.is_control())
                .collect();
            let mut diagnostic = format!("Bridge WebSocket closed (code {})", event.code());
            if !reason.trim().is_empty() {
                diagnostic.push_str(": ");
                diagnostic.push_str(reason.trim());
            }
            let mut inbox = close_inbox.borrow_mut();
            // The browser can dispatch both events for the same failure.
            // Preserve a local admission error, but replace the generic socket error.
            if inbox.failure.as_deref() == Some(SOCKET_FAILED) {
                inbox.failure = None;
            }
            inbox.fail(diagnostic);
            drop(inbox);
            notifier();
        });
        ws.set_onerror(Some(error.as_ref().unchecked_ref()));
        ws.set_onclose(Some(close.as_ref().unchecked_ref()));
        Ok(Self {
            ws,
            inbox,
            _message: message,
            _error: error,
            _close: close,
            session: projection::Session {
                generation: None,
                full_profile,
            },
            registry: None,
            request_id: 0,
        })
    }
    fn send(&mut self, kind: Kind, value: Value, request: Option<u64>) -> Result<u64, String> {
        let generation = self
            .session
            .generation
            .ok_or("bridge Hello has not arrived")?;
        if self.ws.ready_state() != WebSocket::OPEN || self.ws.buffered_amount() > OUTBOX_BYTES {
            return Err("bridge send queue is unavailable or full".into());
        }
        let request = match request {
            Some(id) => id,
            None => {
                self.request_id = self
                    .request_id
                    .checked_add(1)
                    .ok_or("bridge request ID exhausted")?;
                self.request_id
            }
        };
        let payload = bridge_pod::encode(&value)?;
        let bytes = bridge_protocol::encode(
            Header {
                kind,
                request_id: request,
                generation,
            },
            &payload,
            16 * 1024,
        )?;
        if self.ws.buffered_amount() as usize + bytes.len() > OUTBOX_BYTES as usize {
            return Err("bridge send queue limit exceeded".into());
        }
        self.ws
            .send_with_u8_array(&bytes)
            .map_err(|_| "bridge send failed")?;
        Ok(request)
    }
    fn update_registry(
        &mut self,
        value: &Value,
        local: ConnectionGeneration,
    ) -> Result<bool, String> {
        let registry = projection::registry(value, local)?;
        if let Some(old) = &self.registry {
            if registry.revision < old.revision {
                return Err("Registry revision regressed".into());
            }
            if registry.revision == old.revision {
                return Ok(false);
            }
        }
        if registry.graph.connection_status == ConnectionStatus::Disconnected {
            return Err(registry
                .graph
                .diagnostic
                .clone()
                .unwrap_or_else(|| "native observer disconnected".into()));
        }
        self.registry = Some(registry);
        Ok(true)
    }
}
impl Drop for Socket {
    fn drop(&mut self) {
        self.ws.set_onmessage(None);
        self.ws.set_onclose(None);
        self.ws.set_onerror(None);
        let _ = self.ws.close();
    }
}

#[derive(Clone, Copy)]
struct PendingReply {
    request: u64,
    deadline: web_time::Instant,
}

/// One verification budget spans socket opening, source discovery and Subscribe.
#[derive(Clone, Copy)]
enum Subscription {
    AwaitingRegistry { deadline: web_time::Instant },
    AwaitingReply(PendingReply),
    Acknowledged,
}

impl Subscription {
    fn request_sent(self) -> bool {
        !matches!(self, Self::AwaitingRegistry { .. })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Replay {
    Acquired,
    Legacy,
}

struct Stream {
    socket: Socket,
    source: NodeIdentity,
    kind: ObservationKind,
    observations: BTreeSet<ObservationId>,
    port: Option<PortObservation>,
    selection: NdArraySelection,
    subscription: Subscription,
    rate_request: Option<PendingReply>,
    assembler: Assembler,
    // Keep demand distinct from the negotiated legacy fallback (possibly None).
    wants_history: bool,
    history: Option<Replay>,
    prefix: Option<(u64, Vec<u8>)>,
    retry_delay: std::time::Duration,
}

impl Stream {
    /// Rate updates may follow Subscribe before its acknowledgement arrives.
    /// The earlier subscription deadline always takes priority in that case.
    fn pending_timeout(&self) -> Option<(web_time::Instant, &'static str)> {
        match self.subscription {
            Subscription::AwaitingRegistry { deadline } => Some((
                deadline,
                "sample socket did not freshly verify the selected source",
            )),
            Subscription::AwaitingReply(reply) => Some((
                reply.deadline,
                "sample socket timed out waiting for Subscribe acknowledgement",
            )),
            Subscription::Acknowledged => self.rate_request.map(|reply| {
                (
                    reply.deadline,
                    "sample socket timed out waiting for a rate update acknowledgement",
                )
            }),
        }
    }
}

struct ControlCache {
    source: NodeIdentity,
    info_revision: Option<u64>,
    props_revision: Option<u64>,
    info: Vec<PropInfoSnapshot>,
    props: Vec<(u32, Vec<u8>)>,
    diagnostic: Option<String>,
    projection: super::controls::Controls,
}
#[derive(Clone, Copy)]
struct ParameterRequest {
    source: NodeIdentity,
    parameter: u32,
    revision: u64,
}

/// A manually connected, read-only bridge client. Dropping it closes every socket.
pub struct BrowserAdapter {
    base_url: String,
    attachment: Option<String>,
    token: String,
    generation: ConnectionGeneration,
    update_period: std::time::Duration,
    notifier: Rc<dyn Fn()>,
    events: Option<Socket>,
    streams: Vec<Stream>,
    recoveries: Vec<super::recovery::Recovery>,
    groups: super::groups::ObservationGroups,
    freshness: super::freshness::Freshness,
    retired_observations: BTreeSet<ObservationId>,
    selected: Option<NodeIdentity>,
    controls: BTreeMap<NodeIdentity, ControlCache>,
    rtc_graphs: Vec<String>,
    rtc_controls_enabled: bool,
    parameter_requests: BTreeMap<u64, ParameterRequest>,
    parameter_attempts: BTreeMap<(NodeIdentity, u32), u64>,
    parameter_cursor: Option<(u32, NodeIdentity)>,
    graph_revision: u64,
    sample_revision: u64,
    pending: Vec<AdapterEvent>,
    full_profile: bool,
    engineering_available: bool,
    engineering: events::Engineering,
}
impl BrowserAdapter {
    /// Sample sockets wake the GUI on arrival. Pending requests and retries also need a timer.
    pub fn next_poll_delay(&self) -> Option<std::time::Duration> {
        if !self.pending.is_empty() {
            return Some(std::time::Duration::ZERO);
        }
        let now = web_time::Instant::now();
        self.recoveries
            .iter()
            .map(|retry| retry.next_attempt.saturating_duration_since(now))
            .chain(
                self.streams
                    .iter()
                    .filter_map(Stream::pending_timeout)
                    .map(|(deadline, _)| deadline.saturating_duration_since(now)),
            )
            .min()
    }

    pub fn connect(
        base_url: &str,
        token: &str,
        generation: ConnectionGeneration,
        update_period: std::time::Duration,
        notifier: impl Fn() + 'static,
    ) -> Result<Self, String> {
        Self::connect_with_profile(base_url, token, generation, update_period, false, notifier)
    }
    /// Full observation support remains separately enabled from engineering writes.
    pub fn connect_with_profile(
        base_url: &str,
        token: &str,
        generation: ConnectionGeneration,
        update_period: std::time::Duration,
        full_profile: bool,
        notifier: impl Fn() + 'static,
    ) -> Result<Self, String> {
        Self::connect_selected(
            base_url,
            token,
            generation,
            update_period,
            full_profile,
            None,
            notifier,
        )
    }
    /// Opaque discovery selection; this is never a native path or verification proof.
    pub fn connect_selected(
        base_url: &str,
        token: &str,
        generation: ConnectionGeneration,
        update_period: std::time::Duration,
        full_profile: bool,
        attachment: Option<&str>,
        notifier: impl Fn() + 'static,
    ) -> Result<Self, String> {
        if attachment.is_some_and(|id| {
            id.len() != 48
                || !id
                    .bytes()
                    .all(|value| value.is_ascii_digit() || (b'a'..=b'f').contains(&value))
        }) {
            return Err("Invalid opaque session attachment".into());
        }
        if !token.is_empty() && (token.len() != 64 || !token.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            return Err("bridge token must be 64 hexadecimal characters".into());
        }
        let update_period_millis = update_period.as_millis();
        if !(20..=10000).contains(&update_period_millis) {
            return Err("browser observation period must be between 20 and 10000 ms".into());
        }
        let base_url = socket_base(base_url)?;
        let notifier: Rc<dyn Fn()> = Rc::new(notifier);
        let suffix = attachment.map_or_else(String::new, |id| format!("?attachment={id}"));
        let events = Socket::open(
            &format!("{base_url}/events{suffix}"),
            token,
            full_profile,
            Rc::clone(&notifier),
        )?;
        Ok(Self {
            base_url,
            attachment: attachment.map(str::to_owned),
            token: token.into(),
            generation,
            update_period,
            notifier,
            events: Some(events),
            streams: Vec::new(),
            recoveries: Vec::new(),
            groups: super::groups::ObservationGroups::default(),
            freshness: Default::default(),
            retired_observations: BTreeSet::new(),
            selected: None,
            controls: BTreeMap::new(),
            rtc_graphs: Vec::new(),
            rtc_controls_enabled: false,
            parameter_requests: BTreeMap::new(),
            parameter_attempts: BTreeMap::new(),
            parameter_cursor: None,
            graph_revision: 0,
            sample_revision: 0,
            pending: Vec::new(),
            full_profile,
            engineering_available: full_profile,
            engineering: events::Engineering::default(),
        })
    }
    /// Apply host-advertised engineering availability to this new connection.
    pub fn set_engineering_available(&mut self, allowed: bool) {
        self.engineering_available = self.full_profile && allowed;
    }

    /// Request a separate direct-engineering opt-in. Only its acknowledgement
    /// changes writable presentation; connection and observation never enable it.
    pub fn set_engineering_access(&mut self, enabled: bool) -> Result<(), String> {
        self.submit_engineering(crate::engineering::Request::Enable(enabled))
    }
    pub fn engineering_enabled(&self) -> bool {
        self.engineering.enabled
    }
    /// A pending Enable(true) remains requested until acknowledgement or rejection.
    pub fn engineering_access_requested(&self) -> bool {
        super::engineering_access_requested(
            self.engineering.enabled,
            self.engineering
                .pending
                .as_ref()
                .map(|(_, request)| request),
        )
    }
    fn submit_engineering(&mut self, request: crate::engineering::Request) -> Result<(), String> {
        if !self.engineering_available || self.engineering.pending.is_some() {
            return Err("Engineering profile is unavailable or busy".into());
        }
        let value = bridge_pod::decode(&crate::engineering::encode_request(&request)?)?;
        let id = self.events.as_mut().ok_or("Bridge disconnected")?.send(
            Kind::Engineering,
            value,
            None,
        )?;
        self.engineering.pending = Some((id, request));
        Ok(())
    }
    fn reconcile_controls(&mut self) -> Result<(), String> {
        let Some(registry) = self
            .events
            .as_ref()
            .and_then(|socket| socket.registry.as_ref())
        else {
            return Ok(());
        };
        let mut sources = super::controls::sources(
            &registry.graph.nodes,
            self.generation,
            self.selected,
            &self.rtc_graphs,
        )?;
        if self.full_profile {
            // Native enumerates advertised controls eagerly. Full browser parity
            // retains owned metadata for the same bounded registry (128 nodes).
            sources
                .all
                .extend(registry.revisions.iter().filter_map(|(source, (info, _))| {
                    (*info > 0 && source.object_serial.is_some()).then_some(*source)
                }));
            if sources.all.len() > 128 {
                return Err("Full engineering metadata source limit exceeded".into());
            }
        }
        self.controls
            .retain(|source, _| sources.all.contains(source));
        self.parameter_attempts
            .retain(|(source, _), _| sources.all.contains(source));
        for source in sources.all {
            let cache = self.controls.entry(source).or_insert_with(|| ControlCache {
                source,
                info_revision: None,
                props_revision: None,
                info: Vec::new(),
                props: Vec::new(),
                diagnostic: None,
                projection: super::controls::Controls::default(),
            });
            cache.projection.set_enabled(
                self.engineering.enabled
                    || (self.rtc_controls_enabled && sources.rtc.contains(&source)),
            )?;
        }
        Ok(())
    }

    /// Retain already received results for the final poll, discarding samples.
    pub fn disconnect(&mut self) {
        if self.events.is_some() {
            let _ = self.receive_events();
            self.fail_primary("bridge disconnected by operator".into());
        }
    }
    fn current(&self, source: NodeIdentity) -> Result<&Registry, String> {
        if source.connection_generation != self.generation {
            return Err("stale local connection generation".into());
        }
        let registry = self
            .events
            .as_ref()
            .and_then(|s| s.registry.as_ref())
            .ok_or("fresh bridge Registry is unavailable")?;
        if !registry.contains(source) {
            return Err("source identity is absent or stale".into());
        }
        Ok(registry)
    }
    fn fail_primary(&mut self, diagnostic: String) {
        if self.events.take().is_none() {
            return;
        }
        self.engineering.enabled = false;
        self.engineering.pending = None;
        self.streams.clear();
        self.recoveries.clear();
        self.groups = super::groups::ObservationGroups::default();
        self.freshness = Default::default();
        self.controls.clear();
        self.selected = None;
        self.parameter_requests.clear();
        self.parameter_attempts.clear();
        events::retire(&mut self.pending, self.generation, diagnostic);
    }
    fn configure_groups(&mut self) {
        self.freshness.retain(
            &self
                .streams
                .iter()
                .map(|s| (s.source, s.port.as_ref()))
                .collect::<Vec<_>>(),
        );
        let active = self
            .streams
            .iter()
            .filter(|s| s.selection.is_raw())
            .map(|s| (s.source, s.kind, &s.observations))
            .collect::<Vec<_>>();
        self.groups
            .configure(&active, self.generation, &mut self.pending);
    }
    fn invalidate(&mut self, index: usize, diagnostic: String) {
        let stream = self.streams.remove(index);
        for observation in &stream.observations {
            self.retired_observations.insert(observation.clone());
        }
        self.pending.retain(|event| match event {
            AdapterEvent::Sample { sample, .. } => {
                !stream.selection.is_raw()
                    || sample.source() != stream.source
                    || sample.kind() != stream.kind
            }
            AdapterEvent::SelectedSample {
                selection, frame, ..
            } => frame.source != stream.source || *selection != stream.selection,
            _ => true,
        });
        if stream.selection.is_raw() {
            self.groups
                .invalidate_source(stream.source, self.generation, &mut self.pending);
        }
        self.configure_groups();
        self.pending
            .push(AdapterEvent::ObservationSelectionInvalidated {
                generation: self.generation,
                source: stream.source,
                kind: stream.kind,
                selection: stream.selection,
                diagnostic: Some(diagnostic),
            });
        let mut retry = super::recovery::Recovery::new(
            stream.source,
            stream.kind,
            stream.observations,
            stream.port,
            web_time::Instant::now(),
            stream.retry_delay,
        );
        retry.selection = stream.selection;
        self.recoveries.push(retry);
    }
    fn publish_graph(&mut self) -> Result<(), String> {
        let Some(registry) = self.events.as_ref().and_then(|s| s.registry.as_ref()) else {
            return Ok(());
        };
        let mut graph = registry.graph.clone();
        if let Some(diagnostic) = &self.engineering.diagnostic {
            graph.diagnostic = Some(diagnostic.clone());
        }
        for cache in self.controls.values() {
            let revisions = registry.revisions.get(&cache.source);
            if let Some(node) = graph
                .nodes
                .iter_mut()
                .find(|n| n.identity == Some(cache.source))
            {
                let mut diagnostic = cache.diagnostic.clone();
                let info_current =
                    revisions.is_some_and(|(info, _)| cache.info_revision == Some(*info));
                let props_current =
                    revisions.is_some_and(|(_, props)| cache.props_revision == Some(*props));
                if props_current && cache.props_revision.is_some_and(|revision| revision > 0) {
                    match bridge_properties::parse_props_params(&cache.props) {
                        Ok(values) => node.props_params = Some(Arc::new(values)),
                        Err(error) => diagnostic = Some(error),
                    }
                }
                if info_current && !cache.info.is_empty() {
                    node.has_controls = true;
                    let props = if props_current {
                        let mut values = BTreeMap::new();
                        let parsed = cache.props.iter().try_for_each(|(_, bytes)| {
                            for (key, value) in bridge_properties::parse_props(bytes, &cache.info)?
                            {
                                if values.insert(key, value).is_some() {
                                    return Err("duplicate Props control key".into());
                                }
                            }
                            Ok::<(), String>(())
                        });
                        match parsed {
                            Ok(()) => Some(PropsObservation {
                                revision: cache.props_revision.unwrap_or(0),
                                kind: PropsObservationKind::CompleteSnapshot,
                                values,
                            }),
                            Err(error) => {
                                diagnostic = Some(error);
                                None
                            }
                        }
                    } else {
                        None
                    };
                    let (prop_info_revision, properties) = cache.projection.project(&cache.info);
                    graph.controls.push(SourceControlObservation {
                        source: cache.source,
                        prop_info_revision,
                        properties,
                        props,
                        diagnostic,
                    });
                } else if let Some(error) = diagnostic {
                    graph.diagnostic = Some(error)
                }
            }
        }
        self.graph_revision = self
            .graph_revision
            .checked_add(1)
            .ok_or("local graph revision exhausted")?;
        self.pending
            .retain(|event| !matches!(event, AdapterEvent::Graph { .. }));
        self.pending.push(AdapterEvent::Graph {
            generation: self.generation,
            revision: self.graph_revision,
            snapshot: graph,
        });
        Ok(())
    }
    fn receive_events(&mut self) -> Result<(), String> {
        let socket = self.events.as_ref().ok_or("bridge is disconnected")?;
        let frames = events::frames(&mut socket.inbox.borrow_mut());
        for bytes in frames {
            let bytes = bytes?;
            let message = self
                .events
                .as_mut()
                .ok_or("bridge is disconnected")?
                .session
                .receive(&bytes)?;
            let header = message.header;
            if header.kind == Kind::Hello {
                continue;
            }
            if header.kind == Kind::Profile {
                let Value::Bytes(bytes) = bridge_pod::decode(message.payload)? else {
                    return Err("Invalid profile payload".into());
                };
                let data = crate::profiling::Profile::decode(&bytes)?;
                self.pending
                    .retain(|event| !matches!(event, AdapterEvent::Profile { .. }));
                self.pending.push(AdapterEvent::Profile {
                    generation: self.generation,
                    data: data.into(),
                });
                continue;
            }
            if header.kind == Kind::Engineering {
                if self.engineering.receive(
                    self.generation,
                    header.request_id,
                    message.payload,
                    &mut self.pending,
                )? {
                    self.reconcile_controls()?;
                    self.publish_graph()?;
                }
                continue;
            }
            let value = bridge_pod::decode(message.payload)?;
            match header.kind {
                Kind::Registry => {
                    if self
                        .events
                        .as_mut()
                        .ok_or("bridge is disconnected")?
                        .update_registry(&value, self.generation)?
                    {
                        if self
                            .selected
                            .is_some_and(|source| self.current(source).is_err())
                        {
                            self.selected = None;
                        }
                        self.reconcile_controls()?;
                        self.publish_graph()?;
                    }
                }
                Kind::Parameters => self.receive_parameters(header.request_id, &value)?,
                Kind::Error => {
                    let reason = error_text(&value)?;
                    let Some(request) = self.parameter_requests.remove(&header.request_id) else {
                        return Err(reason);
                    };
                    if let Some(cache) = self.controls.get_mut(&request.source) {
                        cache.diagnostic = Some(reason);
                    }
                    self.publish_graph()?;
                    // A rejected read is not retried at the same revision.
                }
                _ => return Err("unexpected message on events socket".into()),
            }
        }
        Ok(())
    }
    fn refresh_parameters(&mut self) -> Result<(), String> {
        let mut reads = Vec::new();
        for parameter in [1, 2] {
            for (&source, cache) in &self.controls {
                let (info_revision, props_revision) = *self
                    .current(source)?
                    .revisions
                    .get(&source)
                    .ok_or("control source disappeared")?;
                let revision = if parameter == 1 {
                    info_revision
                } else {
                    props_revision
                };
                let cached = if parameter == 1 {
                    cache.info_revision
                } else {
                    cache.props_revision
                };
                if cached == Some(revision)
                    || self.parameter_attempts.get(&(source, parameter)) == Some(&revision)
                    || self
                        .parameter_requests
                        .values()
                        .any(|request| request.source == source && request.parameter == parameter)
                {
                    continue;
                }
                reads.push((parameter, source, revision));
            }
        }
        // Rotate remaining reads so a high-rate inspector cannot starve another
        // graph's Props. Native revisions and exact source identities remain untouched.
        if let Some(cursor) = self.parameter_cursor {
            let start = reads
                .iter()
                .position(|(parameter, source, _)| (*parameter, *source) > cursor)
                .unwrap_or(0);
            reads.rotate_left(start);
        }
        for (parameter, source, revision) in reads {
            // Includes replies to sources whose inspector or RTC declaration retired.
            if self.parameter_requests.len() >= 4 {
                break;
            }
            let serial = source
                .object_serial
                .ok_or("control source has no object serial")?;
            let request = self.events.as_mut().ok_or("bridge is disconnected")?.send(
                Kind::Parameters,
                Value::Struct(vec![
                    Value::Id(source.object_id as u32),
                    Value::Long(serial as i64),
                    Value::Id(parameter),
                ]),
                None,
            )?;
            self.parameter_attempts
                .insert((source, parameter), revision);
            self.parameter_requests.insert(
                request,
                ParameterRequest {
                    source,
                    parameter,
                    revision,
                },
            );
            self.parameter_cursor = Some((parameter, source));
        }
        Ok(())
    }
    fn receive_parameters(&mut self, request: u64, value: &Value) -> Result<(), String> {
        let expected = self
            .parameter_requests
            .remove(&request)
            .ok_or("unsolicited Parameters reply")?;
        let parameters = projection::parameters(value, self.generation)?;
        if parameters.source != expected.source || parameters.parameter != expected.parameter {
            return Err("Parameters reply identity mismatch".into());
        }
        let revision = if parameters.parameter == 1 {
            parameters.prop_info_revision
        } else {
            parameters.props_revision
        };
        if revision < expected.revision {
            return Err("Parameters reply revision regressed".into());
        }
        if !self.controls.contains_key(&parameters.source) {
            return Ok(());
        }
        let current = *self
            .current(parameters.source)?
            .revisions
            .get(&parameters.source)
            .ok_or("Parameters source disappeared")?;
        let current = if parameters.parameter == 1 {
            current.0
        } else {
            current.1
        };
        // A newer reply can precede the corresponding Registry. Wait for that
        // Registry and query its revision instead of assigning unverified data.
        if revision != current {
            return Ok(());
        }
        let cache = self
            .controls
            .get_mut(&parameters.source)
            .ok_or("missing control metadata cache")?;
        if parameters.parameter == 1 {
            let mut seen = BTreeSet::new();
            let mut properties = Vec::new();
            for (_, bytes) in parameters.records {
                let info = match bridge_properties::parse_prop_info(&bytes) {
                    Ok(info) => info,
                    Err(error) => {
                        cache.diagnostic = Some(error);
                        continue;
                    }
                };
                if !seen.insert(info.key.clone()) {
                    return Err("duplicate PropInfo key".into());
                }
                properties.push(info);
            }
            properties.sort_by(|a, b| a.name.cmp(&b.name));
            cache.info = properties;
            cache.info_revision = Some(revision);
            cache.projection.changed()?;
        } else {
            cache.props = parameters.records;
            cache.props_revision = Some(revision);
        }
        self.publish_graph()
    }
    fn request_stream(
        &mut self,
        observation: ObservationId,
        kind: ObservationKind,
        source: NodeIdentity,
        port: Option<PortObservation>,
        selection: NdArraySelection,
    ) -> Result<(), String> {
        selection.validate().map_err(|error| error.to_string())?;
        if kind != ObservationKind::NdArray && !selection.is_raw() {
            return Err("Classification selection requires ndarray observation".into());
        }
        self.current(source)?
            .verify_source_for(source, kind, self.full_profile)?;
        if self.streams.iter().any(|stream| {
            stream.observations.contains(&observation)
                && (stream.source != source
                    || stream.kind != kind
                    || stream.port != port
                    || stream.selection != selection)
        }) || self.recoveries.iter().any(|retry| {
            retry.observations.contains(&observation)
                && (retry.source != source
                    || retry.kind != kind
                    || retry.port != port
                    || retry.selection != selection)
        }) {
            return Err("Stop the existing observation before changing its route".into());
        }
        let all = self
            .streams
            .iter()
            .map(|stream| (stream.source, stream.kind, &stream.observations))
            .chain(
                self.recoveries
                    .iter()
                    .map(|retry| (retry.source, retry.kind, &retry.observations)),
            )
            .collect::<Vec<_>>();
        let retired =
            super::recovery::retired_without_waiting(&self.retired_observations, &self.recoveries);
        super::admission::check_budget(&observation, &all, &retired)?;
        let indices = self
            .streams
            .iter()
            .enumerate()
            .filter_map(|(index, stream)| {
                (stream.port == port && stream.selection == selection).then_some(index)
            })
            .collect::<Vec<_>>();
        let waiting_indices = self
            .recoveries
            .iter()
            .enumerate()
            .filter_map(|(index, retry)| {
                (retry.port == port && retry.selection == selection).then_some(index)
            })
            .collect::<Vec<_>>();
        let active = indices
            .iter()
            .map(|index| {
                let stream = &self.streams[*index];
                (stream.source, stream.kind, &stream.observations)
            })
            .chain(waiting_indices.iter().map(|index| {
                let retry = &self.recoveries[*index];
                (retry.source, retry.kind, &retry.observations)
            }))
            .collect::<Vec<_>>();
        let retired =
            super::recovery::retired_without_waiting(&self.retired_observations, &self.recoveries);
        let existing = super::admission::admit(
            &observation,
            source,
            kind,
            &active,
            &retired,
            super::admission::DEFAULT_SOURCE_LIMIT,
        )?;
        if let Some(index) = existing {
            if index < indices.len() {
                self.streams[indices[index]]
                    .observations
                    .insert(observation);
                self.configure_groups();
            } else {
                self.recoveries[waiting_indices[index - indices.len()]]
                    .observations
                    .insert(observation.clone());
                self.retired_observations.insert(observation);
            }
            return Ok(());
        }
        if self.streams.len() + self.recoveries.len() >= super::admission::DEFAULT_SOURCE_LIMIT
            || self
                .streams
                .iter()
                .map(|stream| stream.observations.len())
                .sum::<usize>()
                + self.retired_observations.len()
                >= 256
        {
            return Err("Browser observation budget exhausted".into());
        }
        self.open_stream(
            source,
            kind,
            BTreeSet::from([observation]),
            port,
            selection,
            super::recovery::INITIAL_DELAY,
        )
    }

    fn open_stream(
        &mut self,
        source: NodeIdentity,
        kind: ObservationKind,
        observations: BTreeSet<ObservationId>,
        port: Option<PortObservation>,
        selection: NdArraySelection,
        retry_delay: std::time::Duration,
    ) -> Result<(), String> {
        let wants_history =
            super::admission::wants_history(kind, selection, port.is_some(), &observations);
        let socket = self.sample_socket()?;
        self.streams.push(Stream {
            socket,
            source,
            kind,
            observations,
            port,
            selection,
            subscription: Subscription::AwaitingRegistry {
                deadline: web_time::Instant::now() + SAMPLE_REQUEST_TIMEOUT,
            },
            rate_request: None,
            assembler: Assembler::for_profile(self.full_profile),
            wants_history,
            history: wants_history.then_some(Replay::Acquired),
            prefix: None,
            retry_delay,
        });
        self.configure_groups();
        Ok(())
    }

    fn sample_socket(&self) -> Result<Socket, String> {
        Socket::open(
            &format!(
                "{}/samples{}",
                self.base_url,
                self.attachment
                    .as_ref()
                    .map_or_else(String::new, |id| format!("?attachment={id}"))
            ),
            &self.token,
            self.full_profile,
            Rc::clone(&self.notifier),
        )
    }

    // Reconcile once after a batch of panel requests. A chart joining a live
    // display needs a new Subscribe, but two charts still share one cursor.
    fn reconcile_history(&mut self, index: usize) -> Result<(), String> {
        let stream = &self.streams[index];
        let wanted = super::admission::wants_history(
            stream.kind,
            stream.selection,
            stream.port.is_some(),
            &stream.observations,
        );
        if wanted == stream.wants_history {
            return Ok(());
        }
        if stream.subscription.request_sent() {
            let socket = self.sample_socket()?;
            let stream = &mut self.streams[index];
            stream.socket = socket;
            stream.subscription = Subscription::AwaitingRegistry {
                deadline: web_time::Instant::now() + SAMPLE_REQUEST_TIMEOUT,
            };
            stream.rate_request = None;
            stream.assembler = Assembler::for_profile(self.full_profile);
            stream.prefix = None;
        }
        let stream = &mut self.streams[index];
        stream.wants_history = wanted;
        stream.history = wanted.then_some(Replay::Acquired);
        Ok(())
    }

    fn poll_recoveries(&mut self) {
        let Some(registry) = self
            .events
            .as_ref()
            .and_then(|socket| socket.registry.as_ref())
        else {
            return;
        };
        self.recoveries
            .retain(|retry| retry.is_current(registry, self.generation));
        let now = web_time::Instant::now();
        let Some(mut retry) = super::recovery::take_due(&mut self.recoveries, now) else {
            return;
        };
        if registry
            .verify_source_for(retry.source, retry.kind, self.full_profile)
            .is_err()
        {
            retry.defer(now);
            self.recoveries.push(retry);
            return;
        }
        match self.open_stream(
            retry.source,
            retry.kind,
            retry.observations.clone(),
            retry.port.clone(),
            retry.selection,
            retry.delay,
        ) {
            Ok(()) => {
                for observation in retry.observations {
                    self.retired_observations.remove(&observation);
                }
            }
            Err(_) => {
                retry.defer(now);
                self.recoveries.push(retry);
            }
        }
    }

    fn port_is_current(&self, port: &PortObservation) -> bool {
        let Ok(registry) = self.current(port.source) else {
            return false;
        };
        port.is_current_in_graph(&registry.graph, self.generation)
    }
    fn poll_stream(&mut self, index: usize) -> Result<(), String> {
        if self.streams[index]
            .port
            .as_ref()
            .is_some_and(|port| !self.port_is_current(port))
        {
            return Err("Exact port observation route changed".into());
        }
        let source = self.streams[index].source;
        let kind = self.streams[index].kind;
        self.current(source)?
            .verify_source_for(source, kind, self.full_profile)?;
        self.reconcile_history(index)?;
        let (frames, failure) = self.streams[index].socket.inbox.borrow_mut().take();
        if let Some(error) = failure {
            return Err(error);
        }
        for frame in frames {
            let bytes = frame.bytes;
            let stream = &mut self.streams[index];
            let message = stream.socket.session.receive(&bytes)?;
            let header = message.header;
            let payload = message.payload;
            match header.kind {
                Kind::Hello => {}
                Kind::Registry => {
                    stream
                        .socket
                        .update_registry(&bridge_pod::decode(payload)?, self.generation)?;
                    if stream.subscription.request_sent() {
                        stream
                            .socket
                            .registry
                            .as_ref()
                            .ok_or("sample Registry unavailable")?
                            .verify_source_for(source, kind, self.full_profile)?;
                    }
                }
                Kind::Subscribe => {
                    let Subscription::AwaitingReply(reply) = stream.subscription else {
                        return Err("unsolicited Subscribe reply".into());
                    };
                    if reply.request != header.request_id
                        || !projection::fields(&bridge_pod::decode(payload)?)?.is_empty()
                    {
                        return Err("unexpected Subscribe reply".into());
                    }
                    stream.subscription = Subscription::Acknowledged;
                }
                Kind::UpdateRate => {
                    if stream.rate_request.map(|reply| reply.request) != Some(header.request_id)
                        || !projection::fields(&bridge_pod::decode(payload)?)?.is_empty()
                    {
                        return Err("Unexpected observation rate response".into());
                    }
                    stream.rate_request = None;
                }
                Kind::History => {
                    if stream.history.is_none()
                        || !matches!(stream.subscription, Subscription::Acknowledged)
                    {
                        return Err("Unrequested history".into());
                    }
                    let Value::Bytes(data) = bridge_pod::decode(payload)? else {
                        return Err("Invalid history payload".into());
                    };
                    let (id, bytes) = stream
                        .prefix
                        .get_or_insert_with(|| (header.request_id, vec![]));
                    if *id != header.request_id
                        || data.is_empty()
                        || bytes.len() + data.len() > 8 * 1024 * 1024
                    {
                        return Err("Invalid history delivery".into());
                    }
                    bytes.extend(data);
                }
                Kind::Sample => {
                    if !matches!(stream.subscription, Subscription::Acknowledged) {
                        return Err("sample arrived before Subscribe acknowledgement".into());
                    }
                    stream
                        .socket
                        .registry
                        .as_ref()
                        .ok_or("sample socket has no fresh Registry")?
                        .verify_source_for(source, kind, self.full_profile)?;
                    if let Some(mut sample) = stream.assembler.push(
                        header.request_id,
                        SampleChunk::decode(payload)?,
                        source,
                        kind,
                    )? {
                        if let SampleSnapshot::NdArray(frame) = &sample
                            && !stream.selection.matches_frame(frame)
                        {
                            return Err("Sample does not match the requested classification".into());
                        }
                        if let Some((id, prefix)) = stream.prefix.take() {
                            if id != header.request_id {
                                return Err("History watermark mismatch".into());
                            }
                            let SampleSnapshot::NdArray(f) = &mut sample else {
                                return Err("Invalid history source".into());
                            };
                            ObservationHistory::attach_history(
                                f,
                                prefix,
                                stream.history == Some(Replay::Acquired),
                            )?;
                        }
                        let fresh = match &sample {
                            SampleSnapshot::NdArray(frame) => self.freshness.accept(
                                source,
                                stream.port.as_ref(),
                                frame.sample_revision,
                                frame.acquisition,
                            ),
                            SampleSnapshot::Video(_) => true,
                        };
                        if fresh {
                            assembly::assign_revision(&mut sample, &mut self.sample_revision)?;
                            stream.retry_delay = super::recovery::INITIAL_DELAY;
                            if let SampleSnapshot::NdArray(frame) = &sample
                                && stream.selection.is_raw()
                            {
                                self.groups.receive(
                                    frame,
                                    web_time::Instant::now(),
                                    self.generation,
                                    &mut self.pending,
                                );
                            }
                            match sample {
                                SampleSnapshot::NdArray(frame) if !stream.selection.is_raw() => {
                                    self.pending.retain(|event| {
                                        !matches!(event,
                                    AdapterEvent::SelectedSample { selection, frame: old, .. }
                                    if *selection == stream.selection && old.source == source)
                                    });
                                    self.pending.push(AdapterEvent::SelectedSample {
                                        generation: self.generation,
                                        selection: stream.selection,
                                        frame,
                                    });
                                }
                                sample => {
                                    // Raw and filtered sockets advance independently. A delayed
                                    // classified frame must never evict a newer raw delivery.
                                    self.pending.retain(|event| {
                                        !matches!(event,
                                    AdapterEvent::Sample { sample: old, .. }
                                    if old.source() == source && old.kind() == kind)
                                    });
                                    self.pending.push(AdapterEvent::Sample {
                                        generation: self.generation,
                                        sample,
                                    });
                                }
                            }
                        }
                        stream.socket.send(
                            Kind::Ack,
                            Value::Struct(vec![]),
                            Some(header.request_id),
                        )?;
                    }
                }
                Kind::Error => {
                    let error = error_text(&bridge_pod::decode(payload)?)?;
                    // Legacy v5 bridges reject the optional trailing flag before admission.
                    if stream.history.is_some()
                        && error == "Invalid ndarray selection"
                        && let Subscription::AwaitingReply(reply) = stream.subscription
                        && reply.request == header.request_id
                    {
                        stream.history =
                            (stream.history == Some(Replay::Acquired)).then_some(Replay::Legacy);
                        stream.subscription = Subscription::AwaitingRegistry {
                            deadline: reply.deadline,
                        };
                    } else {
                        return Err(error);
                    }
                }
                _ => return Err("unexpected message on samples socket".into()),
            }
        }
        let stream = &mut self.streams[index];
        // Drain queued replies first so delayed painting cannot expire an acknowledged stream.
        if let Some((deadline, reason)) = stream.pending_timeout()
            && web_time::Instant::now() >= deadline
        {
            return Err(reason.into());
        }
        if let Subscription::AwaitingRegistry { deadline } = stream.subscription
            && let Some(registry) = &stream.socket.registry
        {
            if registry.graph.connection_status != ConnectionStatus::Connected
                || registry
                    .verify_source_for(source, kind, self.full_profile)
                    .is_err()
            {
                return Ok(());
            }
            let serial = source.object_serial.ok_or("sample source serial missing")?;
            let mut fields = vec![
                Value::Id(source.object_id as u32),
                Value::Long(serial as i64),
                Value::Id(match kind {
                    ObservationKind::Video => 0,
                    ObservationKind::NdArray => 1,
                }),
                Value::Int(self.update_period.as_millis() as i32),
            ];
            if self.full_profile {
                fields.push(match &stream.port {
                    Some(port) => {
                        Value::String(serde_json::to_string(port).map_err(|e| e.to_string())?)
                    }
                    None => Value::None,
                });
            }
            if !stream.selection.is_raw() {
                fields.push(Value::String(
                    serde_json::to_string(&stream.selection).map_err(|error| error.to_string())?,
                ));
            }
            if let Some(replay) = stream.history {
                fields.push(match replay {
                    Replay::Acquired => Value::Int(2),
                    Replay::Legacy => Value::Bool(true),
                });
            }
            let request = stream
                .socket
                .send(Kind::Subscribe, Value::Struct(fields), None)?;
            stream.subscription = Subscription::AwaitingReply(PendingReply { deadline, request });
            if matches!(stream.history, Some(Replay::Acquired)) {
                // A display-only watermark can outlive its socket and suppress
                // older replay records. Retire it before the first history
                // response, including when a chart joins an existing display.
                self.groups
                    .invalidate_source(stream.source, self.generation, &mut self.pending);
                self.pending
                    .push(AdapterEvent::ObservationSelectionInvalidated {
                        generation: self.generation,
                        source: stream.source,
                        kind: stream.kind,
                        selection: stream.selection,
                        diagnostic: None,
                    });
            }
        }
        Ok(())
    }
}
impl ClientAdapter for BrowserAdapter {
    fn capabilities(&self) -> AdapterCapabilities {
        // Node observations and metadata reads are shared. Exact-port capture,
        // direct writes, source commands and live cadence changes stay unsupported.
        AdapterCapabilities {
            exact_port_observations: self.full_profile,
            generic_property_writes: self.engineering_available,
            source_commands: self.engineering_available,
            live_update_rate: self.full_profile,
        }
    }

    fn configure(&mut self, configuration: AdapterConfiguration) -> Result<(), String> {
        let AdapterConfiguration {
            selected_inspector,
            rtc_control_graphs,
            rtc_controls_enabled,
        } = configuration;
        if rtc_control_graphs.len() > super::controls::MAX_SOURCES
            || rtc_control_graphs.iter().any(|name| name.len() > 4096)
        {
            return Err("RTC graph control metadata exceeds its source limit".into());
        }
        if let Some(source) = selected_inspector {
            self.current(source)?;
            if source.object_serial.is_none() {
                return Err("selected source has no object serial".into());
            }
        }
        if let Some(registry) = self
            .events
            .as_ref()
            .and_then(|socket| socket.registry.as_ref())
        {
            super::controls::sources(
                &registry.graph.nodes,
                self.generation,
                selected_inspector,
                &rtc_control_graphs,
            )?;
        }
        if self.selected != selected_inspector
            || self.rtc_graphs != rtc_control_graphs
            || self.rtc_controls_enabled != rtc_controls_enabled
        {
            self.selected = selected_inspector;
            self.rtc_graphs = rtc_control_graphs;
            self.rtc_controls_enabled = rtc_controls_enabled;
            self.reconcile_controls()?;
            self.publish_graph()?;
        }
        Ok(())
    }

    fn set_update_rate(&mut self, update_rate: std::time::Duration) -> Result<(), String> {
        if !self.full_profile {
            return Err("Restricted browser cadence is fixed until reconnect".into());
        }
        let millis = update_rate.as_millis();
        if !(20..=10000).contains(&millis) {
            return Err("Observation period must be20..10000ms".into());
        }
        if self
            .streams
            .iter()
            .any(|stream| stream.rate_request.is_some())
        {
            return Err("Observation rate update is pending".into());
        }
        if self.streams.iter().any(|stream| {
            stream.subscription.request_sent()
                && (stream.socket.ws.ready_state() != WebSocket::OPEN
                    || stream.socket.ws.buffered_amount() > OUTBOX_BYTES
                    || stream.socket.request_id == u64::MAX)
        }) {
            return Err("Observation rate update could not be admitted on every stream".into());
        }
        for index in 0..self.streams.len() {
            if self.streams[index].subscription.request_sent() {
                match self.streams[index].socket.send(
                    Kind::UpdateRate,
                    Value::Struct(vec![Value::Int(millis as i32)]),
                    None,
                ) {
                    Ok(request) => {
                        self.streams[index].rate_request = Some(PendingReply {
                            request,
                            deadline: web_time::Instant::now() + SAMPLE_REQUEST_TIMEOUT,
                        });
                    }
                    Err(error) => {
                        // Earlier streams may have accepted this read-only cadence.
                        // Retire the whole attachment rather than present a mixed rate.
                        self.fail_primary(format!("Observation rate update ended the connection: {error}; reconnect explicitly"));
                        return Err(error);
                    }
                }
            }
        }
        self.update_period = update_rate;
        Ok(())
    }

    fn poll(&mut self) -> Vec<AdapterEvent> {
        if self.events.is_some() {
            if let Err(error) = self
                .receive_events()
                .and_then(|()| self.refresh_parameters())
            {
                self.fail_primary(error)
            }
            let mut index = 0;
            while index < self.streams.len() {
                match self.poll_stream(index) {
                    Ok(()) => index += 1,
                    Err(error) => self.invalidate(index, error),
                }
            }
            self.poll_recoveries();
        }
        self.groups
            .publish(web_time::Instant::now(), self.generation, &mut self.pending);
        std::mem::take(&mut self.pending)
    }
    fn submit(&mut self, request: AdapterRequest) -> Result<(), String> {
        match request {
            AdapterRequest::Profile(mode) => {
                if !self.full_profile {
                    return Err("Profiling requires the full observation profile".into());
                }
                self.events.as_mut().ok_or("Bridge disconnected")?.send(
                    Kind::Profile,
                    Value::Struct(vec![Value::Int(mode.map_or(0, |m| m as i32))]),
                    None,
                )?;
                Ok(())
            }
            AdapterRequest::RequestObservation {
                observation,
                kind,
                source,
            } => self.request_stream(observation, kind, source, None, NdArraySelection::default()),
            AdapterRequest::RequestSelectedObservation {
                observation,
                source,
                selection,
                port,
            } => {
                if port.is_some() && !self.full_profile {
                    return Err("Exact port observations require full profile".into());
                }
                if let Some(port) = &port {
                    let registry = self.current(source)?;
                    if !port.is_current_in_graph(&registry.graph, self.generation)
                        || port.source != source
                    {
                        return Err("Selected port observation is stale".into());
                    }
                }
                self.request_stream(
                    observation,
                    ObservationKind::NdArray,
                    source,
                    port.map(|port| *port),
                    selection,
                )
            }
            AdapterRequest::StopObservation { observation, kind } => {
                self.retired_observations.remove(&observation);
                super::recovery::stop(&mut self.recoveries, &observation, kind);
                for stream in &mut self.streams {
                    if stream.kind == kind {
                        stream.observations.remove(&observation);
                    }
                }
                self.streams.retain(|s| !s.observations.is_empty());
                self.configure_groups();
                self.pending.retain(|event| match event {
                    AdapterEvent::Sample { sample, .. } => self.streams.iter().any(|s| {
                        s.selection.is_raw()
                            && s.source == sample.source()
                            && s.kind == sample.kind()
                    }),
                    AdapterEvent::SelectedSample {
                        selection, frame, ..
                    } => self
                        .streams
                        .iter()
                        .any(|s| s.source == frame.source && s.selection == *selection),
                    _ => true,
                });
                Ok(())
            }
            AdapterRequest::RequestPortObservation { observation, port } => {
                if !self.full_profile {
                    return Err("Exact port observations require full profile".into());
                }
                let registry = self.current(port.source)?;
                if !port.is_current_in_graph(&registry.graph, self.generation) {
                    return Err("Selected port observation is stale".into());
                }
                let source = port.source;
                self.request_stream(
                    observation,
                    ObservationKind::NdArray,
                    source,
                    Some(*port),
                    NdArraySelection::default(),
                )
            }

            AdapterRequest::SetProperty {
                request,
                source,
                prop_info_revision,
                base_props_revision,
                info,
                value,
            } => {
                if !self.engineering.enabled {
                    return Err("Direct engineering access is disabled".into());
                }
                self.current(source)?;
                let cache = self
                    .controls
                    .get(&source)
                    .ok_or("Current control metadata is unavailable")?;
                if cache.props_revision != Some(base_props_revision) {
                    return Err("Engineering draft is based on stale observations".into());
                }
                let (_, projected) = cache.projection.project(&cache.info);
                if !projected.iter().any(|current| current == info.as_ref()) {
                    return Err("Engineering property advertisement changed".into());
                }
                let native_info = cache
                    .projection
                    .native_revision(prop_info_revision, cache.info_revision)?;
                self.submit_engineering(crate::engineering::Request::SetProperty {
                    request,
                    node: source
                        .object_id
                        .try_into()
                        .map_err(|_| "Invalid node identity")?,
                    serial: source.object_serial.ok_or("Missing object serial")?,
                    info_revision: native_info,
                    props_revision: base_props_revision,
                    key: info.key,
                    value,
                })
            }
            AdapterRequest::InvokeSourceCommand {
                request,
                source,
                command,
            } => {
                if !self.engineering.enabled {
                    return Err("Direct engineering access is disabled".into());
                }
                self.current(source)?;
                self.submit_engineering(crate::engineering::Request::SourceCommand {
                    request,
                    node: source
                        .object_id
                        .try_into()
                        .map_err(|_| "Invalid node identity")?,
                    serial: source.object_serial.ok_or("Missing object serial")?,
                    command,
                })
            }
        }
    }
}
fn error_text(value: &Value) -> Result<String, String> {
    let [Value::String(error)] = projection::fields(value)? else {
        return Err("invalid bridge Error".into());
    };
    Ok(error.clone())
}
fn socket_base(base: &str) -> Result<String, String> {
    // Browser transport uses one explicitly selected listener, without saved
    // credentials, URL query credentials, or automatic endpoint discovery.
    let base = base.trim().trim_end_matches('/');
    let (scheme, authority) = if let Some(x) = base.strip_prefix("http://") {
        ("ws", x)
    } else if let Some(x) = base.strip_prefix("https://") {
        ("wss", x)
    } else if let Some(x) = base.strip_prefix("ws://") {
        ("ws", x)
    } else if let Some(x) = base.strip_prefix("wss://") {
        ("wss", x)
    } else {
        return Err("bridge URL must use http, https, ws, or wss".into());
    };
    if authority.is_empty()
        || authority
            .bytes()
            .any(|b| b.is_ascii_whitespace() || matches!(b, b'/' | b'?' | b'#' | b'@'))
    {
        return Err(
            "bridge URL must identify one listener without path, query, or credentials".into(),
        );
    }
    Ok(format!("{scheme}://{authority}"))
}
