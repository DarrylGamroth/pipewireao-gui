//! Version 1 browser RTC adapter protocol, independent of observation envelopes.
//!
//! Each WebSocket binary message is exactly one little-endian SPA POD Struct:
//! `[Long generation, Long correlation_id, Id opcode, ...fields]`. Unsigned
//! 64-bit identities preserve all bits in signed POD Longs. Optional fields use
//! None; maps are Structs of `[String key, value]` Structs with unique keys.
//! Requests: 1 Enable(Bool), 2 Command(request), 3 DmOffset(request, view_id,
//! source, Float array[, Bytes settings]). The optional UTF-8 JSON field
//! requires shape_settings_v1 from the host. Responses: 1 Selected(session), 2 Enabled(Bool),
//! 3 Rtc(event), 4 Rejected(String). Nested command/result tags are 1 Status,
//! 2 Groups, 3 Properties, 4 PropertyGeneration, 5 ParameterGeneration,
//! 6 PropertiesSet, 7 Parameter. Lifecycle commands and host paths are absent.
//! Events: 1 Reply, 2 Unknown, 3 NotSent, 4 ConnectionLost. State tags follow
//! Offline=1, Configuring=2, Ready=3, Running=4, Fault=5; group tags are
//! Stopped=1/Running=2; outcomes Observed=1, Requested=2, Completed=3,
//! Submitted=4, Active=5. Selected lifecycle uses the same state ordering.
//! This is an adapter projection of owned native DTOs, not an RTC owner API.

use crate::{
    bridge_pod::{self, Value},
    client::{ConnectionGeneration, NodeIdentity},
    rtc::*,
};
use std::collections::BTreeMap;

pub const PROTOCOL: &str = "pipewireao-rtc-bridge.v1";
/// Full native-workflow transport; restricted v1 remains unchanged.
pub const FULL_PROTOCOL: &str = "pipewireao-rtc-bridge.full.v1";
/// Negotiated host policy, independent of operator enablement.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Profile {
    /// Existing scalar settings and DM-offset transport.
    #[default]
    Restricted,
    /// Explicitly opted-in native RTC workflows.
    Full,
}
impl Profile {
    /// WebSocket subprotocol corresponding to this policy.
    pub fn protocol(self) -> &'static str {
        match self {
            Self::Restricted => PROTOCOL,
            Self::Full => FULL_PROTOCOL,
        }
    }
}
pub const MAX_MESSAGE: usize = 1024 * 1024;
pub const MAX_VALUES: usize = 65_536;
const MAX_TEXT: usize = 4096;
const MAX_MAP: usize = 1024;

// Canonical v1 operation tags; these values must not follow Rust enum order.
const ENABLE: u32 = 1;
const COMMAND: u32 = 2;
const DM_OFFSET: u32 = 3;
const SELECTED: u32 = 1;
const ENABLED: u32 = 2;
const RTC: u32 = 3;
const REJECTED: u32 = 4;
const REPLY: u32 = 1;
const UNKNOWN: u32 = 2;
const NOT_SENT: u32 = 3;
const CONNECTION_LOST: u32 = 4;
const STATUS: u32 = 1;
const GROUPS: u32 = 2;
const PROPERTIES: u32 = 3;
const PROPERTY_GENERATION: u32 = 4;
const PARAMETER_GENERATION: u32 = 5;
const PROPERTIES_SET: u32 = 6;
const PARAMETER: u32 = 7;
const SESSION_START: u32 = 8;
const SESSION_STOP: u32 = 9;
const START_GROUP: u32 = 10;
const STOP_GROUP: u32 = 11;
const RESET: u32 = 12;
const SESSION_RESULT: u32 = 13;
const GROUP_RESULT: u32 = 14;
const LOOP: u32 = 4;
const LOOPS: u32 = 5;
const PREPARED_PARAMETER: u32 = 5;
const MANAGEMENT_CONTEXT: u32 = 6;

#[derive(Clone, Debug, PartialEq)]
pub struct Request {
    pub generation: u64,
    pub id: u64,
    pub action: Action,
}
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// Host-prepared immutable artifact; the token never names a filesystem path.
    PreparedParameter {
        request: RtcRequest,
        token: crate::management::PreparedToken,
    },
    /// Full-profile, configured loop intent. The host rederives its command.
    Loop {
        request: RtcRequest,
        loop_id: String,
        graph_serial: u64,
        intent: LoopIntent,
    },
    Enable(bool),
    Command(RtcRequest),
    DmOffset {
        settings: Option<Box<crate::dm_control::ShapeSettings>>,
        request: RtcRequest,
        view_id: String,
        source: NodeIdentity,
        values: Vec<f32>,
    },
}
#[derive(Clone, Debug, PartialEq)]
pub struct Response {
    pub generation: u64,
    pub id: u64,
    pub event: Event,
}
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// Unpredictable management binding issued only by the owning full RTC socket.
    ManagementContext {
        fence: crate::simulator_settings::SessionFence,
        capability: String,
    },
    /// Host-evaluated presentation only; every selected action is revalidated.
    Loops(Vec<LoopControl>),
    Selected(RtcSelectedSession),
    Enabled(bool),
    Rtc(RtcEvent),
    Rejected(String),
}

pub use crate::rtc::LoopIntent;

