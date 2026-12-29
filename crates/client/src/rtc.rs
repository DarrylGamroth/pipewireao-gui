//! Transport-neutral client state for the RTC Version 1 local control interface.

use std::collections::BTreeMap;

/// A local discovery record that locates a native session but does not prove
/// the session is still running or owns the endpoint.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct RtcSessionRecord {
    pub label: String,
    pub session_id: String,
    pub owner_pid: u32,
    pub incarnation: i64,
    pub remote: String,
    pub node_name: String,
}

impl RtcSessionRecord {
    /// Recheck a verified native selection against the current primary graph.
    /// This establishes endpoint identity without requiring optional instrument JSON.
    pub fn graph_endpoint<'a>(
        &self,
        graph: &'a crate::client::GraphSnapshot,
        connection_generation: crate::client::ConnectionGeneration,
        configured_label: &str,
        global_id: u32,
        object_serial: u64,
        query_token: i64,
    ) -> Result<&'a crate::client::NodeSnapshot, String> {
        if graph.connection_status != crate::client::ConnectionStatus::Connected {
            return Err("The primary graph connection is disconnected".into());
        }
        if self.label != configured_label
            || self.session_id.is_empty()
            || self.remote.is_empty()
            || self.node_name.is_empty()
            || self.owner_pid == 0
            || self.incarnation <= 0
            || global_id == 0
            || global_id == u32::MAX
            || object_serial == 0
            || query_token <= 0
        {
            return Err("Native session does not match the configured selection".into());
        }
        let mut candidates = graph
            .nodes
            .iter()
            .filter(|node| node.object_id() == u64::from(global_id));
        let node = candidates
            .next()
            .ok_or("Verified native endpoint is absent")?;
        if candidates.next().is_some()
            || node.name != self.node_name
            || !node.identity.is_some_and(|identity| {
                identity.connection_generation == connection_generation
                    && identity.object_serial == Some(object_serial)
            })
        {
            return Err("Verified native endpoint was replaced or is ambiguous".into());
        }
        self.verify_endpoint_properties(object_serial, &node.info_properties)?;
        Ok(node)
    }

    /// Check the full NodeInfo properties of a candidate session endpoint.
    pub fn verify_endpoint_properties(
        &self,
        object_serial: u64,
        properties: &BTreeMap<String, String>,
    ) -> Result<(), String> {
        for (key, value) in [
            ("node.name", self.node_name.as_str()),
            ("object.serial", &object_serial.to_string()),
            (
                "pipewireao.rtc-control.protocol",
                "pipewireao.rtc-control/1",
            ),
            ("pipewireao.rtc-control.profile", "pipewireao.rtc.session/1"),
            (
                "pipewireao.rtc-control.owner-pid",
                &self.owner_pid.to_string(),
            ),
            (
                "pipewireao.rtc-control.instance",
                &self.incarnation.to_string(),
            ),
            (
                "pipewireao.rtc.session.session-uuid",
                self.session_id.as_str(),
            ),
        ] {
            if properties.get(key).map(String::as_str) != Some(value) {
                return Err(format!("Verified native endpoint metadata differs: {key}"));
            }
        }
        Ok(())
    }
}

/// Result of listing or explicitly verifying one local session record.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RtcSessionVerification {
    Unverified,
    Verified,
    Inaccessible,
    Replaced,
    Malformed,
}

impl RtcSessionVerification {
    /// Label shown beside a discovered session.
    pub fn label(self) -> &'static str {
        match self {
            Self::Unverified => "Unverified",
            Self::Verified => "Verified",
            Self::Inaccessible => "Inaccessible",
            Self::Replaced => "Replaced",
            Self::Malformed => "Malformed",
        }
    }
}

/// Maximum number of session entries retained by an operator client.
pub const MAX_RTC_SESSION_ENTRIES: usize = 128;

/// One discovery row. Malformed candidates have no selectable record.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RtcSessionEntry {
    pub record: Option<RtcSessionRecord>,
    pub verification: RtcSessionVerification,
    pub detail: String,
}

impl RtcSessionEntry {
    /// Present the record actually verified by the native adapter.
    pub fn verified(session: &RtcSelectedSession) -> Self {
        Self {
            record: Some(session.record.clone()),
            verification: RtcSessionVerification::Verified,
            detail: String::new(),
        }
    }
}

