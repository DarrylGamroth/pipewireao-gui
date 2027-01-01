//! Bounded native public RTC client for one selected endpoint profile.
//! One exact binding, one shared transport, no reconnect or unknown-outcome retry.
use crate::native_rtc::control::Command;
use crate::native_rtc::control::envelope::{
    self as envelope, ControllerIdentity, ReplyBound, ReplyHeader, ReplyKind, RequestHeader,
};
use crate::native_rtc::session::protocol as session;
use crate::native_rtc::session::requests::Operation;
use pipewire as pw;
use pw::properties::properties;
use pw::proxy::ProxyT;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::Path;
use std::rc::Rc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const PROTOCOL: &str = "pipewireao.rtc-control/1";
const CONTROLLER_PROFILE: &str = "pipewireao.rtc.controller/1";
const STATUS_RETRY_WINDOW: Duration = Duration::from_secs(5);
const STATUS_RETRY_INTERVAL: Duration = Duration::from_millis(100);
static NEXT_INSTANCE: AtomicI64 = AtomicI64::new(1);

/// Sole public session grammar. Scientific owners retain their local profiles.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Profile {
    WirePlumberSession,
}
impl Profile {
    fn capability_prefix() -> &'static str {
        "pipewireao.rtc.session."
    }
    fn uuid_property() -> &'static str {
        session::SESSION_UUID_PROPERTY
    }
    fn name() -> &'static str {
        session::PROFILE
    }
}

/// Live registry identity of the selected endpoint.
#[derive(Clone, Debug)]
pub struct OwnerBinding {
    pub name: String,
    pub profile: String,
    pub pid: u32,
    pub global_id: u32,
    pub serial: u64,
    pub instance: i64,
}

/// Exact intended owner; names or saved reports alone are not authority.
#[derive(Clone, Debug)]
pub struct Binding {
    pub remote: String,
    pub node: String,
    pub owner_pid: u32,
    pub instance: i64,
    pub expected_uuid: Option<String>,
}
impl Binding {
    /// # Errors
    /// Rejects invalid bounded names, PID, incarnation or relative remotes.
    pub fn new(
        remote: String,
        node: String,
        owner_pid: u32,
        instance: i64,
    ) -> Result<Self, String> {
        if !Path::new(&remote).is_absolute()
            || node.is_empty()
            || node.len() > 128
            || node.contains('\0')
            || owner_pid == 0
            || instance <= 0
        {
            return Err("invalid native session binding".into());
        }
        Ok(Self {
            remote,
            node,
            owner_pid,
            instance,
            expected_uuid: None,
        })
    }

    /// Require this immutable deployment identity from the live bound `NodeInfo`.
    /// # Errors
    /// Rejects noncanonical, zero or unbounded UUID hints.
    pub fn with_expected_uuid(mut self, uuid: String) -> Result<Self, String> {
        validate_uuid(&uuid)?;
        self.expected_uuid = Some(uuid);
        Ok(self)
    }

    /// Select the direct `WirePlumber` session grammar and require its UUID.
    /// # Errors
    /// Rejects a malformed or zero session UUID.
    pub fn for_session(mut self, expected_uuid: String) -> Result<Self, String> {
        validate_uuid(&expected_uuid)?;
        self.expected_uuid = Some(expected_uuid);
        Ok(self)
    }

    #[must_use]
    pub fn profile(&self) -> Profile {
        Profile::WirePlumberSession
    }
}
fn validate_uuid(value: &str) -> Result<(), String> {
    if value.len() != 36
        || value == "00000000-0000-0000-0000-000000000000"
        || !value.bytes().enumerate().all(|(i, c)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                c == b'-'
            } else {
                c.is_ascii_digit() || (b'a'..=b'f').contains(&c)
            }
        })
    {
        return Err("public endpoint UUID must be nonzero canonical bounded text".into());
    }
    Ok(())
}
fn effective_uid() -> Result<u32, String> {
    fs::read_to_string("/proc/self/status")
        .map_err(|e| e.to_string())?
        .lines()
        .find_map(|line| line.strip_prefix("Uid:"))
        .and_then(|values| values.split_whitespace().nth(1))
        .and_then(|value| value.parse::<u32>().ok())
        .ok_or_else(|| "effective UID unavailable".into())
}
fn private_remote(remote: &str) -> Result<String, String> {
    let path = Path::new(remote);
    let name = path.file_name().ok_or("remote must name a socket")?;
    let parent = fs::canonicalize(path.parent().ok_or("remote parent missing")?)
        .map_err(|e| e.to_string())?;
    let uid = effective_uid()?;
    let directory = fs::symlink_metadata(&parent).map_err(|e| e.to_string())?;
    let remote = parent.join(name);
    let socket = fs::symlink_metadata(&remote).map_err(|e| e.to_string())?;
    if !path.is_absolute()
        || !directory.is_dir()
        || directory.uid() != uid
        || directory.mode() & 0o077 != 0
        || !socket.file_type().is_socket()
        || socket.uid() != uid
    {
        return Err("native remote must be an owned socket in a private directory".into());
    }
    remote
        .to_str()
        .map(str::to_owned)
        .ok_or_else(|| "remote must be UTF-8".into())
}

