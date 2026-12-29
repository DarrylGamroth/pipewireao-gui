//! Map RTC loop intents to panel actions and present host-evaluated choices.

use super::*;
use crate::{rtc::LoopIntent, rtc_bridge::LoopControl};

impl RtcPanelAction {
    fn loop_intent(&self, snapshot: &RtcSnapshot) -> Option<(&CorrectionLoopBinding, LoopIntent)> {
        let (binding, generation, session_id, intent) = match self {
            Self::SetCorrectionLoop {
                binding,
                generation,
                session_id,
                closed,
                guard,
            } => (
                binding,
                generation,
                session_id,
                match guard {
                    Some(proof) if *closed => LoopIntent::GuardedClose(proof.clone()),
                    Some(_) => return None,
                    None => LoopIntent::Set(*closed),
                },
            ),
            Self::ReconcileRecovery {
                binding,
                generation,
                session_id,
                owner_instance,
                request_token,
                native_generation,
                recovery_generation,
                loop_generation,
            } => (
                binding,
                generation,
                session_id,
                LoopIntent::Reconcile {
                    owner: *owner_instance,
                    token: *request_token,
                    native: *native_generation,
                    recovery: *recovery_generation,
                    controller: *loop_generation,
                },
            ),
            Self::RestoreReference {
                binding,
                generation,
                session_id,
                owner_instance,
                request_token,
            } => (
                binding,
                generation,
                session_id,
                LoopIntent::Restore {
                    owner: *owner_instance,
                    token: *request_token,
                },
            ),
            Self::AllowCorrectionClose {
                binding,
                generation,
                session_id,
                owner_instance,
                request_token,
            } => (
                binding,
                generation,
                session_id,
                LoopIntent::Release {
                    owner: *owner_instance,
                    token: *request_token,
                },
            ),
            _ => return None,
        };
        (*generation == snapshot.generation && snapshot.session_id.as_ref() == Some(session_id))
            .then_some((binding, intent))
    }

    pub(super) fn from_loop_intent(
        binding: &CorrectionLoopBinding,
        snapshot: &RtcSnapshot,
        intent: LoopIntent,
    ) -> Option<Self> {
        let generation = snapshot.generation;
        let session_id = snapshot.session_id.clone()?;
        let binding = binding.clone();
        Some(match intent {
            LoopIntent::Reconcile {
                owner,
                token,
                native,
                recovery,
                controller,
            } => Self::ReconcileRecovery {
                binding,
                generation,
                session_id,
                owner_instance: owner,
                request_token: token,
                native_generation: native,
                recovery_generation: recovery,
                loop_generation: controller,
            },
            LoopIntent::Restore { owner, token } => Self::RestoreReference {
                binding,
                generation,
                session_id,
                owner_instance: owner,
                request_token: token,
            },
            LoopIntent::Release { owner, token } => Self::AllowCorrectionClose {
                binding,
                generation,
                session_id,
                owner_instance: owner,
                request_token: token,
            },
            LoopIntent::GuardedClose(proof) => Self::SetCorrectionLoop {
                binding,
                generation,
                session_id,
                closed: true,
                guard: Some(proof),
            },
            LoopIntent::Set(closed) => Self::SetCorrectionLoop {
                guard: None,
                binding,
                generation,
                session_id,
                closed,
            },
        })
    }
}

impl RtcPanel {
    /// Install host-evaluated presentation. Browser time is never used as proof.
    pub fn set_remote_loop_controls(&mut self, controls: Option<Vec<LoopControl>>) {
        self.remote_loops = controls;
    }

    /// Resolve a configured loop intent using the shared RTC model.
    pub fn resolve_loop_intent(
        &mut self,
        id: &str,
        intent: &LoopIntent,
        snapshot: &RtcSnapshot,
        now_ns: Option<u64>,
    ) -> Result<RtcCommand, String> {
        self.loops.resolve_loop_intent(id, intent, snapshot, now_ns)
    }

    /// Resolve a desktop panel action through the shared RTC model.
    pub fn resolve_loop_action(
        &mut self,
        action: &RtcPanelAction,
        snapshot: &RtcSnapshot,
        now_ns: Option<u64>,
    ) -> Result<RtcCommand, String> {
        let (binding, intent) = action
            .loop_intent(snapshot)
            .ok_or("Correction loop action or session changed")?;
        if !self.loops.bindings().contains(binding) {
            return Err("Correction loop is not configured".into());
        }
        self.resolve_loop_intent(&binding.id, &intent, snapshot, now_ns)
    }

    #[cfg(test)]
    pub(crate) fn recovery_action(
        &self,
        binding: &CorrectionLoopBinding,
        snapshot: &RtcSnapshot,
        release: bool,
    ) -> Option<RtcPanelAction> {
        let intent = self.loops.recovery_intent(binding, snapshot, release)?;
        RtcPanelAction::from_loop_intent(binding, snapshot, intent)
    }

    #[cfg(test)]
    pub(crate) fn reconciliation_action(
        &self,
        binding: &CorrectionLoopBinding,
        snapshot: &RtcSnapshot,
    ) -> Option<RtcPanelAction> {
        let intent = self.loops.reconciliation_intent(binding, snapshot)?;
        RtcPanelAction::from_loop_intent(binding, snapshot, intent)
    }

    pub(super) fn recovery_intent_current(
        &self,
        action: &RtcPanelAction,
        snapshot: &RtcSnapshot,
    ) -> bool {
        action
            .loop_intent(snapshot)
            .is_some_and(|(binding, intent)| {
                self.loops
                    .recovery_intent_current(binding, &intent, snapshot)
            })
    }
}