/// Record an explicit verification result in the session list, subject to its row limit.
pub fn record_session_verification(
    entries: &mut Vec<RtcSessionEntry>,
    entry: RtcSessionEntry,
) -> bool {
    if let Some(record) = &entry.record
        && let Some(existing) = entries.iter_mut().find(|candidate| {
            candidate
                .record
                .as_ref()
                .is_some_and(|row| row.session_id == record.session_id)
        })
    {
        *existing = entry;
    } else if entries.len() < MAX_RTC_SESSION_ENTRIES {
        entries.push(entry);
    } else {
        return false;
    }
    true
}

/// Retire the verification for the exact session being disconnected.
pub fn clear_session_verification(entries: &mut [RtcSessionEntry], record: &RtcSessionRecord) {
    if let Some(entry) = entries.iter_mut().find(|entry| {
        entry.record.as_ref() == Some(record)
            && entry.verification == RtcSessionVerification::Verified
    }) {
        entry.verification = RtcSessionVerification::Unverified;
        entry.detail.clear();
    }
}

/// Lifecycle observed from a fresh direct-session status query.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RtcSessionLifecycle {
    Fault,
    Offline,
    Configuring,
    SessionReady,
    Running,
}

/// Identity and status returned only after explicit native verification.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RtcSelectedSession {
    pub record: RtcSessionRecord,
    pub global_id: u32,
    pub object_serial: u64,
    pub query_token: i64,
    pub lifecycle: RtcSessionLifecycle,
}

/// A scalar accepted by the RTC's declared property surface.
#[derive(Clone, Debug, PartialEq)]
pub enum RtcScalar {
    Bool(bool),
    Int(i32),
    Long(i64),
    Float(f32),
    Double(f64),
    Id(u32),
    String(String),
}

impl RtcScalar {
    pub fn parse(value_type: &str, value: &str) -> Result<Self, String> {
        let invalid = || format!("invalid {value_type} value");
        match value_type {
            "bool" => value.parse().map(Self::Bool).map_err(|_| invalid()),
            "int" => value.parse().map(Self::Int).map_err(|_| invalid()),
            "long" => value.parse().map(Self::Long).map_err(|_| invalid()),
            "float" => value
                .parse::<f32>()
                .ok()
                .filter(|value| value.is_finite())
                .map(Self::Float)
                .ok_or_else(invalid),
            "double" => value
                .parse::<f64>()
                .ok()
                .filter(|value| value.is_finite())
                .map(Self::Double)
                .ok_or_else(invalid),
            "id" => value.parse().map(Self::Id).map_err(|_| invalid()),
            "string" => Ok(Self::String(value.into())),
            _ => Err(format!("unsupported scalar type {value_type}")),
        }
    }

    pub fn type_name(&self) -> &'static str {
        match self {
            Self::Bool(_) => "bool",
            Self::Int(_) => "int",
            Self::Long(_) => "long",
            Self::Float(_) => "float",
            Self::Double(_) => "double",
            Self::Id(_) => "id",
            Self::String(_) => "string",
        }
    }

    pub fn value_text(&self) -> String {
        match self {
            Self::Bool(value) => value.to_string(),
            Self::Int(value) => value.to_string(),
            Self::Long(value) => value.to_string(),
            Self::Float(value) => value.to_string(),
            Self::Double(value) => value.to_string(),
            Self::Id(value) => value.to_string(),
            Self::String(value) => value.clone(),
        }
    }
}

/// Typed uses of the existing local RTC control interface.
#[derive(Clone, Debug, PartialEq)]
pub enum RtcCommand {
    Status,
    Groups,
    Properties {
        graph: String,
    },
    PropertyGeneration {
        graph: String,
        node: String,
    },
    ParameterGeneration {
        graph: String,
        node: String,
    },
    SessionStart,
    SessionStop,
    StartGroup {
        group: String,
    },
    StopGroup {
        group: String,
    },
    Reset,
    PropertiesSet {
        /// Present only for a first close after recovery release.
        guard: Option<Box<RecoveryClose>>,
        graph: String,
        values: BTreeMap<String, RtcScalar>,
    },
    Parameter {
        graph: String,
        parameter: String,
        element_type: String,
        dimensions: Vec<u32>,
        schema: String,
        path: String,
    },
}

impl RtcCommand {
    pub(crate) fn lifecycle_available_in(&self, state: Option<RtcState>) -> bool {
        match self {
            Self::SessionStart | Self::Reset => state == Some(RtcState::Ready),
            Self::SessionStop => state == Some(RtcState::Running),
            _ => true,
        }
    }