#[derive(Clone, Copy)]
struct Span {
    body: usize,
    end: usize,
    next: usize,
    kind: u32,
}
fn u32_at(bytes: &[u8], offset: usize) -> Result<u32, String> {
    Ok(u32::from_ne_bytes(
        bytes
            .get(offset..offset.checked_add(4).ok_or("size overflow")?)
            .ok_or("truncated POD metadata")?
            .try_into()
            .map_err(|_| "metadata width")?,
    ))
}
fn span(bytes: &[u8], start: usize, limit: usize) -> Result<Span, String> {
    let body = start.checked_add(8).ok_or("size overflow")?;
    let end = body
        .checked_add(u32_at(bytes, start)? as usize)
        .ok_or("size overflow")?;
    let next = end.checked_add(7).ok_or("size overflow")? & !7;
    if body > limit || next > limit || limit > bytes.len() {
        return Err("invalid POD extent".into());
    }
    Ok(Span {
        body,
        end,
        next,
        kind: u32_at(bytes, start + 4)?,
    })
}
fn fields(bytes: &[u8], parent: Span, maximum: usize) -> Result<Vec<Span>, String> {
    if parent.kind != pw::spa::sys::SPA_TYPE_Struct {
        return Err("expected Struct".into());
    }
    let mut values = Vec::new();
    let mut offset = parent.body;
    while offset < parent.end {
        if values.len() == maximum {
            return Err("excess Struct arity".into());
        }
        let value = span(bytes, offset, parent.end)?;
        values.push(value);
        offset = value.next;
    }
    if offset != parent.end {
        return Err("invalid Struct extent".into());
    }
    Ok(values)
}
fn text(bytes: &[u8], value: Span) -> Result<&str, String> {
    if value.kind != pw::spa::sys::SPA_TYPE_String {
        return Err("expected String".into());
    }
    let body = &bytes[value.body..value.end];
    let (&0, body) = body.split_last().ok_or("empty String body")? else {
        return Err("unterminated String".into());
    };
    if body.contains(&0) {
        return Err("embedded NUL".into());
    }
    std::str::from_utf8(body).map_err(|e| e.to_string())
}
fn scalar(bytes: &[u8], value: Span, kind: u32, width: usize) -> Result<&[u8], String> {
    if value.kind != kind || value.end - value.body != width {
        return Err("wrong scalar width or type".into());
    }
    Ok(&bytes[value.body..value.end])
}
fn long(bytes: &[u8], value: Span) -> Result<i64, String> {
    Ok(i64::from_ne_bytes(
        scalar(bytes, value, pw::spa::sys::SPA_TYPE_Long, 8)?
            .try_into()
            .map_err(|_| "Long width")?,
    ))
}
fn id(bytes: &[u8], value: Span) -> Result<u32, String> {
    Ok(u32::from_ne_bytes(
        scalar(bytes, value, pw::spa::sys::SPA_TYPE_Id, 4)?
            .try_into()
            .map_err(|_| "Id width")?,
    ))
}
fn props(bytes: &[u8]) -> Result<Vec<Span>, String> {
    if bytes.len() > envelope::LIFECYCLE_REPLY_BOUND {
        return Err("oversized owner Props".into());
    }
    let root = span(bytes, 0, bytes.len())?;
    if root.kind != pw::spa::sys::SPA_TYPE_Object
        || root.next != bytes.len()
        || root.end - root.body < 16
        || u32_at(bytes, root.body)? != pw::spa::sys::SPA_TYPE_OBJECT_Props
        || u32_at(bytes, root.body + 4)? != pw::spa::param::ParamType::Props.as_raw()
        || u32_at(bytes, root.body + 8)? != pw::spa::sys::SPA_PROP_params
        || u32_at(bytes, root.body + 12)? != 0
    {
        return Err("invalid owner Props object".into());
    }
    let value = span(bytes, root.body + 16, root.end)?;
    if value.next != root.end {
        return Err("excess Props properties".into());
    }
    fields(bytes, value, 12)
}
#[derive(Clone, Debug)]
struct Capability {
    // The wire IDs overlap but mean different states in each profile.
    _lifecycle_id: u32,
    last_token: i64,
    controllers: Vec<ControllerIdentity>,
}
fn capability(bytes: &[u8], values: &[Span], binding: &Binding) -> Result<Capability, String> {
    if values.len() != 12 {
        return Err("capability arity".into());
    }
    let names = [
        "version",
        "instance",
        "owner-pid",
        "lifecycle",
        "last-token",
        "controllers",
    ];
    let mut ordered = [None; 6];
    for pair in values.as_chunks::<2>().0 {
        let name = text(bytes, pair[0])?
            .strip_prefix(Profile::capability_prefix())
            .ok_or("capability namespace")?;
        let index = names
            .iter()
            .position(|expected| *expected == name)
            .ok_or("unknown capability field")?;
        if ordered[index].replace(pair[1]).is_some() {
            return Err("duplicate capability field".into());
        }
    }
    let values = ordered.map(|value| value.expect("six unique known fields"));
    if scalar(bytes, values[0], pw::spa::sys::SPA_TYPE_Int, 4)? != 1_i32.to_ne_bytes()
        || long(bytes, values[1])? != binding.instance
        || id(bytes, values[2])? != binding.owner_pid
    {
        return Err("capability owner identity changed".into());
    }
    let lifecycle_id = id(bytes, values[3])?;
    if !(1..=5).contains(&lifecycle_id) {
        return Err("unknown lifecycle".into());
    }
    let last_token = long(bytes, values[4])?;
    if last_token < 0 {
        return Err("negative accepted token".into());
    }
    let mut controllers = Vec::new();
    for row in fields(bytes, values[5], 32)? {
        let columns = fields(bytes, row, 3)?;
        if columns.len() != 3 {
            return Err("controller arity".into());
        }
        let controller = ControllerIdentity {
            global_id: id(bytes, columns[0])?,
            serial: envelope::serial_from_long(long(bytes, columns[1])?),
            instance: long(bytes, columns[2])?,
        };
        if controller.global_id == 0
            || controller.global_id == u32::MAX
            || controller.serial == 0
            || controller.instance <= 0
            || controllers
                .iter()
                .any(|p: &ControllerIdentity| p.global_id == controller.global_id)
        {
            return Err("invalid/duplicate controller".into());
        }
        controllers.push(controller);
    }
    Ok(Capability {
        _lifecycle_id: lifecycle_id,
        last_token,
        controllers,
    })
}

