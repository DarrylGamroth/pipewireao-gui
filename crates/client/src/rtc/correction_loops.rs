//! Owner observations and command decisions for configured correction loops.

use std::collections::BTreeMap;

use super::{RtcCommand, RtcRequest, RtcScalar, RtcSnapshot, RtcState};
use crate::operator_view::CorrectionLoopBinding;

mod recovery;
use recovery::Recovery;

/// Observed preconditions for one first Close after a recovery release.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RecoveryClose {
    pub owner_instance: i64,
    pub request_token: i64,
    pub recovery_generation: i64,
    pub release_generation: i64,
    /// All controllers in the owner's order, including unselected peers.
    pub controllers: Vec<(String, i64)>,
}

impl RecoveryClose {
    /// Check the session wire bounds before transporting the proof.
    pub fn validate(&self) -> Result<(), String> {
        if self.owner_instance <= 0
            || self.request_token <= 0
            || self.recovery_generation <= 0
            || self.release_generation <= 0
            || !(1..=16).contains(&self.controllers.len())
        {
            return Err(
                "Recovery close identity, release or controller scope is incomplete".into(),
            );
        }
        for (i, (name, generation)) in self.controllers.iter().enumerate() {
            if *generation < 0
                || name.is_empty()
                || name.len() > 128
                || !name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
                || self.controllers[..i].iter().any(|(other, _)| other == name)
            {
                return Err("Invalid recovery close controller or generation".into());
            }
        }
        Ok(())
    }
}

/// Exact recovery proof captured by a deliberate operator intent.
#[derive(Clone, Debug, PartialEq)]
pub enum LoopIntent {
    /// Open or close the configured correction loop.
    Set(bool),
    /// Close only under the exact recovery release selected by the operator.
    GuardedClose(Box<RecoveryClose>),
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
                        .map(|guard| guard.map_or(LoopIntent::Set(true), LoopIntent::GuardedClose))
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
        let (closed, guard) = match intent {
            LoopIntent::Set(closed) => (*closed, None),
            LoopIntent::GuardedClose(proof) => (true, Some(proof.clone())),
            _ => return self.recovery_command(&binding.clone(), intent, snapshot, now_ns),
        };
        if closed && self.validate_correction_close(binding, snapshot, now_ns)? != guard {
            return Err("Recovery close evidence changed. Select Close again.".into());
        }
        Ok(RtcCommand::PropertiesSet {
            guard,
            graph: binding.graph.clone(),
            values: [(binding.property.clone(), RtcScalar::Bool(closed))].into(),
        })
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
    let RtcCommand::PropertiesSet { graph, values, .. } = &request.command else {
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