/// A host-authored available action and its native command for request bookkeeping.
#[derive(Clone, Debug, PartialEq)]
pub struct LoopChoice {
    /// Operator-facing action label.
    pub label: String,
    /// Proof-bound intent revalidated by the host.
    pub intent: LoopIntent,
    /// Host-authored native command retained for outcome bookkeeping.
    pub command: RtcCommand,
    /// Exact native graph object serial at the owner observation; absent locally.
    pub graph_serial: Option<u64>,
}
/// Owned presentation of one configured correction loop; it confers no authority.
#[derive(Clone, Debug, PartialEq)]
pub struct LoopControl {
    /// Configured correction-loop identity.
    pub id: String,
    /// Host-evaluated recovery state text.
    pub detail: String,
    /// Currently available choices, reevaluated at dispatch.
    pub choices: Vec<LoopChoice>,
}
impl LoopControl {
    /// Project the current RTC loop decisions into the browser presentation.
    pub fn from_observations(
        loops: &CorrectionLoops,
        snapshot: &RtcSnapshot,
        now_ns: Option<u64>,
    ) -> Vec<Self> {
        loops
            .bindings()
            .iter()
            .map(|binding| {
                let choices = loops
                    .actions(binding, snapshot)
                    .filter_map(|action| {
                        let intent = action.intent.ok()?;
                        loops
                            .clone()
                            .resolve_loop_intent(&binding.id, &intent, snapshot, now_ns)
                            .ok()
                            .map(|command| LoopChoice {
                                label: action.label.into(),
                                intent,
                                command,
                                graph_serial: None,
                            })
                    })
                    .collect();
                let detail = now_ns
                    .and_then(|now| loops.recovery_label(&binding.id, now))
                    .map_or_else(String::new, |(label, detail)| {
                        if label == detail {
                            label.to_owned()
                        } else {
                            format!("{label}: {detail}")
                        }
                    });
                Self {
                    id: binding.id.clone(),
                    detail,
                    choices,
                }
            })
            .collect()
    }
}

fn close_proof(proof: &RecoveryClose) -> Value {
    let mut fields = vec![
        Value::Long(proof.owner_instance),
        Value::Long(proof.request_token),
        Value::Long(proof.recovery_generation),
        Value::Long(proof.release_generation),
    ];
    fields.extend(
        proof
            .controllers
            .iter()
            .map(|(name, generation)| s(vec![t(name), Value::Long(*generation)])),
    );
    s(fields)
}

fn read_close_proof(value: Value) -> Result<Box<RecoveryClose>, String> {
    let mut f = Fields::new(value)?;
    let mut proof = RecoveryClose {
        owner_instance: f.uint()? as i64,
        request_token: f.uint()? as i64,
        recovery_generation: f.uint()? as i64,
        release_generation: f.uint()? as i64,
        controllers: Vec::new(),
    };
    if f.0.len() > 16 {
        return Err("Too many recovery controllers".into());
    }
    for row in f.0 {
        let mut pair = Fields::new(row)?;
        proof.controllers.push((pair.text()?, pair.uint()? as i64));
        pair.end()?;
    }
    proof.validate()?;
    Ok(Box::new(proof))
}

fn loop_intent(intent: &LoopIntent) -> Value {
    match intent {
        LoopIntent::GuardedClose(proof) => s(vec![tag(5), close_proof(proof)]),
        LoopIntent::Set(value) => s(vec![tag(1), Value::Bool(*value)]),
        LoopIntent::Reconcile {
            owner,
            token,
            native,
            recovery,
            controller,
        } => s(vec![
            tag(2),
            Value::Long(*owner),
            Value::Long(*token),
            u(*native),
            u(*recovery),
            u(*controller),
        ]),
        LoopIntent::Restore { owner, token } => {
            s(vec![tag(3), Value::Long(*owner), Value::Long(*token)])
        }
        LoopIntent::Release { owner, token } => {
            s(vec![tag(4), Value::Long(*owner), Value::Long(*token)])
        }
    }
}
fn read_loop_intent(value: Value) -> Result<LoopIntent, String> {
    let mut f = Fields::new(value)?;
    let intent = match f.id()? {
        5 => LoopIntent::GuardedClose(read_close_proof(f.next()?)?),
        1 => LoopIntent::Set(f.boolean()?),
        2 => LoopIntent::Reconcile {
            owner: f.uint()? as i64,
            token: f.uint()? as i64,
            native: f.uint()?,
            recovery: f.uint()?,
            controller: f.uint()?,
        },
        3 => LoopIntent::Restore {
            owner: f.uint()? as i64,
            token: f.uint()? as i64,
        },
        4 => LoopIntent::Release {
            owner: f.uint()? as i64,
            token: f.uint()? as i64,
        },
        _ => return Err("Invalid loop intent".into()),
    };
    f.end()?;
    Ok(intent)
}
fn loops(values: &[LoopControl]) -> Result<Value, String> {
    if values.len() > 64 {
        return Err("Loop control limit exceeded".into());
    }
    Ok(s(values
        .iter()
        .map(|value| {
            Ok(s(vec![
                t(&value.id),
                t(&value.detail),
                s(value
                    .choices
                    .iter()
                    .map(|choice| {
                        Ok(s(vec![
                            t(&choice.label),
                            loop_intent(&choice.intent),
                            command(&choice.command)?,
                            optional(choice.graph_serial, u),
                        ]))
                    })
                    .collect::<Result<Vec<_>, String>>()?),
            ]))
        })
        .collect::<Result<Vec<_>, String>>()?))
}
fn read_loops(value: Value) -> Result<Vec<LoopControl>, String> {
    let Value::Struct(values) = value else {
        return Err("Expected loop controls".into());
    };
    if values.len() > 64 {
        return Err("Loop control limit exceeded".into());
    }
    values
        .into_iter()
        .map(|value| {
            let mut f = Fields::new(value)?;
            let id = f.text()?;
            let detail = f.text()?;
            let Value::Struct(choices) = f.next()? else {
                return Err("Expected loop choices".into());
            };
            if choices.len() > 5 {
                return Err("Loop choice limit exceeded".into());
            }
            let choices = choices
                .into_iter()
                .map(|choice| {
                    let mut c = Fields::new(choice)?;
                    let choice = LoopChoice {
                        label: c.text()?,
                        intent: read_loop_intent(c.next()?)?,
                        command: read_command(c.next()?)?,
                        graph_serial: c.option(uint)?,
                    };
                    c.end()?;
                    Ok(choice)
                })
                .collect::<Result<Vec<_>, String>>()?;
            f.end()?;
            Ok(LoopControl {
                id,
                detail,
                choices,
            })
        })
        .collect()
}