#[derive(Clone, Copy)]
struct Candidate {
    id: u32,
    serial: u64,
    version: u32,
    permissions: pw::permissions::PermissionFlags,
}
#[derive(Clone)]
#[allow(clippy::large_enum_variant)]
// The cold owned snapshot is bounded and avoids extra indirection.
// Preserve the donor's reply names across the adapter relocation.
#[allow(clippy::enum_variant_names)]
pub enum Reply {
    SessionCompletion(session::Completion),
    SessionRejection(session::Rejection),
    SessionAdministrativeCompletion(session::AdministrativeCompletion),
}
impl Reply {
    #[must_use]
    pub fn header(&self) -> ReplyHeader {
        match self {
            Self::SessionCompletion(value) => value.header,
            Self::SessionRejection(value) => value.header,
            Self::SessionAdministrativeCompletion(value) => value.header,
        }
    }

    /// Render the verified typed reply for operator display or saved reports.
    /// JSON is created locally and never forms the control request/reply wire.
    #[must_use]
    pub fn render(&self, request_id: Option<&str>) -> serde_json::Value {
        use serde_json::json;
        let header = self.header();
        if let Self::SessionAdministrativeCompletion(c) = self {
            return json!({
                "version":1, "id":request_id.map_or_else(|| header.token.to_string(), str::to_owned),
                "session_id":null, "state":crate::native_rtc::control::state_name(c.lifecycle),
                "result":c.warmed.map(|warmed| json!({"warmed":warmed})),
                "ok":header.result==0 && c.error.is_none(),
                "error":c.error.as_ref().map(|e| json!({"field":e.field,"message":e.message})),
                "native_token":header.token, "endpoint_instance":header.endpoint_instance,
                "profile":session::PROFILE,
            });
        }
        if let Self::SessionCompletion(c) = self {
            let (result, error) = match &c.result {
                Ok(result) => (Some(result.legacy_json()), None),
                Err(error) => (
                    None,
                    Some(json!({"field":error.field,"message":error.message})),
                ),
            };
            return json!({
                "version":1, "id":request_id.map_or_else(|| header.token.to_string(), str::to_owned),
                "session_id":null, "state":crate::native_rtc::control::state_name(c.lifecycle),
                "result":result, "ok":header.result==0 && c.result.is_ok(), "error":error,
                "native_token":header.token, "endpoint_instance":header.endpoint_instance,
                "profile":session::PROFILE,
            });
        }
        if let Self::SessionRejection(r) = self {
            return json!({
                "version":1, "id":request_id.map_or_else(|| header.token.to_string(), str::to_owned),
                "session_id":null, "state":crate::native_rtc::control::state_name(r.lifecycle),
                "result":null, "ok":false,
                "error":{"field":r.error.field,"message":r.error.message},
                "native_token":header.token, "endpoint_instance":header.endpoint_instance,
                "profile":session::PROFILE,
            });
        }
        unreachable!("all session reply variants rendered above")
    }
}

struct Observed {
    value: Reply,
    at: Instant,
    bytes: Vec<u8>,
}
// Independent transport proof/event facts; the SCI coordinator owns its phases.
#[allow(clippy::struct_excessive_bools)]
struct Observation {
    binding: Binding,
    marker_name: String,
    marker_instance: i64,
    candidates: BTreeMap<String, Candidate>,
    owner: Option<Candidate>,
    identity: Option<ControllerIdentity>,
    owner_ready: bool,
    instrument_bytes: Option<(Option<String>, Option<String>)>,
    instrument:
        Option<Result<pipewireao_gui::operator_view::instrument::InstrumentDefinition, String>>,
    uuid: Option<String>,
    marker_ready: bool,
    capability: Option<Capability>,
    completion_seen: bool,
    rejection_seen: bool,
    max_token: i64,
    pending: Option<RequestHeader>,
    matched: Option<Observed>,
    last_completion: Option<(i64, Vec<u8>)>,
    failure: Option<(String, Instant)>,
    fatal: bool,
}
impl Observation {
    fn observe_instrument(
        &mut self,
        json: Option<&str>,
        digest: Option<&str>,
    ) -> Result<(), String> {
        use pipewireao_gui::operator_view::instrument::{
            InstrumentDefinition, MAX_INSTRUMENT_BYTES,
        };

        if json.is_some_and(|value| value.len() > MAX_INSTRUMENT_BYTES)
            || digest.is_some_and(|value| value.len() > 64)
        {
            return Err("Bound endpoint instrument metadata exceeds its finite bound".into());
        }
        let bytes = (json.map(str::to_owned), digest.map(str::to_owned));
        if self
            .instrument_bytes
            .as_ref()
            .is_some_and(|prior| prior != &bytes)
        {
            return Err(
                "Bound endpoint instrument definition changed; select and verify the session again"
                    .into(),
            );
        }
        if self.instrument_bytes.is_none() {
            self.instrument = match (json, digest) {
                (None, None) => None,
                (Some(json), Some(digest)) => Some(InstrumentDefinition::parse(json, digest)),
                _ => Some(Err(
                    "Instrument definition and SHA-256 must both be published".into(),
                )),
            };
            self.instrument_bytes = Some(bytes);
        }
        Ok(())
    }

