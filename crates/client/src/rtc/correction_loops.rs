//! Owner observations and command decisions for configured correction loops.

use std::collections::BTreeMap;

use super::{RtcCommand, RtcRequest, RtcScalar, RtcSnapshot, RtcState};
use crate::operator_view::CorrectionLoopBinding;

mod recovery;
use recovery::Recovery;

/// Exact recovery proof captured by a deliberate operator intent.
#[derive(Clone, Debug, PartialEq)]
pub enum LoopIntent {
    /// Open or close the configured correction loop.
    Set(bool),
    /// Reconcile existing owner evidence without a mutation.
    Reconcile {
        /// Exact owner incarnation.
        owner: i64,
        /// Observed owner request token.
        token: i64,
        /// Requested native property generation.
        native: u64,
        /// Owner recovery generation.
        recovery: u64,
        /// Active correction-loop generation.
        controller: u64,
    },
    /// Restore the command reference through the existing owner operation.
    Restore {
        /// Exact owner incarnation.
        owner: i64,
        /// Observed owner request token.
        token: i64,
    },
    /// Release the matching held reference while keeping the loop open.
    Release {
        /// Exact owner incarnation.
        owner: i64,
        /// Observed owner request token.
        token: i64,
    },
}
/// An operator action and the proof or explanation supplied by the RTC model.
pub struct LoopAction {
    pub label: &'static str,
    pub help: &'static str,
    pub intent: Result<LoopIntent, String>,
}

/// RTC evidence for the configured correction loops of one selected session.
#[derive(Clone, Default)]
pub struct CorrectionLoops {
    bindings: Vec<CorrectionLoopBinding>,
    session: Option<(u64, String)>,
    pub(crate) session_matches: bool,
    pub(crate) updates_pending: bool,
    pub(crate) lifecycle_controls_disabled: bool,
    recovery: BTreeMap<String, Recovery>,
    pub(crate) now_ns: Option<u64>,
}

impl CorrectionLoops {
    /// Retire proof when the RTC session changes or disconnects.
    pub fn update_session(&mut self, snapshot: &RtcSnapshot) -> bool {
        let session = snapshot
            .session_id
            .as_ref()
            .map(|id| (snapshot.generation, id.clone()));
        let changed = session != self.session || !snapshot.connected;
        if changed {
            self.recovery.clear();
        }
        self.session = session;
        changed
    }

    /// Update configured bindings and whether actions are currently available.
    /// Returns whether the bindings changed and retired existing proof.
    pub fn configure(
        &mut self,
        bindings: &[CorrectionLoopBinding],
        session_matches: bool,
        updates_pending: bool,
    ) -> bool {
        let changed = self.bindings != bindings;
        if changed {
            self.bindings = bindings.to_vec();
            self.recovery.clear();
        }
        self.session_matches = session_matches;
        self.updates_pending = updates_pending;
        changed
    }

    /// Configured correction loops, in declaration order.
    pub fn bindings(&self) -> &[CorrectionLoopBinding] {
        &self.bindings
    }

    /// The current owner-observed closed property of this configured loop.
    pub fn closed(&self, binding: &CorrectionLoopBinding, snapshot: &RtcSnapshot) -> Option<bool> {
        observed_loop(binding, snapshot, self.session_matches)
    }

    /// Present controls in operator order. Revalidate resolved intents at dispatch.
    pub fn actions(
        &self,
        binding: &CorrectionLoopBinding,
        snapshot: &RtcSnapshot,
    ) -> impl Iterator<Item = LoopAction> + use<> {
        let closed = self.closed(binding, snapshot);
        let available = closed.is_some()
            && snapshot.state == Some(RtcState::Running)
            && !self.updates_pending
            && (snapshot.pending.is_none() || background_read(snapshot));
        let unavailable = || "Requires a running RTC and fresh matching loop observations".into();
        let primary = if closed == Some(true) {
            LoopAction {
                label: "Open",
                help: "Hold correction and controller state.",
                intent: available
                    .then_some(LoopIntent::Set(false))
                    .ok_or_else(unavailable),
            }
        } else if let Some(intent) = self
            .recovery_intent(binding, snapshot, true)
            .filter(|_| available)
        {
            LoopAction {
                label: "Release hold",
                help: "Release the reference hold for manual edits and leave the loop open.",
                intent: Ok(intent),
            }
        } else if let Some(intent) = self
            .reconciliation_intent(binding, snapshot)
            .filter(|_| available)
        {
            LoopAction {
                label: "Reconcile",
                help: "Qualify the existing held reference and leave the loop open.",
                intent: Ok(intent),
            }
        } else {
            LoopAction {
                label: "Close",
                help: "Resume correction after owner readiness checks.",
                intent: if available {
                    self.validate_correction_close(binding, snapshot, self.now_ns)
                        .map(|()| LoopIntent::Set(true))
                } else {
                    Err(unavailable())
                },
            }
        };
        let reset = (!self.lifecycle_controls_disabled && self.now_ns.is_some())
            .then(|| self.recovery_reset_label(binding))
            .flatten()
            .map(|label| LoopAction {
                label,
                help: "Open the loop and clear accumulated correction. Preserve flats and offsets.",
                intent: self
                    .recovery_intent(binding, snapshot, false)
                    .filter(|_| available)
                    .ok_or_else(|| "Requires a verified owner with no pending recovery".into()),
            });
        std::iter::once(primary).chain(reset)
    }