    /// Whether this command could alter RTC state after transport submission.
    pub fn is_mutation(&self) -> bool {
        !matches!(
            self,
            Self::Status
                | Self::Groups
                | Self::Properties { .. }
                | Self::PropertyGeneration { .. }
                | Self::ParameterGeneration { .. }
        )
    }
}

/// Operator actions shown in the RTC Session panel.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SessionControl {
    Start,
    Stop,
    Reset,
    Refresh,
}

impl SessionControl {
    pub const ALL: [Self; 4] = [Self::Start, Self::Stop, Self::Reset, Self::Refresh];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Start => "Start",
            Self::Stop => "Stop",
            Self::Reset => "Reset",
            Self::Refresh => "Refresh",
        }
    }

    pub const fn command(self) -> RtcCommand {
        match self {
            Self::Start => RtcCommand::SessionStart,
            Self::Stop => RtcCommand::SessionStop,
            Self::Reset => RtcCommand::Reset,
            Self::Refresh => RtcCommand::Status,
        }
    }

    pub fn available_in(self, state: Option<RtcState>) -> bool {
        self.command().lifecycle_available_in(state)
    }
}

/// Identity of one local request in one client connection generation.
#[derive(Clone, Debug, PartialEq)]
pub struct RtcRequest {
    pub id: String,
    pub generation: u64,
    pub session_id: Option<String>,
    pub command: RtcCommand,
}

/// RTC lifecycle state reported by the owner, never inferred from PipeWire.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RtcState {
    Offline,
    Configuring,
    Ready,
    Running,
    Fault,
}

/// State of one declared execution group.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RtcGroupState {
    Stopped,
    Running,
}

/// Requested and active generations are independent observations.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RtcGeneration {
    pub requested: u64,
    pub active: Option<u64>,
}

/// Owner-reported result of an accepted command.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RtcOutcome {
    Observed,
    Requested,
    Completed,
    Submitted,
    Active,
}

/// A typed owner result; absent observations remain absent.
#[derive(Clone, Debug, PartialEq)]
pub enum RtcResult {
    Status {
        lifecycle_state: RtcState,
        running: bool,
        owned_nodes: u64,
        owned_links: u64,
        discarded_buffers: u64,
    },
    Groups(BTreeMap<String, RtcGroupState>),
    Properties {
        graph: String,
        values: BTreeMap<String, RtcScalar>,
    },
    PropertyGeneration {
        graph: String,
        node: String,
        generation: RtcGeneration,
    },
    ParameterGeneration {
        graph: String,
        node: String,
        generation: RtcGeneration,
    },
    Group {
        group: String,
        requested: RtcGroupState,
        observed: Option<RtcGroupState>,
    },
    Session {
        state: RtcState,
    },
    PropertiesSet {
        graph: String,
        generations: BTreeMap<String, Option<RtcGeneration>>,
        active_adoption_observed: bool,
    },
    Parameter {
        graph: String,
        parameter: String,
        generation: Option<RtcGeneration>,
        active_adoption_observed: bool,
    },
}

/// A rejected request is distinct from a response whose outcome is unknown.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RtcRejection {
    pub field: String,
    pub message: String,
}

impl RtcRejection {
    pub(crate) fn before_send(&self) -> bool {
        matches!(
            self.field.as_str(),
            "control.before_send" | "bridge.before_send"
        )
    }

    fn label(&self, accepted: bool) -> &'static str {
        if self.before_send() {
            "Not submitted"
        } else if accepted {
            "Accepted operation failed"
        } else {
            "Rejected by owner"
        }
    }

    /// An accepted write can take effect even if its completion reports failure.
    pub fn write_failure(&self, accepted: bool) -> String {
        let advice = if accepted && !self.before_send() {
            ". Read back the current value before resubmitting"
        } else {
            ""
        };
        format!("{}: {}{advice}", self.label(accepted), self.message)
    }
}

/// One validated response from the local owner.
#[derive(Clone, Debug, PartialEq)]
pub struct RtcReply {
    /// Native Completion accepted the request; native Rejection proved no effects.
    pub accepted: Option<bool>,
    pub id: String,
    pub session_id: Option<String>,
    pub state: Option<RtcState>,
    pub response: Result<(RtcOutcome, RtcResult), RtcRejection>,
}