    fn fail(&mut self, message: impl Into<String>, retirement: bool) {
        self.fail_at(message, retirement, Instant::now());
    }
    fn fail_at(&mut self, message: impl Into<String>, retirement: bool, at: Instant) {
        self.fatal |= !retirement;
        if self.failure.is_none() {
            self.failure = Some((message.into(), at));
        }
    }
    fn healthy(&self) -> Result<(), String> {
        self.failure
            .as_ref()
            .map_or(Ok(()), |(message, _)| Err(message.clone()))
    }
    fn terminal(&mut self, deadline: Instant) -> Option<Result<Reply, String>> {
        if !self.fatal
            && self.matched.as_ref().is_some_and(|m| {
                m.at <= deadline && self.failure.as_ref().is_none_or(|(_, at)| m.at <= *at)
            })
        {
            self.pending = None;
            Some(Ok(self.matched.take().expect("matching terminal").value))
        } else if self.failure.is_some() || self.fatal {
            Some(Err(self
                .failure
                .as_ref()
                .map_or("invalid native evidence", |(m, _)| m.as_str())
                .to_owned()))
        } else {
            None
        }
    }
    fn observe(&mut self, bytes: &[u8]) -> Result<(), String> {
        if self.fatal {
            return Ok(());
        }
        let values = props(bytes)?;
        let first = *values.first().ok_or("empty owner Props")?;
        let name = text(bytes, first)?;
        if name.starts_with(Profile::capability_prefix()) {
            let cap = capability(bytes, &values, &self.binding)?;
            if cap.last_token >= self.max_token {
                self.max_token = cap.last_token;
                self.capability = Some(cap);
            }
            return Ok(());
        }
        let value = if name == "pipewireao.rtc.control.completion.header" {
            let outer = envelope::decode_reply(bytes, ReplyKind::Completion, ReplyBound::Lifecycle)
                .map_err(|e| e.to_string())?;
            if outer.header.endpoint_instance != self.binding.instance {
                return Err("completion instance changed".into());
            }
            self.completion_seen = true;
            if outer.header.token == 0 {
                if !outer.payload.is_empty() {
                    return Err("invalid completion sentinel".into());
                }
                return Ok(());
            }
            if let Some((token, prior)) = &self.last_completion
                && *token == outer.header.token
                && prior != bytes
            {
                return Err("conflicting terminal completion".into());
            }
            if self
                .last_completion
                .as_ref()
                .is_none_or(|(token, _)| outer.header.token >= *token)
            {
                self.last_completion = Some((outer.header.token, bytes.to_vec()));
            }
            self.max_token = self.max_token.max(outer.header.token);
            if matches!(outer.header.operation, 17..=19) {
                return super::replies::validate_observed_completion(&outer)
                    .map_err(|error| error.message);
            }
            if matches!(outer.header.operation, 15 | 16) {
                Reply::SessionAdministrativeCompletion(session::decode_administrative_completion(
                    bytes,
                )?)
            } else {
                Reply::SessionCompletion(session::decode_completion(bytes).map_err(|e| e.message)?)
            }
        } else if name == "pipewireao.rtc.control.rejection.header" {
            let value =
                Reply::SessionRejection(session::decode_rejection(bytes).map_err(|e| e.message)?);
            if value.header().endpoint_instance != self.binding.instance {
                return Err("rejection instance changed".into());
            }
            self.rejection_seen = true;
            value
        } else {
            return Err("unrecognized owner Props".into());
        };
        if self
            .pending
            .is_some_and(|request| same_request(value.header(), request))
        {
            if let Some(previous) = &self.matched {
                if previous.bytes != bytes {
                    return Err("conflicting matching terminal".into());
                }
            } else if self.failure.is_none() {
                self.matched = Some(Observed {
                    value,
                    at: Instant::now(),
                    bytes: bytes.to_vec(),
                });
            }
        }
        Ok(())
    }
}
fn same_request(reply: ReplyHeader, request: RequestHeader) -> bool {
    reply.endpoint_instance == request.endpoint_instance
        && reply.controller == request.controller
        && reply.token == request.token
        && reply.operation == request.operation
}
struct BoundNode {
    _info: pw::node::NodeListener,
    _proxy: pw::proxy::ProxyListener,
    node: pw::node::Node,
}
struct Resources {
    owner: Option<BoundNode>,
    marker_node: Option<BoundNode>,
    filter_error: Arc<Mutex<Option<(String, Instant)>>>,
    _filter_listener: pw::filter::FilterListenerRc<'static, ()>,
    marker: pw::filter::FilterRc,
    _registry_listener: pw::registry::Listener,
    _core_listener: pw::core::Listener,
    registry: pw::registry::RegistryRc,
    _core: pw::core::CoreRc,
    loop_: pw::main_loop::MainLoopRc,
}
/// One actual controller, one pending request, no reconnect or unknown-outcome retry.
pub struct Client {
    resources: Option<Resources>,
    observation: Rc<RefCell<Observation>>,
    last_token: i64,
    retired: bool,
}
fn node_info(
    observation: &mut Observation,
    info: &pw::node::NodeInfoRef,
    candidate: Candidate,
    marker: bool,
) -> Result<(), String> {
    if info.id() != candidate.id
        || info.n_input_ports() != 0
        || info.n_output_ports() != 0
        || matches!(info.state(), pw::node::NodeState::Error(_))
    {
        return Err("bound control node changed".into());
    }
    if !info.change_mask().contains(pw::node::NodeChangeMask::PROPS) {
        return Ok(());
    }
    let props = info.props().ok_or("full NodeInfo properties absent")?;
    let (name, pid, instance, profile) = if marker {
        (
            observation.marker_name.as_str(),
            std::process::id(),
            observation.marker_instance,
            CONTROLLER_PROFILE,
        )
    } else {
        (
            observation.binding.node.as_str(),
            observation.binding.owner_pid,
            observation.binding.instance,
            Profile::name(),
        )
    };
    if props.get("node.name") != Some(name)
        || props
            .get("object.serial")
            .and_then(|v| v.parse::<u64>().ok())
            != Some(candidate.serial)
        || props.get("pipewireao.rtc-control.protocol") != Some(PROTOCOL)
        || props.get("pipewireao.rtc-control.profile") != Some(profile)
        || props.get("pipewireao.rtc-control.owner-pid") != Some(pid.to_string().as_str())
        || props.get("pipewireao.rtc-control.instance") != Some(instance.to_string().as_str())
    {
        return Err("full NodeInfo owner/controller proof changed".into());
    }
    if marker {
        observation.marker_ready = true;
    } else {
        let uuid = props
            .get(Profile::uuid_property())
            .ok_or("public endpoint UUID absent")?;
        validate_uuid(uuid)?;
        if observation.uuid.as_ref().is_some_and(|prior| prior != uuid)
            || observation
                .binding
                .expected_uuid
                .as_ref()
                .is_some_and(|expected| expected != uuid)
        {
            return Err("bound endpoint UUID changed or differs from intended identity".into());
        }
        use pipewireao_gui::operator_view::instrument::{
            INSTRUMENT_PROPERTY, INSTRUMENT_SHA256_PROPERTY,
        };
        observation.observe_instrument(
            props.get(INSTRUMENT_PROPERTY),
            props.get(INSTRUMENT_SHA256_PROPERTY),
        )?;
        observation.uuid = Some(uuid.into());
        observation.owner_ready = true;
    }
    Ok(())
}
fn bind_node(
    registry: &pw::registry::RegistryRc,
    observation: &Rc<RefCell<Observation>>,
    candidate: Candidate,
    marker: bool,
) -> Result<BoundNode, String> {
    let global = pw::registry::GlobalObject::<&pw::spa::utils::dict::DictRef> {
        id: candidate.id,
        permissions: candidate.permissions,
        type_: pw::types::ObjectType::Node,
        version: candidate.version,
        props: None,
    };
    let node = registry
        .bind::<pw::node::Node, _>(&global)
        .map_err(|e| e.to_string())?;
    let state = Rc::clone(observation);
    let parameters = Rc::clone(observation);
    let info = node
        .add_listener_local()
        .info(move |info| {
            let mut state = state.borrow_mut();
            if let Err(error) = node_info(&mut state, info, candidate, marker) {
                state.fail(error, false);
            }
        })
        .param(move |_, kind, _, _, pod| {
            if !marker
                && kind == pw::spa::param::ParamType::Props
                && let Some(pod) = pod
            {
                let mut state = parameters.borrow_mut();
                let result = state.observe(pod.as_bytes());
                #[cfg(test)]
                tests::trace_completion(&state, pod.as_bytes());
                if let Err(error) = result {
                    state.fail(error, false);
                }
            }
        })
        .register();
    let removed = Rc::clone(observation);
    let failed = Rc::clone(observation);
    let proxy = node
        .upcast_ref()
        .add_listener_local()
        .removed(move || removed.borrow_mut().fail("bound node removed", true))
        .error(move |_, _, message| failed.borrow_mut().fail(message, true))
        .register();
    Ok(BoundNode {
        _info: info,
        _proxy: proxy,
        node,
    })
}
fn registry_listener(
    registry: &pw::registry::RegistryRc,
    observation: &Rc<RefCell<Observation>>,
) -> pw::registry::Listener {
    let added = Rc::clone(observation);
    let removed = Rc::clone(observation);
    registry
        .add_listener_local()
        .global(move |global| {
            if global.type_ != pw::types::ObjectType::Node {
                return;
            }
            let Some(props) = global.props else {
                return;
            };
            let Some(name) = props.get("node.name") else {
                return;
            };
            let mut state = added.borrow_mut();
            if name != state.binding.node && name != state.marker_name {
                return;
            }
            let Some(serial) = props
                .get("object.serial")
                .and_then(|v| v.parse::<u64>().ok())
                .filter(|v| *v > 0)
            else {
                state.fail("invalid registry object serial", false);
                return;
            };
            if global.id == 0
                || global.id == u32::MAX
                || state
                    .candidates
                    .get(name)
                    .is_some_and(|v| v.id != global.id || v.serial != serial)
            {
                state.fail("ambiguous/replaced control node", false);
                return;
            }
            state.candidates.insert(
                name.to_owned(),
                Candidate {
                    id: global.id,
                    serial,
                    version: global.version,
                    permissions: global.permissions,
                },
            );
        })
        .global_remove(move |id| {
            let mut state = removed.borrow_mut();
            state.candidates.retain(|_, value| value.id != id);
            if state.owner.is_some_and(|v| v.id == id)
                || state.identity.is_some_and(|v| v.global_id == id)
            {
                state.fail("owner/controller incarnation removed", true);
            }
        })
        .register()
}
impl Resources {
    fn connect(
        remote: &str,
        observation: &Rc<RefCell<Observation>>,
        marker_name: &str,
        marker_instance: i64,
        deadline: Instant,
    ) -> Result<Self, String> {
        let loop_ = pw::main_loop::MainLoopRc::new(None).map_err(|e| e.to_string())?;
        let context = pw::context::ContextRc::new(&loop_, None).map_err(|e| e.to_string())?;
        let core = context
            .connect_fd_rc(
                crate::native_rtc::connection::connect_socket(remote, deadline)?,
                None,
            )
            .map_err(|e| e.to_string())?;
        let errors = Rc::clone(observation);
        let core_listener = core
            .add_listener_local()
            .error(move |_, _, _, message| errors.borrow_mut().fail(message, true))
            .register();
        let registry = core.get_registry_rc().map_err(|e| e.to_string())?;
        let registry_listener = registry_listener(&registry, observation);
        let marker=pw::filter::FilterRc::new(core.clone(),marker_name,properties! {
            "node.name"=>marker_name,"media.class"=>"Control",
            "pipewireao.rtc-control.protocol"=>PROTOCOL,"pipewireao.rtc-control.profile"=>CONTROLLER_PROFILE,
            "pipewireao.rtc-control.instance"=>marker_instance.to_string(),"pipewireao.rtc-control.owner-pid"=>std::process::id().to_string(),
        }).map_err(|e|e.to_string())?;
        let filter_error = Arc::new(Mutex::new(None));
        let errors = Arc::clone(&filter_error);
        let filter_listener = marker
            .add_local_listener::<()>()
            .state_changed(move |_, (), _, state| {
                if let pw::filter::FilterState::Error(message) = state {
                    let mut errors = errors.lock().expect("filter error channel poisoned");
                    if errors.is_none() {
                        *errors = Some((message, Instant::now()));
                    }
                }
            })
            .register()
            .map_err(|e| e.to_string())?;
        marker
            .connect(pw::filter::FilterFlags::INACTIVE, &mut [])
            .map_err(|e| e.to_string())?;
        Ok(Self {
            owner: None,
            marker_node: None,
            filter_error,
            _filter_listener: filter_listener,
            marker,
            _registry_listener: registry_listener,
            _core_listener: core_listener,
            registry,
            _core: core,
            loop_,
        })
    }
}