    /// Resolve an intent against the current session and recovery evidence.
    pub fn resolve_loop_intent(
        &mut self,
        id: &str,
        intent: &LoopIntent,
        snapshot: &RtcSnapshot,
        now_ns: Option<u64>,
    ) -> Result<RtcCommand, String> {
        let binding = self
            .bindings
            .iter()
            .find(|binding| binding.id == id)
            .ok_or("Correction loop is not configured")?;
        if self.updates_pending
            || snapshot.pending.is_some()
            || snapshot.state != Some(RtcState::Running)
            || self.closed(binding, snapshot).is_none()
        {
            return Err("Fresh matching correction-loop observation is required".into());
        }
        if let LoopIntent::Set(closed) = *intent {
            if closed {
                self.validate_correction_close(binding, snapshot, now_ns)?;
            }
            return Ok(RtcCommand::PropertiesSet {
                graph: binding.graph.clone(),
                values: [(binding.property.clone(), RtcScalar::Bool(closed))].into(),
            });
        }
        self.recovery_command(&binding.clone(), intent, snapshot, now_ns)
    }

    /// Recovery status from owner observations for the selected loop.
    pub fn recovery_label(&self, id: &str, now_ns: u64) -> Option<(&str, &str)> {
        self.recovery
            .get(id)
            .filter(|proof| proof.advertised())?
            .label(now_ns)
    }

    pub(crate) fn supersedes_request(&self, id: &str, request: &str) -> bool {
        self.recovery
            .get(id)
            .is_some_and(|proof| proof.supersedes_request(request))
    }
}

/// Whether the in-flight request is a client-initiated read-only observation.
pub fn background_read(snapshot: &RtcSnapshot) -> bool {
    snapshot.pending_observation
        && snapshot
            .pending
            .as_ref()
            .is_some_and(|request| !request.command.is_mutation())
}

pub(crate) fn observed_loop(
    binding: &CorrectionLoopBinding,
    snapshot: &RtcSnapshot,
    session_matches: bool,
) -> Option<bool> {
    if !session_matches
        || !snapshot.connected
        || !snapshot.fresh_status
        || snapshot.session_id.is_none()
    {
        return None;
    }
    match snapshot
        .properties
        .get(&binding.graph)?
        .get(&binding.property)?
    {
        RtcScalar::Bool(closed) => Some(*closed),
        _ => None,
    }
}

// Scope only current-owner mutations to an exact declared loop. A graph alone is insufficient.
pub(crate) fn request_matches(
    binding: &CorrectionLoopBinding,
    snapshot: &RtcSnapshot,
    request: &RtcRequest,
) -> bool {
    if !snapshot.connected
        || snapshot.session_id.is_none()
        || request.generation != snapshot.generation
        || request.session_id != snapshot.session_id
    {
        return false;
    }
    let RtcCommand::PropertiesSet { graph, values } = &request.command else {
        return false;
    };
    if graph != &binding.graph {
        return false;
    }
    values.contains_key(&binding.property)
        || (values.keys().any(|key| matches!(key.as_str(),
            "pipewireao-recovery:request-token" | "pipewireao-recovery:release-token"))
            && snapshot.properties.get(graph).is_some_and(|props| {
                let matches = |key: &str| props.get(key).is_some_and(
                    |controller| matches!(controller, RtcScalar::String(node) if binding.property == format!("{node}:closed")));
                match props.get("pipewireao-recovery:version") {
                    Some(RtcScalar::Int(2)) => matches!(props.get("pipewireao-recovery:controller-count"),
                        Some(RtcScalar::Int(count @ 1..=16)) if (1..=*count)
                            .any(|i| matches(&format!("pipewireao-recovery:controller-{i}")))),
                    _ => matches("pipewireao-recovery:controller"),
                }
            }))
}
