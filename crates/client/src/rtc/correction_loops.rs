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

    /// Candidate intents in display order, subject to command validation.
    pub fn intents(
        &self,
        binding: &CorrectionLoopBinding,
        snapshot: &RtcSnapshot,
    ) -> Vec<(&'static str, LoopIntent)> {
        let mut intents = Vec::new();
        if let Some(closed) = self.closed(binding, snapshot) {
            intents.push((
                if closed { "Open" } else { "Close" },
                LoopIntent::Set(!closed),
            ));
        }
        if let Some(intent) = self.reconciliation_intent(binding, snapshot) {
            intents.push(("Reconcile", intent));
        }
        if let Some(intent) = self.recovery_intent(binding, snapshot, false) {
            intents.push((
                self.recovery_reset_label(binding).unwrap_or("Reset"),
                intent,
            ));
        }
        if let Some(intent) = self.recovery_intent(binding, snapshot, true) {
            intents.push(("Release hold", intent));
        }
        intents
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
        self.recovery.get(id)?.label(now_ns)
    }

    pub(crate) fn recovery_advertised(&self, id: &str) -> bool {
        self.recovery.get(id).is_some_and(Recovery::advertised)
    }

    pub(crate) fn supersedes_request(&self, id: &str, request: &str) -> bool {
        self.recovery
            .get(id)
            .is_some_and(|proof| proof.supersedes_request(request))
    }
}

pub(crate) fn background_read(snapshot: &RtcSnapshot) -> bool {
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