fn s(fields: Vec<Value>) -> Value {
    Value::Struct(fields)
}
fn u(value: u64) -> Value {
    Value::Long(value as i64)
}
fn t(value: &str) -> Value {
    Value::String(value.into())
}
fn tag(value: u32) -> Value {
    Value::Id(value)
}
fn optional<T>(value: Option<T>, encode: impl FnOnce(T) -> Value) -> Value {
    value.map(encode).unwrap_or(Value::None)
}

struct Fields(std::vec::IntoIter<Value>);
impl Fields {
    fn new(value: Value) -> Result<Self, String> {
        match value {
            Value::Struct(v) => Ok(Self(v.into_iter())),
            _ => Err("expected RTC Struct".into()),
        }
    }
    fn next(&mut self) -> Result<Value, String> {
        self.0.next().ok_or_else(|| "missing RTC field".into())
    }
    fn end(mut self) -> Result<(), String> {
        if self.0.next().is_none() {
            Ok(())
        } else {
            Err("unexpected RTC fields".into())
        }
    }
    fn uint(&mut self) -> Result<u64, String> {
        match self.next()? {
            Value::Long(v) => Ok(v as u64),
            _ => Err("expected RTC Long".into()),
        }
    }
    fn id(&mut self) -> Result<u32, String> {
        match self.next()? {
            Value::Id(v) => Ok(v),
            _ => Err("expected RTC Id".into()),
        }
    }
    fn text(&mut self) -> Result<String, String> {
        match self.next()? {
            Value::String(v) if v.len() <= MAX_TEXT => Ok(v),
            _ => Err("expected bounded RTC text".into()),
        }
    }
    fn boolean(&mut self) -> Result<bool, String> {
        match self.next()? {
            Value::Bool(v) => Ok(v),
            _ => Err("expected RTC Bool".into()),
        }
    }
    fn option<T>(
        &mut self,
        decode: impl FnOnce(Value) -> Result<T, String>,
    ) -> Result<Option<T>, String> {
        match self.next()? {
            Value::None => Ok(None),
            v => decode(v).map(Some),
        }
    }
}
fn text(value: Value) -> Result<String, String> {
    let mut f = Fields::new(s(vec![value]))?;
    f.text()
}
fn bool_value(value: Value) -> Result<bool, String> {
    match value {
        Value::Bool(v) => Ok(v),
        _ => Err("expected RTC Bool".into()),
    }
}
fn uint(value: Value) -> Result<u64, String> {
    match value {
        Value::Long(v) => Ok(v as u64),
        _ => Err("expected RTC Long".into()),
    }
}
fn decode(bytes: &[u8]) -> Result<Fields, String> {
    if bytes.len() > MAX_MESSAGE {
        return Err("RTC message limit exceeded".into());
    }
    let value = bridge_pod::decode(bytes)?;
    validate_text(bytes)?;
    Fields::new(value)
}
// Structural bounds are already proven by bridge_pod::decode. Unlike native
// fixed-capacity strings, control text has exactly one terminating NUL.
fn validate_text(bytes: &[u8]) -> Result<(), String> {
    let size = u32::from_le_bytes(bytes[..4].try_into().unwrap()) as usize;
    let kind = u32::from_le_bytes(bytes[4..8].try_into().unwrap());
    let body = &bytes[8..8 + size];
    match kind {
        8 if body.len() > MAX_TEXT + 1 || body[..body.len() - 1].contains(&0) => {
            return Err("invalid bounded RTC text".into());
        }
        14 => {
            let mut remaining = body;
            while !remaining.is_empty() {
                validate_text(remaining)?;
                let size = u32::from_le_bytes(remaining[..4].try_into().unwrap()) as usize;
                remaining = &remaining[(8 + size + 7) & !7..];
            }
        }
        _ => {}
    }
    Ok(())
}
fn encode(value: Value) -> Result<Vec<u8>, String> {
    let bytes = bridge_pod::encode(&value)?;
    if bytes.len() > MAX_MESSAGE {
        return Err("RTC message limit exceeded".into());
    }
    Ok(bytes)
}
fn map<T>(values: &BTreeMap<String, T>, encode: impl Fn(&T) -> Value) -> Value {
    s(values
        .iter()
        .map(|(key, value)| s(vec![t(key), encode(value)]))
        .collect())
}
fn read_map<T>(
    value: Value,
    decode: impl Fn(Value) -> Result<T, String>,
) -> Result<BTreeMap<String, T>, String> {
    let Value::Struct(entries) = value else {
        return Err("expected RTC map".into());
    };
    if entries.len() > MAX_MAP {
        return Err("RTC map limit exceeded".into());
    }
    let mut values = BTreeMap::new();
    for entry in entries {
        let mut f = Fields::new(entry)?;
        let key = f.text()?;
        let value = decode(f.next()?)?;
        f.end()?;
        if values.insert(key, value).is_some() {
            return Err("duplicate RTC map key".into());
        }
    }
    Ok(values)
}
fn scalar(value: &RtcScalar) -> Value {
    match value {
        RtcScalar::Bool(v) => Value::Bool(*v),
        RtcScalar::Int(v) => Value::Int(*v),
        RtcScalar::Long(v) => Value::Long(*v),
        RtcScalar::Float(v) => Value::Float(*v),
        RtcScalar::Double(v) => Value::Double(*v),
        RtcScalar::Id(v) => Value::Id(*v),
        RtcScalar::String(v) => t(v),
    }
}
fn read_scalar(value: Value) -> Result<RtcScalar, String> {
    match value {
        Value::Bool(v) => Ok(RtcScalar::Bool(v)),
        Value::Int(v) => Ok(RtcScalar::Int(v)),
        Value::Long(v) => Ok(RtcScalar::Long(v)),
        Value::Float(v) => Ok(RtcScalar::Float(v)),
        Value::Double(v) => Ok(RtcScalar::Double(v)),
        Value::Id(v) => Ok(RtcScalar::Id(v)),
        Value::String(v) if v.len() <= MAX_TEXT => Ok(RtcScalar::String(v)),
        _ => Err("invalid RTC scalar".into()),
    }
}
fn read_scalar_write(value: Value) -> Result<RtcScalar, String> {
    let scalar = read_scalar(value)?;
    if matches!(&scalar, RtcScalar::Float(v) if !v.is_finite())
        || matches!(&scalar, RtcScalar::Double(v) if !v.is_finite())
    {
        return Err("invalid RTC scalar".into());
    }
    Ok(scalar)
}
fn state(v: RtcState) -> Value {
    tag(match v {
        RtcState::Offline => 1,
        RtcState::Configuring => 2,
        RtcState::Ready => 3,
        RtcState::Running => 4,
        RtcState::Fault => 5,
    })
}
fn read_state(v: Value) -> Result<RtcState, String> {
    match v {
        Value::Id(1) => Ok(RtcState::Offline),
        Value::Id(2) => Ok(RtcState::Configuring),
        Value::Id(3) => Ok(RtcState::Ready),
        Value::Id(4) => Ok(RtcState::Running),
        Value::Id(5) => Ok(RtcState::Fault),
        _ => Err("invalid RTC state".into()),
    }
}
fn group(v: &RtcGroupState) -> Value {
    tag(match v {
        RtcGroupState::Stopped => 1,
        RtcGroupState::Running => 2,
    })
}
fn read_group(v: Value) -> Result<RtcGroupState, String> {
    match v {
        Value::Id(1) => Ok(RtcGroupState::Stopped),
        Value::Id(2) => Ok(RtcGroupState::Running),
        _ => Err("invalid RTC group state".into()),
    }
}
fn generation(v: &RtcGeneration) -> Value {
    s(vec![u(v.requested), optional(v.active, u)])
}
fn read_generation(v: Value) -> Result<RtcGeneration, String> {
    let mut f = Fields::new(v)?;
    let v = RtcGeneration {
        requested: f.uint()?,
        active: f.option(uint)?,
    };
    f.end()?;
    Ok(v)
}
fn command(v: &RtcCommand) -> Result<Value, String> {
    Ok(match v {
        RtcCommand::Status => s(vec![tag(STATUS)]),
        RtcCommand::Groups => s(vec![tag(GROUPS)]),
        RtcCommand::SessionStart => s(vec![tag(SESSION_START)]),
        RtcCommand::SessionStop => s(vec![tag(SESSION_STOP)]),
        RtcCommand::StartGroup { group } => s(vec![tag(START_GROUP), t(group)]),
        RtcCommand::StopGroup { group } => s(vec![tag(STOP_GROUP), t(group)]),
        RtcCommand::Reset => s(vec![tag(RESET)]),
        RtcCommand::Properties { graph } => s(vec![tag(PROPERTIES), t(graph)]),
        RtcCommand::PropertyGeneration { graph, node } => {
            s(vec![tag(PROPERTY_GENERATION), t(graph), t(node)])
        }
        RtcCommand::ParameterGeneration { graph, node } => {
            s(vec![tag(PARAMETER_GENERATION), t(graph), t(node)])
        }
        RtcCommand::PropertiesSet {
            graph,
            values,
            guard,
        } => {
            let mut fields = vec![tag(PROPERTIES_SET), t(graph), map(values, scalar)];
            if let Some(proof) = guard {
                proof.validate()?;
                fields.push(close_proof(proof));
            }
            s(fields)
        }
        RtcCommand::Parameter {
            graph,
            parameter,
            element_type,
            dimensions,
            schema,
            path,
        } if path.is_empty() => s(vec![
            tag(PARAMETER),
            t(graph),
            t(parameter),
            t(element_type),
            s(dimensions.iter().copied().map(tag).collect()),
            t(schema),
            t(path),
        ]),
        _ => return Err("RTC lifecycle commands and host paths are not supported".into()),
    })
}
fn read_command(v: Value) -> Result<RtcCommand, String> {
    let mut f = Fields::new(v)?;
    let v = match f.id()? {
        STATUS => RtcCommand::Status,
        GROUPS => RtcCommand::Groups,
        SESSION_START => RtcCommand::SessionStart,
        SESSION_STOP => RtcCommand::SessionStop,
        START_GROUP => RtcCommand::StartGroup { group: f.text()? },
        STOP_GROUP => RtcCommand::StopGroup { group: f.text()? },
        RESET => RtcCommand::Reset,
        PROPERTIES => RtcCommand::Properties { graph: f.text()? },
        PROPERTY_GENERATION => RtcCommand::PropertyGeneration {
            graph: f.text()?,
            node: f.text()?,
        },
        PARAMETER_GENERATION => RtcCommand::ParameterGeneration {
            graph: f.text()?,
            node: f.text()?,
        },
        PROPERTIES_SET => RtcCommand::PropertiesSet {
            graph: f.text()?,
            values: read_map(f.next()?, read_scalar_write)?,
            guard: f.0.next().map(read_close_proof).transpose()?,
        },
        PARAMETER => {
            let graph = f.text()?;
            let parameter = f.text()?;
            let element_type = f.text()?;
            let Value::Struct(d) = f.next()? else {
                return Err("expected dimensions".into());
            };
            if d.len() > 32 {
                return Err("dimension limit exceeded".into());
            }
            let dimensions = d
                .into_iter()
                .map(|v| match v {
                    Value::Id(v) => Ok(v),
                    _ => Err("invalid dimension".to_string()),
                })
                .collect::<Result<_, _>>()?;
            let schema = f.text()?;
            let path = f.text()?;
            if !path.is_empty() {
                return Err("host paths are forbidden".into());
            }
            RtcCommand::Parameter {
                graph,
                parameter,
                element_type,
                dimensions,
                schema,
                path,
            }
        }
        _ => return Err("unsupported RTC command".into()),
    };
    f.end()?;
    Ok(v)
}
fn request(v: &RtcRequest) -> Result<Value, String> {
    Ok(s(vec![
        t(&v.id),
        u(v.generation),
        optional(v.session_id.as_deref(), t),
        command(&v.command)?,
    ]))
}
fn read_request(v: Value) -> Result<RtcRequest, String> {
    let mut f = Fields::new(v)?;
    let v = RtcRequest {
        id: f.text()?,
        generation: f.uint()?,
        session_id: f.option(text)?,
        command: read_command(f.next()?)?,
    };
    f.end()?;
    Ok(v)
}
fn source(v: NodeIdentity) -> Value {
    s(vec![
        u(v.connection_generation.0),
        u(v.object_id),
        optional(v.object_serial, u),
    ])
}
fn read_source(v: Value) -> Result<NodeIdentity, String> {
    let mut f = Fields::new(v)?;
    let v = NodeIdentity::with_object_serial(
        ConnectionGeneration(f.uint()?),
        f.uint()?,
        f.option(uint)?,
    );
    f.end()?;
    Ok(v)
}