/// Native adapter event, also usable by deterministic simulated clients.
#[derive(Clone, Debug, PartialEq)]
pub enum RtcEvent {
    /// The selected control transport was lost, independently of any request.
    ConnectionLost {
        generation: u64,
        detail: String,
    },
    Reply {
        generation: u64,
        reply: RtcReply,
    },
    Unknown {
        generation: u64,
        id: String,
        detail: String,
    },
    /// No owner request was sent; the selected native connection is retired.
    NotSent {
        generation: u64,
        id: String,
        detail: String,
    },
}

/// Last resolved command, including its request identity and outcome.
#[derive(Clone, Debug, PartialEq)]
pub enum RtcLastOutcome {
    Accepted {
        request: RtcRequest,
        outcome: RtcOutcome,
        result: RtcResult,
    },
    Rejected {
        accepted: bool,
        request: RtcRequest,
        rejection: RtcRejection,
    },
    Unknown {
        request: RtcRequest,
        detail: String,
    },
}

/// Owned RTC observations for the currently observed session.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RtcSnapshot {
    pub connected: bool,
    pub generation: u64,
    pub session_id: Option<String>,
    pub fresh_status: bool,
    pub state: Option<RtcState>,
    pub status: Option<RtcResult>,
    pub groups: Option<BTreeMap<String, RtcGroupState>>,
    pub properties: BTreeMap<String, BTreeMap<String, RtcScalar>>,
    pub property_generations: BTreeMap<(String, String), RtcGeneration>,
    pub parameter_generations: BTreeMap<(String, String), RtcGeneration>,
    pub pending: Option<RtcRequest>,
    /// Client-originated background read; never part of the native request.
    pub pending_observation: bool,
    pub last: Option<RtcLastOutcome>,
    pub history: Vec<RtcLastOutcome>,
    pub retired_outcomes: u64,
}

impl RtcState {
    /// Lifecycle label shared by the status strip and session panel.
    pub fn label(self) -> &'static str {
        match self {
            RtcState::Offline => "Offline",
            RtcState::Configuring => "Configuring",
            RtcState::Ready => "Ready",
            RtcState::Running => "Running",
            RtcState::Fault => "Fault",
        }
    }
}

impl RtcSnapshot {
    /// Only fresh owner status can report lifecycle.
    pub fn session_status(&self) -> &'static str {
        if !self.connected {
            "Disconnected"
        } else if !self.fresh_status {
            "Status stale · Refresh required"
        } else {
            self.state.map_or("State unknown", RtcState::label)
        }
    }

    /// Read-only session identity and current status counters.
    pub fn session_rows(&self) -> Vec<(&'static str, String)> {
        let mut rows = vec![(
            "Session",
            self.session_id
                .as_deref()
                .unwrap_or("Not observed")
                .to_owned(),
        )];
        if self.fresh_status
            && self.connected
            && let Some(RtcResult::Status {
                owned_nodes,
                owned_links,
                discarded_buffers,
                ..
            }) = &self.status
        {
            rows.extend([
                ("Owned nodes", owned_nodes.to_string()),
                ("Owned links", owned_links.to_string()),
                ("Discarded buffers", discarded_buffers.to_string()),
            ]);
        }
        rows
    }

    /// Graph reads are rejected in Fault. Polling them would invalidate
    /// the owner status needed to display the fault.
    pub fn graph_refresh_allowed(&self) -> bool {
        self.connected && self.fresh_status && self.state != Some(RtcState::Fault)
    }

    /// Find the outcome of this exact request, including the latest read when omitted from history.
    pub fn request_outcome(&self, request: &RtcRequest) -> Option<&RtcLastOutcome> {
        self.last
            .iter()
            .chain(self.history.iter().rev())
            .find(|outcome| request_history::request(outcome) == request)
    }
}

/// Deterministic RTC state model; only one request may be pending.
mod model;
pub use model::RtcModel;
mod refresh;
/// Frontend-neutral labels and details for local request history.
pub mod request_history;
pub use refresh::RtcRefresh;
pub mod simulated;
#[cfg(test)]
mod tests;

mod adapter;
pub use adapter::{RtcAdapter, RtcAdapterEvent, RtcAdapterRequest, RtcCapabilities};

mod updates;
pub use updates::{UpdateBatch, UpdateProgress, transaction_graph};

mod correction_loops;
pub use correction_loops::{
    CorrectionLoops, LoopAction, LoopIntent, RecoveryClose, background_read,
};
pub(crate) use correction_loops::{observed_loop, request_matches};