impl Client {
    /// Prove one live public owner and actual controller, including preadmission.
    /// # Errors
    /// Returns setup/proof failure or expiration of the single absolute deadline.
    pub fn connect(binding: Binding, deadline: Instant) -> Result<Self, String> {
        Binding::new(
            binding.remote.clone(),
            binding.node.clone(),
            binding.owner_pid,
            binding.instance,
        )?;
        if let Some(uuid) = &binding.expected_uuid {
            validate_uuid(uuid)?;
        }
        if binding.expected_uuid.is_none() {
            return Err("direct session binding requires an exact expected UUID".into());
        }
        let remote = private_remote(&binding.remote)?;
        if Instant::now() >= deadline {
            return Err("connection deadline expired".into());
        }
        let marker_instance = NEXT_INSTANCE
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |v| v.checked_add(1))
            .map_err(|_| "controller incarnation exhausted")?;
        let marker_name = format!(
            "pipewireao.rtc.controller.rust.{}.{}",
            std::process::id(),
            marker_instance
        );
        let observation = Rc::new(RefCell::new(Observation {
            binding,
            marker_name: marker_name.clone(),
            marker_instance,
            candidates: BTreeMap::new(),
            owner: None,
            identity: None,
            owner_ready: false,
            instrument_bytes: None,
            instrument: None,
            uuid: None,
            marker_ready: false,
            capability: None,
            completion_seen: false,
            rejection_seen: false,
            max_token: 0,
            pending: None,
            matched: None,
            last_completion: None,
            failure: None,
            fatal: false,
        }));
        let mut client = Self {
            resources: Some(Resources::connect(
                &remote,
                &observation,
                &marker_name,
                marker_instance,
                deadline,
            )?),
            observation,
            last_token: 0,
            retired: false,
        };
        client.prove(deadline)?;
        Ok(client)
    }
    fn prove(&mut self, deadline: Instant) -> Result<(), String> {
        let marker_instance = self.observation.borrow().marker_instance;
        self.poll_until(deadline, |s| s.candidates.contains_key(&s.marker_name))?;
        let marker_candidate = {
            let state = self.observation.borrow();
            state.candidates[&state.marker_name]
        };
        self.observation.borrow_mut().identity = Some(ControllerIdentity {
            global_id: marker_candidate.id,
            serial: marker_candidate.serial,
            instance: marker_instance,
        });
        let resources = self.resources.as_mut().expect("connected resources");
        resources.marker_node = Some(bind_node(
            &resources.registry,
            &self.observation,
            marker_candidate,
            true,
        )?);
        self.poll_until(deadline, |s| {
            s.marker_ready && s.candidates.contains_key(&s.binding.node)
        })?;
        let owner = {
            let state = self.observation.borrow();
            state.candidates[&state.binding.node]
        };
        self.observation.borrow_mut().owner = Some(owner);
        let resources = self.resources.as_mut().expect("connected resources");
        resources.owner = Some(bind_node(
            &resources.registry,
            &self.observation,
            owner,
            false,
        )?);
        self.poll_until(deadline, |s| s.owner_ready)?;
        let node = &self
            .resources
            .as_ref()
            .expect("connected resources")
            .owner
            .as_ref()
            .expect("bound owner")
            .node;
        node.subscribe_params(&[pw::spa::param::ParamType::Props])
            .map_err(|error| format!("cannot subscribe to controller properties: {error}"))?;
        node.enum_params(1, Some(pw::spa::param::ParamType::Props), 0, 8, None)
            .map_err(|error| format!("cannot enumerate controller properties: {error}"))?;
        self.poll_until(deadline, |s| {
            s.completion_seen
                && s.rejection_seen
                && s.capability.as_ref().is_some_and(|cap| {
                    cap.controllers
                        .contains(&s.identity.expect("proven controller"))
                })
        })?;
        Ok(())
    }
    fn iterate(&self, deadline: Instant) -> Result<(), String> {
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .ok_or("absolute deadline expired")?;
        self.iterate_for(remaining.min(Duration::from_millis(10)))
    }
    fn iterate_for(&self, timeout: Duration) -> Result<(), String> {
        let resources = self.resources.as_ref().ok_or("native connection retired")?;
        if resources
            .loop_
            .loop_()
            .iterate(pw::loop_::Timeout::Finite(timeout))
            < 0
        {
            return Err("native loop iteration failed".into());
        }
        if let Some((message, at)) = resources
            .filter_error
            .lock()
            .expect("filter error channel poisoned")
            .take()
        {
            self.observation.borrow_mut().fail_at(message, true, at);
        }
        Ok(())
    }
    /// Dispatch already-ready native events without sending an owner request.
    pub(crate) fn poll_health(&mut self) -> Result<(), String> {
        let result = self
            .iterate_for(Duration::ZERO)
            .and_then(|()| self.observation.borrow().healthy());
        if result.is_err() {
            self.retire();
        }
        result
    }

    fn poll_until(
        &self,
        deadline: Instant,
        predicate: impl Fn(&Observation) -> bool,
    ) -> Result<(), String> {
        loop {
            if Instant::now() >= deadline {
                return Err("absolute deadline expired".into());
            }
            {
                let state = self.observation.borrow();
                state.healthy()?;
                if predicate(&state) {
                    return Ok(());
                }
            }
            self.iterate(deadline)?;
        }
    }
    fn retire(&mut self) {
        self.retired = true;
        self.observation.borrow_mut().pending = None;
        self.resources = None;
    }

    /// Current exact owner identity, obtained from bound `NodeInfo`.
    #[must_use]
    pub fn owner_binding(&self) -> Option<OwnerBinding> {
        if self.retired || self.resources.is_none() {
            return None;
        }
        let state = self.observation.borrow();
        let owner = state.owner?;
        state.healthy().ok()?;
        state.owner_ready.then(|| OwnerBinding {
            name: state.binding.node.clone(),
            profile: Profile::name().into(),
            pid: state.binding.owner_pid,
            global_id: owner.id,
            serial: owner.serial,
            instance: state.binding.instance,
        })
    }

    /// Owned scientific definition from this exact healthy NodeInfo binding.
    pub(crate) fn instrument_definition(
        &self,
    ) -> Option<Result<pipewireao_gui::operator_view::instrument::InstrumentDefinition, String>>
    {
        self.owner_binding()?;
        self.observation.borrow().instrument.clone()
    }

    pub(crate) fn publish_settings(&self, json: &str) {
        if let Some(resources) = &self.resources {
            let props = properties! {pipewireao_gui::dm_control::SHAPE_PROPERTY=>json};
            // Optional peer presentation must never change a native outcome.
            let _ = resources.marker.update_properties(props.dict());
        }
    }

    /// Immutable live identity from this exact owner binding.
    #[must_use]
    pub fn live_uuid(&self) -> Option<String> {
        if self.retired || self.resources.is_none() {
            return None;
        }
        let state = self.observation.borrow();
        state.healthy().ok()?;
        state.uuid.clone()
    }

    /// Retry only idempotent observations after a correlated busy rejection.
    pub(crate) fn request_with_observation_retry(
        &mut self,
        command: &Command,
        deadline: Instant,
        stopped: impl Fn() -> bool,
    ) -> Result<Reply, ClientError> {
        retry_busy_observation(command, deadline, stopped, |deadline| {
            self.request(command, deadline)
        })
    }

    /// Submit once and await the exact matching native terminal within one deadline.
    /// # Errors
    /// `BeforeSend` means no request was submitted. `UnknownOutcome` retires this
    /// client permanently; callers must not reconnect or retry that operation.
    /// # Panics
    /// Panics only if private connected-resource or matching-terminal invariants are violated.
    pub fn request(&mut self, command: &Command, deadline: Instant) -> Result<Reply, ClientError> {
        if self.retired || self.resources.is_none() {
            return Err(ClientError::UnknownOutcome("native client retired".into()));
        }
        // Drain already available events with the same finite deadline before
        // choosing the next token. A concurrent caller can still win admission;
        // a native rejection is returned without replaying this command.
        if let Err(message) = self.iterate(deadline) {
            self.retire();
            return Err(ClientError::BeforeSend(message));
        }
        let failure = self.observation.borrow().healthy().err();
        if let Some(message) = failure {
            self.retire();
            return Err(ClientError::BeforeSend(message));
        }
        let submitted = (|| {
            let mut state = self.observation.borrow_mut();
            state.healthy().map_err(ClientError::BeforeSend)?;
            if state.pending.is_some() {
                return Err(ClientError::BeforeSend("request already pending".into()));
            }
            let token = self
                .last_token
                .max(state.max_token)
                .checked_add(1)
                .ok_or_else(|| ClientError::BeforeSend("native token exhausted".into()))?;
            let budget = deadline
                .checked_duration_since(Instant::now())
                .ok_or_else(|| ClientError::BeforeSend("absolute deadline expired".into()))?;
            let header = RequestHeader {
                version: envelope::VERSION,
                endpoint_instance: state.binding.instance,
                controller: state
                    .identity
                    .ok_or_else(|| ClientError::BeforeSend("controller absent".into()))?,
                token,
                operation: operation(command)? as u32,
                budget_ns: i64::try_from(budget.as_nanos())
                    .map_err(|_| ClientError::BeforeSend("deadline exceeds wire budget".into()))?,
            };
            let bytes = session::encode_request(&header, command)
                .map_err(|e| ClientError::BeforeSend(e.message))?;
            if Instant::now() >= deadline {
                return Err(ClientError::BeforeSend("absolute deadline expired".into()));
            }
            let pod = pw::spa::pod::Pod::from_bytes(&bytes)
                .ok_or_else(|| ClientError::BeforeSend("invalid encoded request".into()))?;
            state.pending = Some(header);
            state.matched = None;
            self.last_token = token;
            self.resources
                .as_ref()
                .expect("connected resources")
                .owner
                .as_ref()
                .expect("bound owner")
                .node
                .set_param(pw::spa::param::ParamType::Props, 0, pod)
                .map_err(|error| {
                    ClientError::UnknownOutcome(format!("native submission failed: {error}"))
                })?;
            Ok(())
        })();
        if matches!(submitted, Err(ClientError::UnknownOutcome(_))) {
            self.retire();
        }
        submitted?;
        loop {
            let outcome = self.observation.borrow_mut().terminal(deadline);
            if let Some(outcome) = outcome {
                return outcome.map_err(|message| {
                    self.retire();
                    ClientError::UnknownOutcome(message)
                });
            }
            if Instant::now() >= deadline {
                self.retire();
                return Err(ClientError::UnknownOutcome(
                    "absolute deadline expired after submission".into(),
                ));
            }
            if let Err(message) = self.iterate(deadline) {
                self.retire();
                return Err(ClientError::UnknownOutcome(message));
            }
        }
    }
}