pub fn encode_request(v: &Request) -> Result<Vec<u8>, String> {
    encode_request_for(Profile::Restricted, v)
}
/// Encode only operations supported by the negotiated profile.
pub fn encode_request_for(profile: Profile, v: &Request) -> Result<Vec<u8>, String> {
    let mut fields = vec![u(v.generation), u(v.id)];
    fields.extend(match &v.action {
        Action::PreparedParameter {
            request: value,
            token,
        } => {
            if profile != Profile::Full {
                return Err("Prepared artifacts require full profile".into());
            }
            vec![tag(PREPARED_PARAMETER), request(value)?, u(*token)]
        }
        Action::Loop {
            request: value,
            loop_id,
            graph_serial,
            intent,
        } => {
            if profile != Profile::Full {
                return Err("Loop intent requires the full RTC profile".into());
            }
            vec![
                tag(LOOP),
                request(value)?,
                t(loop_id),
                u(*graph_serial),
                loop_intent(intent),
            ]
        }
        Action::Enable(v) => vec![tag(ENABLE), Value::Bool(*v)],
        Action::Command(v) => vec![tag(COMMAND), request(v)?],
        Action::DmOffset {
            request: v,
            view_id,
            source: identity,
            values,
            settings,
        } => {
            if values.len() > MAX_VALUES {
                return Err("RTC vector limit exceeded".into());
            }
            let mut fields = vec![
                tag(DM_OFFSET),
                request(v)?,
                t(view_id),
                source(*identity),
                Value::Array {
                    child_type: 6,
                    child_size: 4,
                    values: values.iter().flat_map(|v| v.to_le_bytes()).collect(),
                },
            ];
            if let Some(settings) = settings {
                let json = settings
                    .encode()
                    .ok_or("Shape settings exceed the publication limit")?;
                fields.push(Value::Bytes(json.into_bytes()));
            }
            fields
        }
    });
    let bytes = encode(s(fields))?;
    decode_request_for(profile, &bytes)?;
    Ok(bytes)
}
pub fn decode_request(bytes: &[u8]) -> Result<Request, String> {
    decode_request_for(Profile::Restricted, bytes)
}
/// Validate profile support before the request reaches native admission.
pub fn decode_request_for(profile: Profile, bytes: &[u8]) -> Result<Request, String> {
    let mut f = decode(bytes)?;
    let generation = f.uint()?;
    let id = f.uint()?;
    let action = match f.id()? {
        PREPARED_PARAMETER if profile == Profile::Full => {
            let request = read_request(f.next()?)?;
            if !matches!(request.command, RtcCommand::Parameter { .. }) {
                return Err("Prepared artifact requires parameter command".into());
            }
            Action::PreparedParameter {
                request,
                token: f.uint()?,
            }
        }
        LOOP if profile == Profile::Full => Action::Loop {
            request: read_request(f.next()?)?,
            loop_id: f.text()?,
            graph_serial: f.uint()?,
            intent: read_loop_intent(f.next()?)?,
        },
        ENABLE => Action::Enable(f.boolean()?),
        COMMAND => {
            let v = read_request(f.next()?)?;
            if profile == Profile::Restricted && lifecycle(&v.command) {
                return Err("Lifecycle requires the full RTC profile".into());
            }
            if matches!(v.command, RtcCommand::Parameter { .. }) {
                return Err("parameter requires a DM binding".into());
            }
            if matches!(v.command, RtcCommand::PropertiesSet { guard: Some(_), .. }) {
                return Err("Guarded Close requires a full-profile loop intent".into());
            }
            Action::Command(v)
        }
        DM_OFFSET => {
            let request = read_request(f.next()?)?;
            if !matches!(request.command, RtcCommand::Parameter { .. }) {
                return Err("DM offset requires a parameter request".into());
            }
            let view_id = f.text()?;
            let source = read_source(f.next()?)?;
            let Value::Array {
                child_type: 6,
                child_size: 4,
                values: raw,
            } = f.next()?
            else {
                return Err("expected Float array".into());
            };
            if raw.len() / 4 > MAX_VALUES {
                return Err("RTC vector limit exceeded".into());
            }
            let values = raw
                .as_chunks::<4>()
                .0
                .iter()
                .map(|v| f32::from_le_bytes(*v))
                .collect::<Vec<_>>();
            if values.iter().any(|v| !v.is_finite()) {
                return Err("nonfinite RTC vector".into());
            }
            let settings = match f.0.next() {
                None => None,
                Some(Value::Bytes(bytes)) => {
                    let settings = std::str::from_utf8(&bytes)
                        .ok()
                        .and_then(crate::dm_control::ShapeSettings::decode)
                        .ok_or("Invalid shape settings")?;
                    if !request
                        .session_id
                        .as_deref()
                        .is_some_and(|session| settings.targets(session, source.object_serial))
                    {
                        return Err("Shape settings identity changed".into());
                    }
                    Some(Box::new(settings))
                }
                _ => return Err("Invalid shape settings field".into()),
            };
            Action::DmOffset {
                settings,
                request,
                view_id,
                source,
                values,
            }
        }
        _ => return Err("unsupported RTC request opcode".into()),
    };
    f.end()?;
    Ok(Request {
        generation,
        id,
        action,
    })
}

fn result(v: &RtcResult) -> Result<Value, String> {
    Ok(match v {
        RtcResult::Status {
            lifecycle_state,
            running,
            owned_nodes,
            owned_links,
            discarded_buffers,
        } => s(vec![
            tag(STATUS),
            state(*lifecycle_state),
            Value::Bool(*running),
            u(*owned_nodes),
            u(*owned_links),
            u(*discarded_buffers),
        ]),
        RtcResult::Groups(v) => s(vec![tag(GROUPS), map(v, group)]),
        RtcResult::Properties { graph, values } => {
            s(vec![tag(PROPERTIES), t(graph), map(values, scalar)])
        }
        RtcResult::PropertyGeneration {
            graph,
            node,
            generation: v,
        } => s(vec![
            tag(PROPERTY_GENERATION),
            t(graph),
            t(node),
            generation(v),
        ]),
        RtcResult::ParameterGeneration {
            graph,
            node,
            generation: v,
        } => s(vec![
            tag(PARAMETER_GENERATION),
            t(graph),
            t(node),
            generation(v),
        ]),
        RtcResult::PropertiesSet {
            graph,
            generations,
            active_adoption_observed,
        } => s(vec![
            tag(PROPERTIES_SET),
            t(graph),
            map(generations, |v| optional(v.as_ref(), generation)),
            Value::Bool(*active_adoption_observed),
        ]),
        RtcResult::Parameter {
            graph,
            parameter,
            generation: v,
            active_adoption_observed,
        } => s(vec![
            tag(PARAMETER),
            t(graph),
            t(parameter),
            optional(v.as_ref(), generation),
            Value::Bool(*active_adoption_observed),
        ]),
        RtcResult::Group {
            group: name,
            requested,
            observed,
        } => s(vec![
            tag(GROUP_RESULT),
            t(name),
            group(requested),
            optional(observed.as_ref(), group),
        ]),
        RtcResult::Session { state: value } => s(vec![tag(SESSION_RESULT), state(*value)]),
    })
}
fn read_result(v: Value) -> Result<RtcResult, String> {
    let mut f = Fields::new(v)?;
    let v = match f.id()? {
        SESSION_RESULT => RtcResult::Session {
            state: read_state(f.next()?)?,
        },
        GROUP_RESULT => RtcResult::Group {
            group: f.text()?,
            requested: read_group(f.next()?)?,
            observed: f.option(read_group)?,
        },
        STATUS => RtcResult::Status {
            lifecycle_state: read_state(f.next()?)?,
            running: f.boolean()?,
            owned_nodes: f.uint()?,
            owned_links: f.uint()?,
            discarded_buffers: f.uint()?,
        },
        GROUPS => RtcResult::Groups(read_map(f.next()?, read_group)?),
        PROPERTIES => RtcResult::Properties {
            graph: f.text()?,
            values: read_map(f.next()?, read_scalar)?,
        },
        PROPERTY_GENERATION => RtcResult::PropertyGeneration {
            graph: f.text()?,
            node: f.text()?,
            generation: read_generation(f.next()?)?,
        },
        PARAMETER_GENERATION => RtcResult::ParameterGeneration {
            graph: f.text()?,
            node: f.text()?,
            generation: read_generation(f.next()?)?,
        },
        PROPERTIES_SET => RtcResult::PropertiesSet {
            graph: f.text()?,
            generations: read_map(f.next()?, |v| match v {
                Value::None => Ok(None),
                v => read_generation(v).map(Some),
            })?,
            active_adoption_observed: f.boolean()?,
        },
        PARAMETER => RtcResult::Parameter {
            graph: f.text()?,
            parameter: f.text()?,
            generation: f.option(read_generation)?,
            active_adoption_observed: f.boolean()?,
        },
        _ => return Err("unsupported RTC result".into()),
    };
    f.end()?;
    Ok(v)
}
fn outcome(v: RtcOutcome) -> Value {
    tag(match v {
        RtcOutcome::Observed => 1,
        RtcOutcome::Requested => 2,
        RtcOutcome::Completed => 3,
        RtcOutcome::Submitted => 4,
        RtcOutcome::Active => 5,
    })
}
fn read_outcome(v: u32) -> Result<RtcOutcome, String> {
    match v {
        1 => Ok(RtcOutcome::Observed),
        2 => Ok(RtcOutcome::Requested),
        3 => Ok(RtcOutcome::Completed),
        4 => Ok(RtcOutcome::Submitted),
        5 => Ok(RtcOutcome::Active),
        _ => Err("invalid RTC outcome".into()),
    }
}
fn reply(v: &RtcReply) -> Result<Value, String> {
    Ok(s(vec![
        optional(v.accepted, Value::Bool),
        t(&v.id),
        optional(v.session_id.as_deref(), t),
        optional(v.state, state),
        match &v.response {
            Ok((o, r)) => s(vec![tag(1), outcome(*o), result(r)?]),
            Err(r) => s(vec![tag(2), t(&r.field), t(&r.message)]),
        },
    ]))
}
fn read_reply(v: Value) -> Result<RtcReply, String> {
    let mut f = Fields::new(v)?;
    let accepted = f.option(bool_value)?;
    let id = f.text()?;
    let session_id = f.option(text)?;
    let state = f.option(read_state)?;
    let mut r = Fields::new(f.next()?)?;
    let response = match r.id()? {
        1 => Ok((read_outcome(r.id()?)?, read_result(r.next()?)?)),
        2 => Err(RtcRejection {
            field: r.text()?,
            message: r.text()?,
        }),
        _ => return Err("invalid RTC reply result".into()),
    };
    r.end()?;
    f.end()?;
    if accepted == Some(false) && response.is_ok() {
        return Err("rejected RTC reply cannot carry success".into());
    }
    Ok(RtcReply {
        accepted,
        id,
        session_id,
        state,
        response,
    })
}
fn event(v: &RtcEvent) -> Result<Value, String> {
    Ok(match v {
        RtcEvent::Reply {
            generation,
            reply: v,
        } => s(vec![tag(REPLY), u(*generation), reply(v)?]),
        RtcEvent::Unknown {
            generation,
            id,
            detail,
        } => s(vec![tag(UNKNOWN), u(*generation), t(id), t(detail)]),
        RtcEvent::NotSent {
            generation,
            id,
            detail,
        } => s(vec![tag(NOT_SENT), u(*generation), t(id), t(detail)]),
        RtcEvent::ConnectionLost { generation, detail } => {
            s(vec![tag(CONNECTION_LOST), u(*generation), t(detail)])
        }
    })
}
fn read_event(v: Value) -> Result<RtcEvent, String> {
    let mut f = Fields::new(v)?;
    let op = f.id()?;
    let generation = f.uint()?;
    let v = match op {
        REPLY => RtcEvent::Reply {
            generation,
            reply: read_reply(f.next()?)?,
        },
        UNKNOWN => RtcEvent::Unknown {
            generation,
            id: f.text()?,
            detail: f.text()?,
        },
        NOT_SENT => RtcEvent::NotSent {
            generation,
            id: f.text()?,
            detail: f.text()?,
        },
        CONNECTION_LOST => RtcEvent::ConnectionLost {
            generation,
            detail: f.text()?,
        },
        _ => return Err("unsupported RTC event".into()),
    };
    f.end()?;
    Ok(v)
}
fn selected(v: &RtcSelectedSession) -> Value {
    let r = &v.record;
    s(vec![
        s(vec![
            t(&r.label),
            t(&r.session_id),
            tag(r.owner_pid),
            Value::Long(r.incarnation),
            t(&r.remote),
            t(&r.node_name),
        ]),
        tag(v.global_id),
        u(v.object_serial),
        Value::Long(v.query_token),
        tag(match v.lifecycle {
            RtcSessionLifecycle::Offline => 1,
            RtcSessionLifecycle::Configuring => 2,
            RtcSessionLifecycle::SessionReady => 3,
            RtcSessionLifecycle::Running => 4,
            RtcSessionLifecycle::Fault => 5,
        }),
    ])
}
fn read_selected(v: Value) -> Result<RtcSelectedSession, String> {
    let mut f = Fields::new(v)?;
    let mut r = Fields::new(f.next()?)?;
    let record = RtcSessionRecord {
        label: r.text()?,
        session_id: r.text()?,
        owner_pid: r.id()?,
        incarnation: r.uint()? as i64,
        remote: r.text()?,
        node_name: r.text()?,
    };
    r.end()?;
    let global_id = f.id()?;
    let object_serial = f.uint()?;
    let query_token = f.uint()? as i64;
    let lifecycle = match f.id()? {
        1 => RtcSessionLifecycle::Offline,
        2 => RtcSessionLifecycle::Configuring,
        3 => RtcSessionLifecycle::SessionReady,
        4 => RtcSessionLifecycle::Running,
        5 => RtcSessionLifecycle::Fault,
        _ => return Err("invalid selected lifecycle".into()),
    };
    f.end()?;
    Ok(RtcSelectedSession {
        record,
        global_id,
        object_serial,
        query_token,
        lifecycle,
    })
}
pub fn encode_response(v: &Response) -> Result<Vec<u8>, String> {
    encode_response_for(Profile::Restricted, v)
}
/// Encode a response for the negotiated profile.
pub fn encode_response_for(profile: Profile, v: &Response) -> Result<Vec<u8>, String> {
    check_response_profile(profile, v)?;
    let mut f = vec![u(v.generation), u(v.id)];
    f.extend(match &v.event {
        Event::ManagementContext { fence, capability } => vec![
            tag(MANAGEMENT_CONTEXT),
            u(fence.generation),
            t(&fence.session_id),
            t(capability),
        ],
        Event::Loops(values) => vec![tag(LOOPS), loops(values)?],
        Event::Selected(v) => vec![tag(SELECTED), selected(v)],
        Event::Enabled(v) => vec![tag(ENABLED), Value::Bool(*v)],
        Event::Rtc(v) => vec![tag(RTC), event(v)?],
        Event::Rejected(v) => vec![tag(REJECTED), t(v)],
    });
    let bytes = encode(s(f))?;
    decode_response_for(profile, &bytes)?;
    Ok(bytes)
}
pub fn decode_response(bytes: &[u8]) -> Result<Response, String> {
    decode_response_for(Profile::Restricted, bytes)
}
/// Decode a response for the negotiated profile.
pub fn decode_response_for(profile: Profile, bytes: &[u8]) -> Result<Response, String> {
    let mut f = decode(bytes)?;
    let generation = f.uint()?;
    let id = f.uint()?;
    let event = match f.id()? {
        MANAGEMENT_CONTEXT if profile == Profile::Full => {
            let fence = crate::simulator_settings::SessionFence {
                generation: f.uint()?,
                session_id: f.text()?,
            };
            let capability = f.text()?;
            if fence.generation != generation
                || capability.len() != 48
                || !capability
                    .bytes()
                    .all(|value| value.is_ascii_digit() || (b'a'..=b'f').contains(&value))
            {
                return Err("Invalid management context capability".into());
            }
            Event::ManagementContext { fence, capability }
        }
        LOOPS if profile == Profile::Full => Event::Loops(read_loops(f.next()?)?),
        SELECTED => Event::Selected(read_selected(f.next()?)?),
        ENABLED => Event::Enabled(f.boolean()?),
        RTC => Event::Rtc(read_event(f.next()?)?),
        REJECTED => Event::Rejected(f.text()?),
        _ => return Err("unsupported RTC response opcode".into()),
    };
    f.end()?;
    let response = Response {
        generation,
        id,
        event,
    };
    check_response_profile(profile, &response)?;
    Ok(response)
}

/// Whether a command changes native session/group lifecycle.
pub fn lifecycle(command: &RtcCommand) -> bool {
    matches!(
        command,
        RtcCommand::SessionStart
            | RtcCommand::SessionStop
            | RtcCommand::StartGroup { .. }
            | RtcCommand::StopGroup { .. }
            | RtcCommand::Reset
    )
}
fn check_response_profile(profile: Profile, response: &Response) -> Result<(), String> {
    if profile == Profile::Restricted
        && matches!(
            &response.event,
            Event::Loops(_) | Event::ManagementContext { .. }
        )
    {
        return Err("Loop controls require full profile".into());
    }
    if profile == Profile::Restricted
        && matches!(
            &response.event,
            Event::Rtc(RtcEvent::Reply {
                reply: RtcReply {
                    response: Ok((_, RtcResult::Group { .. } | RtcResult::Session { .. })),
                    ..
                },
                ..
            })
        )
    {
        return Err("Lifecycle result requires the full RTC profile".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests;