fn retry_busy_observation(
    command: &Command,
    deadline: Instant,
    stopped: impl Fn() -> bool,
    mut request: impl FnMut(Instant) -> Result<Reply, ClientError>,
) -> Result<Reply, ClientError> {
    if !matches!(
        command,
        Command::Status
            | Command::Groups
            | Command::Properties(_)
            | Command::PropertyGeneration(..)
            | Command::ParameterGeneration(..)
    ) {
        return request(deadline);
    }
    let retry_until = deadline.min(Instant::now() + STATUS_RETRY_WINDOW);
    let mut reply = request(deadline)?;
    while matches!(&reply, Reply::SessionRejection(rejection) if rejection.header.result == -libc::EBUSY)
        && !stopped()
        && retry_until.saturating_duration_since(Instant::now()) > STATUS_RETRY_INTERVAL
    {
        std::thread::sleep(STATUS_RETRY_INTERVAL);
        if stopped() || Instant::now() >= retry_until {
            break;
        }
        reply = request(retry_until)?;
    }
    Ok(reply)
}

/// A transport error explicitly distinguishes failure before submission.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClientError {
    BeforeSend(String),
    UnknownOutcome(String),
}
impl std::fmt::Display for ClientError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::BeforeSend(message) => write!(f, "native request not submitted: {message}"),
            Self::UnknownOutcome(message) => {
                write!(f, "native outcome unknown; client retired: {message}")
            }
        }
    }
}
impl std::error::Error for ClientError {}

fn operation(command: &Command) -> Result<Operation, ClientError> {
    Ok(match command {
        Command::Quit => Operation::Quit,
        Command::Groups => Operation::Groups,
        Command::Status => Operation::Status,
        Command::Properties(_) => Operation::Properties,
        Command::PropertyGeneration(..) => Operation::PropertyGeneration,
        Command::ParameterGeneration(..) => Operation::ParameterGeneration,
        Command::StopGroup(_) => Operation::StopGroup,
        Command::StartGroup(_) => Operation::StartGroup,
        Command::SessionStop => Operation::SessionStop,
        Command::SessionStart => Operation::SessionStart,
        Command::SourceEnded => Operation::SourceEnded,
        Command::Reset => Operation::Reset,
        Command::PropertiesSet(..) => Operation::PropertiesSet,
        Command::Parameter { .. } => Operation::Parameter,
        Command::PreparedParameter { .. } => {
            return Err(ClientError::BeforeSend(
                "prepared parameter has no public wire command".into(),
            ));
        }
    })
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Locator {
    version: u8,
    profile: String,
    remote: String,
    node: String,
    owner_pid: u32,
    instance: i64,
    #[serde(default)]
    session_uuid: Option<String>,
}
impl Binding {
    /// Read native discovery PODs or legacy JSON hints. A live bind supplies authority.
    /// # Errors
    /// Rejects symlinks, nonregular/unowned files, malformed or excessive hints.
    pub fn from_locator(path: &Path) -> Result<Self, String> {
        use std::io::Read;
        use std::os::unix::fs::OpenOptionsExt;
        let file = fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)
            .map_err(|e| e.to_string())?;
        let metadata = file.metadata().map_err(|e| e.to_string())?;
        let uid = effective_uid()?;
        if !metadata.is_file() || metadata.uid() != uid || metadata.len() > 4096 {
            return Err("session locator must be a bounded owned regular file".into());
        }
        let mut bytes = Vec::new();
        file.take(4097)
            .read_to_end(&mut bytes)
            .map_err(|e| e.to_string())?;
        if bytes.len() > 4096 {
            return Err("session locator exceeds 4096 bytes".into());
        }
        if bytes.iter().find(|byte| !byte.is_ascii_whitespace()) != Some(&b'{') {
            let record = super::discovery::decode_record(&bytes)?;
            return Self::new(
                record.remote,
                record.node_name,
                record.owner_pid,
                record.incarnation,
            )?
            .for_session(record.session_id);
        }
        let locator: Locator = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
        if locator.version != 1 {
            return Err("unsupported native locator version".into());
        }
        let binding = Self::new(
            locator.remote,
            locator.node,
            locator.owner_pid,
            locator.instance,
        )?;
        match locator.profile.as_str() {
            session::PROFILE => binding.for_session(
                locator
                    .session_uuid
                    .ok_or("direct session locator lacks session_uuid")?,
            ),
            _ => Err("unsupported native locator profile or UUID field".into()),
        }
    }
}

#[cfg(test)]
#[path = "tests/transport.rs"]
mod tests;
