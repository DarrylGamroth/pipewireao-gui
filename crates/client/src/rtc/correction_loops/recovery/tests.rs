use super::*;
use crate::view_panel::{RtcPanel, RtcPanelAction};
use crate::{
    rtc::{RtcEvent, RtcModel, RtcOutcome, RtcReply},
    rtc_bridge::LoopControl,
    test_ui::HeadlessContext as _,
};

struct Owner {
    panel: RtcPanel,
    model: RtcModel,
    binding: CorrectionLoopBinding,
    values: BTreeMap<String, RtcScalar>,
    now: u64,
    lifecycle: RtcState,
}
impl Owner {
    fn new() -> Self {
        let binding = CorrectionLoopBinding {
            id: "correction".into(),
            title: "Correction".into(),
            graph: "science".into(),
            property: "controller:closed".into(),
        };
        let mut panel = RtcPanel::default();
        panel.update_correction_loops(std::slice::from_ref(&binding), true, false);
        let mut model = RtcModel::new();
        model.connect();
        let values = [
            ("pipewireao-recovery:version", RtcScalar::Int(1)),
            (
                "pipewireao-recovery:controller",
                RtcScalar::String("controller".into()),
            ),
            (
                "pipewireao-recovery:state",
                RtcScalar::String("idle".into()),
            ),
            ("pipewireao-recovery:request-token", RtcScalar::Long(7)),
            ("pipewireao-recovery:release-token", RtcScalar::Long(0)),
            (
                "pipewireao-recovery:requested-generation",
                RtcScalar::Long(8),
            ),
            ("pipewireao-recovery:active-generation", RtcScalar::Long(8)),
            (
                "pipewireao-recovery:recovery-generation",
                RtcScalar::Long(2),
            ),
            (
                "pipewireao-recovery:closure-inhibited",
                RtcScalar::Bool(false),
            ),
            ("pipewireao-recovery:close-guarded", RtcScalar::Bool(false)),
            (
                "pipewireao-recovery:reference-reached",
                RtcScalar::Bool(false),
            ),
            (
                "pipewireao-recovery:observation-sequence",
                RtcScalar::Long(40),
            ),
            (
                "pipewireao-recovery:observation-monotonic-nanoseconds",
                RtcScalar::Long(1_000_000_000),
            ),
            (
                "pipewireao-recovery:reference-timeout-ms",
                RtcScalar::Int(100),
            ),
            ("pipewireao.correction-control.version", RtcScalar::Int(1)),
            (
                "pipewireao.correction-control.owner-instance",
                RtcScalar::Long(501),
            ),
            (
                "pipewireao.correction-control.controller:closed.state",
                RtcScalar::String("Closed".into()),
            ),
            (
                "pipewireao.correction-control.controller:closed.fault",
                RtcScalar::String(String::new()),
            ),
            (
                "pipewireao.correction-control.controller:closed.requested",
                RtcScalar::Bool(true),
            ),
            (
                "pipewireao.run-control.actual-state",
                RtcScalar::String("running".into()),
            ),
            ("controller:closed", RtcScalar::Bool(true)),
            ("controller:requested-generation", RtcScalar::Long(3)),
            ("controller:active-generation", RtcScalar::Long(3)),
        ]
        .into_iter()
        .map(|(name, value)| (name.into(), value))
        .collect();
        let mut owner = Self {
            panel,
            model,
            binding,
            values,
            now: 1_000_000_000,
            lifecycle: RtcState::Running,
        };
        owner.status();
        owner.read();
        owner
    }
    fn reply(&mut self, command: RtcCommand, result: RtcResult, observation: bool) {
        let request = if observation {
            self.model.request_observation(command)
        } else {
            self.model.request(command)
        }
        .unwrap();
        self.model.apply(RtcEvent::Reply {
            generation: request.generation,
            reply: RtcReply {
                accepted: Some(true),
                id: request.id,
                session_id: Some("session-a".into()),
                state: Some(self.lifecycle),
                response: Ok((RtcOutcome::Observed, result)),
            },
        });
        let snapshot = self.model.snapshot();
        self.panel.update(&snapshot);
        self.panel.update_recovery(&snapshot, Some(self.now));
    }
    fn status(&mut self) {
        self.reply(
            RtcCommand::Status,
            RtcResult::Status {
                lifecycle_state: self.lifecycle,
                running: self.lifecycle == RtcState::Running,
                owned_nodes: 1,
                owned_links: 2,
                discarded_buffers: 0,
            },
            true,
        );
    }
    fn read(&mut self) {
        self.reply(
            RtcCommand::Properties {
                graph: self.binding.graph.clone(),
            },
            RtcResult::Properties {
                graph: self.binding.graph.clone(),
                values: self.values.clone(),
            },
            true,
        );
    }
    fn running(&mut self, running: bool) {
        self.lifecycle = if running {
            RtcState::Running
        } else {
            RtcState::Ready
        };
        self.set(
            "pipewireao.run-control.actual-state",
            RtcScalar::String(if running { "running" } else { "stopped" }.into()),
        );
        self.status();
        self.read();
    }
    fn set(&mut self, name: &str, value: RtcScalar) {
        self.values.insert(name.into(), value);
    }
    fn long(&mut self, name: &str, value: i64) {
        self.set(name, RtcScalar::Long(value));
    }
    fn state(&mut self, state: &str) {
        self.set("pipewireao-recovery:state", RtcScalar::String(state.into()));
    }
    fn action(&self, release: bool) -> Option<RtcPanelAction> {
        self.panel
            .recovery_action(&self.binding, &self.model.snapshot(), release)
    }
    fn command(&mut self, action: &RtcPanelAction) -> Result<RtcCommand, String> {
        self.panel
            .resolve_loop_action(action, &self.model.snapshot(), Some(self.now))
    }
    fn ack(&mut self, command: RtcCommand, requested: u64) {
        self.reply(
            command,
            RtcResult::PropertiesSet {
                graph: self.binding.graph.clone(),
                generations: [(
                    NODE.into(),
                    Some(RtcGeneration {
                        requested,
                        active: Some(requested - 1),
                    }),
                )]
                .into(),
                active_adoption_observed: false,
            },
            false,
        );
    }
    fn request(&mut self) {
        let action = self.action(false).unwrap();
        let command = self.command(&action).unwrap();
        assert_eq!(
            command,
            RtcCommand::PropertiesSet {
                guard: None,
                graph: "science".into(),
                values: [(format!("{PREFIX}request-token"), RtcScalar::Long(8))].into()
            }
        );
        assert!(
            self.command(&action).is_err(),
            "never replay a submitted intent"
        );
        self.ack(command, 9);
        self.long("pipewireao-recovery:request-token", 8);
        self.long("pipewireao-recovery:requested-generation", 9);
        self.long("controller:requested-generation", 4);
        self.set(
            "pipewireao-recovery:closure-inhibited",
            RtcScalar::Bool(true),
        );
        self.set(
            "pipewireao.correction-control.controller:closed.requested",
            RtcScalar::Bool(false),
        );
        self.set(
            "pipewireao.correction-control.controller:closed.state",
            RtcScalar::String("Opening".into()),
        );
        self.state("pending");
        self.read();
        assert!(
            self.action(true).is_none(),
            "old scientific generation is still active"
        );
    }
    fn applied(&mut self) {
        self.long("pipewireao-recovery:active-generation", 9);
        self.long("pipewireao-recovery:recovery-generation", 3);
        self.long("controller:active-generation", 4);
        self.set("controller:closed", RtcScalar::Bool(false));
        self.set(
            "pipewireao.correction-control.controller:closed.state",
            RtcScalar::String("Open".into()),
        );
        self.state("applied");
    }
    fn reference(&mut self, sequence: i64) {
        self.now += 1_000_000;
        self.applied();
        self.set(
            "pipewireao-recovery:reference-reached",
            RtcScalar::Bool(true),
        );
        self.long("pipewireao-recovery:observation-sequence", sequence);
        self.long(
            "pipewireao-recovery:observation-monotonic-nanoseconds",
            self.now as i64,
        );
        self.read();
    }
    fn holding(&mut self) {
        self.request();
        self.reference(41);
        assert!(self.action(true).is_none());
        self.reference(42);
        assert!(self.action(true).is_some());
    }
    fn release(&mut self) {
        let action = self.action(true).unwrap();
        let command = self.command(&action).unwrap();
        assert_eq!(
            command,
            RtcCommand::PropertiesSet {
                guard: None,
                graph: "science".into(),
                values: [(format!("{PREFIX}release-token"), RtcScalar::Long(3))].into()
            },
            "release names scientific generation, not native generation9"
        );
        assert!(self.command(&action).is_err());
        self.acknowledge_release(command);
    }
    fn acknowledge_release(&mut self, command: RtcCommand) {
        self.ack(command, 10);
        self.long("pipewireao-recovery:release-token", 3);
        self.long("pipewireao-recovery:requested-generation", 10);
        self.state("release_pending");
        self.read();
        assert!(!self.can_close());
    }
    fn release_applied(&mut self) {
        self.long("pipewireao-recovery:active-generation", 10);
        self.set(
            "pipewireao-recovery:closure-inhibited",
            RtcScalar::Bool(false),
        );
        self.set("pipewireao-recovery:close-guarded", RtcScalar::Bool(true));
        self.state("released");
    }
    fn released(&mut self) {
        self.now += 1_000_000;
        self.release_applied();
        let sequence = match self.values["pipewireao-recovery:observation-sequence"] {
            RtcScalar::Long(value) => value + 1,
            _ => unreachable!(),
        };
        self.long("pipewireao-recovery:observation-sequence", sequence);
        self.long(
            "pipewireao-recovery:observation-monotonic-nanoseconds",
            self.now as i64,
        );
        self.read();
    }
    fn can_close(&self) -> bool {
        self.panel
            .loops
            .validate_correction_close(&self.binding, &self.model.snapshot(), Some(self.now))
            .is_ok()
    }
}

#[test]
fn stopped_owner_readback_does_not_latch_a_recovery_fault() {
    let mut owner = Owner::new();
    assert!(owner.action(false).is_some());
    assert!(owner.can_close());
    owner.running(false);
    assert!(owner.action(false).is_none());
    assert!(!owner.can_close());
    owner.running(true);
    assert!(
        owner.action(false).is_some(),
        "same-owner restart restores readiness"
    );
    assert!(owner.can_close());
}

#[test]
fn held_recovery_restart_requires_new_reference_and_explicit_release() {
    let mut owner = Owner::new();
    owner.holding();
    owner.running(false);
    assert_eq!(
        owner
            .panel
            .loops
            .recovery_label(&owner.binding.id, owner.now)
            .unwrap()
            .0,
        "Recovery paused"
    );
    assert!(owner.action(true).is_none());
    assert!(!owner.can_close());
    owner.running(true);
    assert!(
        owner.action(true).is_none(),
        "cached pre-stop reference cannot release"
    );
    owner.reference(43);
    assert!(owner.action(false).is_none(), "restore is not replayed");
    assert!(owner.action(true).is_some());
    assert!(!owner.can_close());
    owner.release();
    owner.released();
    assert!(owner.can_close());
    assert_eq!(owner.values["controller:closed"], RtcScalar::Bool(false));
}

#[test]
fn pending_recovery_restart_preserves_admission_and_deadline() {
    for (releasing, expired) in [(false, false), (false, true), (true, false), (true, true)] {
        let mut owner = Owner::new();
        if releasing {
            owner.holding();
            owner.release();
        } else {
            owner.request();
        }
        owner.running(false);
        if expired {
            owner.now += 100_000_000;
        }
        owner.running(true);
        if releasing {
            owner.released();
        } else {
            owner.reference(41);
            owner.reference(42);
        }
        assert_eq!(
            owner.action(false).is_some(),
            releasing && !expired,
            "only a completed release can admit a new explicit Reset"
        );
        if let Some(RtcPanelAction::RestoreReference { request_token, .. }) = owner.action(false) {
            assert_eq!(
                request_token, 9,
                "a new Reset advances the token; it never replays token8"
            );
        }
        assert_eq!(owner.action(true).is_some(), !releasing && !expired);
        assert_eq!(owner.can_close(), releasing && !expired);
    }
}

#[test]
fn released_recovery_restart_cannot_close_from_cached_reference() {
    let mut owner = Owner::new();
    owner.holding();
    owner.release();
    owner.released();
    assert!(owner.can_close());
    owner.running(false);
    owner.running(true);
    assert!(!owner.can_close());
    owner.released();
    assert!(owner.can_close());
    assert_eq!(owner.values["controller:closed"], RtcScalar::Bool(false));
}

#[test]
fn stopped_readback_retains_genuine_faults_and_operation_identity() {
    for (name, value) in [
        (
            "pipewireao.correction-control.controller:closed.fault",
            RtcScalar::String("timeout".into()),
        ),
        (
            "pipewireao-recovery:state",
            RtcScalar::String("unknown".into()),
        ),
        (
            "pipewireao.correction-control.owner-instance",
            RtcScalar::Long(502),
        ),
    ] {
        let mut owner = Owner::new();
        owner.holding();
        owner.set(name, value);
        owner.running(false);
        owner.set(
            "pipewireao.correction-control.controller:closed.fault",
            RtcScalar::String(String::new()),
        );
        owner.set(
            "pipewireao.correction-control.owner-instance",
            RtcScalar::Long(501),
        );
        owner.running(true);
        owner.reference(43);
        assert!(owner.action(false).is_none());
        assert!(owner.action(true).is_none());
        assert!(!owner.can_close());
    }
}

#[test]
fn recovery_guidance_tracks_adoption_and_never_offers_close_during_release() {
    let mut owner = Owner::new();
    let check = |owner: &Owner, expected, can_release, can_close| {
        let (label, _) = owner
            .panel
            .loops
            .recovery_label(&owner.binding.id, owner.now)
            .unwrap();
        assert_eq!(label, expected);
        assert_eq!(owner.action(true).is_some(), can_release);
        assert_eq!(owner.can_close(), can_close);
    };
    owner.request();
    check(&owner, "Restoring reference…", false, false);
    owner.reference(41);
    check(&owner, "Waiting for reference", false, false);
    owner.reference(42);
    check(&owner, "Flat held", true, false);
    owner.release();
    check(&owner, "Releasing…", false, false);
    owner.released();
    check(&owner, "Ready to close", false, true);
}

#[test]
fn atomic_restore_and_explicit_release_never_close_from_observation_or_render() {
    let mut owner = Owner::new();
    owner.holding();
    assert!(!owner.can_close());
    owner.release();
    owner.released();
    assert!(owner.can_close());
    let context = egui::Context::default();
    let mut actions = Vec::new();
    context.run_test_ui(egui::RawInput::default(), |ui| {
        owner
            .panel
            .show_correction_loops(ui, &owner.model.snapshot(), &mut actions)
    });
    assert!(
        actions.is_empty(),
        "release/read/render never emits Close loop"
    );
    assert_eq!(owner.values["controller:closed"], RtcScalar::Bool(false));
}

#[test]
fn status_repaint_and_cached_map_cannot_create_a_new_reference_witness() {
    let mut owner = Owner::new();
    owner.request();
    owner.reference(41);
    owner.long("pipewireao-recovery:observation-sequence", 42);
    let mut cached = owner.model.snapshot();
    cached
        .properties
        .insert("science".into(), owner.values.clone());
    owner.panel.update_recovery(&cached, Some(owner.now));
    assert!(owner.action(true).is_none());
    owner.status();
    assert!(owner.action(true).is_none());
    owner.read();
    assert!(
        owner.action(true).is_some(),
        "accepted background Properties is new evidence"
    );
}

#[test]
fn stale_future_and_repeated_source_observations_cannot_allow_or_close() {
    for timestamp in [1_000_000_000 - 100_000_000, 1_000_000_001] {
        let mut owner = Owner::new();
        owner.holding();
        owner.now = 1_000_000_000;
        owner.long(
            "pipewireao-recovery:observation-monotonic-nanoseconds",
            timestamp,
        );
        owner.read();
        assert!(owner.action(true).is_none());
        assert!(!owner.can_close());
    }
    let mut owner = Owner::new();
    owner.holding();
    let intent = owner.action(true).unwrap();
    owner.now += 100_000_000;
    assert!(owner.command(&intent).is_err());
    owner.reference(43);
    owner.release();
    owner.released();
    assert!(owner.can_close());
    owner.now += 100_000_000;
    assert!(!owner.can_close());
}

#[test]
fn delayed_intent_never_rebinds_to_a_competing_token_or_replacement_owner() {
    for change_owner in [false, true] {
        let mut owner = Owner::new();
        let intent = owner.action(false).unwrap();
        if change_owner {
            owner.long("pipewireao.correction-control.owner-instance", 502);
        } else {
            owner.long("pipewireao-recovery:request-token", 9);
        }
        owner.read();
        assert!(owner.command(&intent).is_err());
    }
    for change_owner in [false, true] {
        let mut owner = Owner::new();
        owner.holding();
        if change_owner {
            owner.long("pipewireao.correction-control.owner-instance", 502);
        } else {
            owner.long("pipewireao-recovery:request-token", 9);
        }
        owner.read();
        assert!(owner.action(true).is_none());
        assert!(!owner.can_close());
        owner.long("pipewireao.correction-control.owner-instance", 501);
        owner.long("pipewireao-recovery:request-token", 8);
        owner.read();
        assert!(owner.action(true).is_none(), "failure remains latched");
    }
}

#[test]
fn malformed_capabilities_and_release_failures_fail_closed() {
    for (name, value) in [
        ("pipewireao-recovery:version", RtcScalar::Long(1)),
        (
            "pipewireao-recovery:reference-timeout-ms",
            RtcScalar::Int(0),
        ),
        (
            "pipewireao-recovery:requested-generation",
            RtcScalar::Long(-1),
        ),
        (
            "pipewireao-recovery:controller",
            RtcScalar::String("foreign".into()),
        ),
        (
            "pipewireao.correction-control.controller:closed.fault",
            RtcScalar::String("timeout".into()),
        ),
        (
            "pipewireao.run-control.actual-state",
            RtcScalar::String("stopped".into()),
        ),
    ] {
        let mut owner = Owner::new();
        owner.set(name, value);
        owner.read();
        assert!(owner.action(false).is_none());
        assert!(!owner.can_close());
    }
    for state in ["unknown", "release_refused"] {
        let mut owner = Owner::new();
        owner.holding();
        owner.release();
        owner.state(state);
        owner.read();
        assert!(owner.action(true).is_none());
        assert!(!owner.can_close());
    }
}

#[test]
fn pending_timeout_and_unknown_outcome_never_replay_or_rebind() {
    let mut owner = Owner::new();
    owner.request();
    owner.now += 100_000_000;
    owner
        .panel
        .update_recovery(&owner.model.snapshot(), Some(owner.now));
    owner.reference(42);
    assert!(owner.action(false).is_none());
    assert!(owner.action(true).is_none());
    let mut owner = Owner::new();
    let action = owner.action(false).unwrap();
    let command = owner.command(&action).unwrap();
    let request = owner.model.request(command).unwrap();
    owner.model.apply(RtcEvent::Unknown {
        generation: request.generation,
        id: request.id,
        detail: "lost reply".into(),
    });
    owner.panel.update(&owner.model.snapshot());
    owner
        .panel
        .update_recovery(&owner.model.snapshot(), Some(owner.now));
    assert!(owner.command(&action).is_err());
    assert!(owner.action(true).is_none());
    owner.model.connect();
    owner.status();
    owner.state("released");
    owner.set("pipewireao-recovery:close-guarded", RtcScalar::Bool(true));
    owner.set("controller:closed", RtcScalar::Bool(false));
    owner.set(
        "pipewireao.correction-control.controller:closed.requested",
        RtcScalar::Bool(false),
    );
    owner.set(
        "pipewireao.correction-control.controller:closed.state",
        RtcScalar::String("Open".into()),
    );
    owner.read();
    assert!(
        !owner.can_close(),
        "reconnect does not adopt an old recovery release"
    );
}

#[test]
fn acknowledged_applied_reset_waits_for_slow_reference_without_timing_out() {
    let mut owner = Owner::new();
    owner.request();
    owner.applied();
    owner.read();
    owner.now += 300_000_000;
    owner
        .panel
        .update_recovery(&owner.model.snapshot(), Some(owner.now));
    assert!(
        owner.panel.loops.recovery[&owner.binding.id]
            .failure
            .is_none()
    );
    assert!(owner.action(false).is_none(), "no automatic reset retry");
    assert!(
        owner.action(true).is_none(),
        "no frame has reached reference"
    );
    assert!(!owner.can_close());
    owner.reference(41);
    assert!(
        owner.action(true).is_none(),
        "first frame is only a witness"
    );
    owner.reference(42);
    assert!(owner.action(true).is_some());
    assert!(!owner.can_close());
}

#[test]
fn acknowledged_applied_release_waits_for_slow_reference_without_timing_out() {
    for reconciled in [false, true] {
        let mut owner = Owner::new();
        owner.holding();
        if reconciled {
            reconnect_held_owner(&mut owner);
            begin_reconciliation(&mut owner);
            owner.reference(43);
            owner.reference(44);
        }
        owner.release();
        owner.release_applied();
        owner.read();
        owner.now += 300_000_000;
        owner
            .panel
            .update_recovery(&owner.model.snapshot(), Some(owner.now));
        assert!(
            owner.panel.loops.recovery[&owner.binding.id]
                .failure
                .is_none()
        );
        assert!(
            owner.action(false).is_none(),
            "stale frame cannot permit Reset"
        );
        assert!(owner.action(true).is_none(), "release cannot be replayed");
        assert!(!owner.can_close(), "pre-release frame cannot permit Close");
        owner.released();
        assert!(
            owner.can_close(),
            "fresh post-release frame permits explicit Close"
        );
        assert_eq!(owner.values["controller:closed"], RtcScalar::Bool(false));
    }
}

#[test]
fn recovery_without_acknowledgment_or_adoption_still_times_out() {
    for (releasing, reconciled) in [(false, false), (true, false), (true, true)] {
        for acknowledged in [false, true] {
            let mut owner = Owner::new();
            if releasing {
                owner.holding();
            }
            if reconciled {
                reconnect_held_owner(&mut owner);
                begin_reconciliation(&mut owner);
                owner.reference(43);
                owner.reference(44);
            }
            let action = owner.action(releasing).unwrap();
            let command = owner.command(&action).unwrap();
            if acknowledged {
                if releasing {
                    owner.acknowledge_release(command);
                } else {
                    owner.ack(command, 9);
                }
            } else if !releasing {
                // Matching owner values alone cannot establish the local receipt.
                owner.long("pipewireao-recovery:request-token", 8);
                owner.long("pipewireao-recovery:requested-generation", 9);
                owner.long("controller:requested-generation", 4);
                owner.set(
                    "pipewireao-recovery:closure-inhibited",
                    RtcScalar::Bool(true),
                );
                owner.set(
                    "pipewireao.correction-control.controller:closed.requested",
                    RtcScalar::Bool(false),
                );
                owner.applied();
                owner.read();
            }
            assert!(
                owner.panel.loops.recovery[&owner.binding.id]
                    .failure
                    .is_none()
            );
            owner.now += 100_000_000;
            owner
                .panel
                .update_recovery(&owner.model.snapshot(), Some(owner.now));
            assert_eq!(
                owner.panel.loops.recovery[&owner.binding.id]
                    .failure
                    .as_deref(),
                Some(if reconciled {
                    "Recovery reconciliation timed out · no retry"
                } else {
                    "Recovery observation timed out · no retry"
                })
            );
            assert!(
                owner.command(&action).is_err(),
                "submitted intent is never replayed"
            );
            assert!(owner.action(false).is_none());
            assert!(owner.action(true).is_none());
            assert!(!owner.can_close());
        }
    }
}

#[test]
fn applied_recovery_still_rejects_a_regressed_monotonic_clock() {
    for (releasing, reconciled) in [(false, false), (true, false), (true, true)] {
        let mut owner = Owner::new();
        if releasing {
            owner.holding();
            if reconciled {
                reconnect_held_owner(&mut owner);
                begin_reconciliation(&mut owner);
                owner.reference(43);
                owner.reference(44);
            }
            owner.release();
            owner.release_applied();
        } else {
            owner.request();
            owner.applied();
        }
        owner.read();
        owner.now -= 1;
        owner
            .panel
            .update_recovery(&owner.model.snapshot(), Some(owner.now));
        assert!(
            owner.panel.loops.recovery[&owner.binding.id]
                .failure
                .is_some()
        );
        assert!(owner.action(false).is_none());
        assert!(owner.action(true).is_none());
        assert!(!owner.can_close());
    }
}

#[test]
fn absent_native_clock_or_browser_capability_cannot_submit_recovery() {
    let mut owner = Owner::new();
    let action = owner.action(false).unwrap();
    assert!(
        owner
            .panel
            .resolve_loop_action(&action, &owner.model.snapshot(), None)
            .is_err()
    );
    owner.panel.set_lifecycle_controls(false);
    assert!(owner.command(&action).is_err());
    let context = egui::Context::default();
    let output = context.run_test_ui(egui::RawInput::default(), |ui| {
        owner
            .panel
            .show_correction_loops(ui, &owner.model.snapshot(), &mut Vec::new())
    });
    assert!(!output.shapes.iter().any(|shape| matches!(&shape.shape,egui::Shape::Text(text) if text.galley.text()=="Reset" || text.galley.text()=="Release hold")));
}

#[test]
fn release_readback_must_advance_the_successful_frame_sequence() {
    let mut owner = Owner::new();
    owner.holding();
    owner.release();
    owner.state("released");
    owner.long("pipewireao-recovery:active-generation", 10);
    owner.set(
        "pipewireao-recovery:closure-inhibited",
        RtcScalar::Bool(false),
    );
    owner.set("pipewireao-recovery:close-guarded", RtcScalar::Bool(true));
    owner.read();
    assert!(
        !owner.can_close(),
        "release cannot copy the pre-release source witness"
    );
    owner.released();
    assert!(owner.can_close());
}

#[test]
fn recovery_buttons_emit_only_explicit_captured_intents() {
    fn click(owner: &mut Owner, label: &str) -> Vec<RtcPanelAction> {
        let context = egui::Context::default();
        let mut actions = Vec::new();
        let snapshot = owner.model.snapshot();
        let mut frame = |events| {
            context.run_test_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    owner
                        .panel
                        .show_correction_loops(ui, &snapshot, &mut actions)
                },
            )
        };
        frame(Vec::new());
        let output = frame(Vec::new());
        let labels: Vec<_> = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(text) => Some(text.galley.text()),
                _ => None,
            })
            .collect();
        let actions_x = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text() == "Actions" => Some(text.pos.x),
                _ => None,
            })
            .unwrap();
        let buttons: Vec<_> = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(text)
                    if text.pos.x >= actions_x
                        && matches!(
                            text.galley.text(),
                            "Open"
                                | "Close"
                                | "Release hold"
                                | "Reconcile"
                                | "Reset"
                                | "Refresh loop"
                        ) =>
                {
                    Some(text.galley.text())
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            buttons.len(),
            2,
            "one primary and one restore control: {buttons:?}"
        );
        assert!(buttons.contains(&"Reset"));
        assert!(!labels.contains(&"Refresh loop"));
        assert!(!labels.contains(&"Correction loops"));
        let position = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text)
                    if text.galley.text() == label && text.pos.x >= actions_x =>
                {
                    Some(text.pos + text.galley.size() / 2.0)
                }
                _ => None,
            })
            .unwrap();
        frame(vec![
            egui::Event::PointerMoved(position),
            egui::Event::PointerButton {
                pos: position,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
            egui::Event::PointerButton {
                pos: position,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            },
        ]);
        actions
    }
    let mut owner = Owner::new();
    assert!(matches!(
        click(&mut owner, "Open").as_slice(),
        [RtcPanelAction::SetCorrectionLoop { closed: false, .. }]
    ));
    let mut owner = Owner::new();
    let actions = click(&mut owner, "Reset");
    assert!(matches!(
        actions.as_slice(),
        [RtcPanelAction::RestoreReference {
            owner_instance: 501,
            request_token: 8,
            ..
        }]
    ));
    assert!(
        matches!(owner.command(&actions[0]).unwrap(),RtcCommand::PropertiesSet { values,.. } if values == [(format!("{PREFIX}request-token"),RtcScalar::Long(8))].into())
    );
    let mut existing = Owner::new();
    existing.holding();
    reconnect_held_owner(&mut existing);
    let actions = click(&mut existing, "Reconcile");
    assert!(matches!(
        actions.as_slice(),
        [RtcPanelAction::ReconcileRecovery { .. }]
    ));
    assert!(matches!(
        existing.command(&actions[0]).unwrap(),
        RtcCommand::Properties { .. }
    ));
    // Native background Status and Properties reads keep the same Reconcile
    // control and queue one explicit intent until fresh reply revalidation.
    for properties in [false, true] {
        for changed_owner in [false, true] {
            let mut owner = Owner::new();
            owner.holding();
            reconnect_held_owner(&mut owner);
            let command = if properties {
                RtcCommand::Properties {
                    graph: "science".into(),
                }
            } else {
                RtcCommand::Status
            };
            let request = owner.model.request_observation(command.clone()).unwrap();
            let queued = owner
                .panel
                .reconciliation_action(&owner.binding, &owner.model.snapshot())
                .expect("background read must not replace Reconcile with Close");
            assert!(
                click(&mut owner, "Reconcile").is_empty(),
                "click queues while the read is pending"
            );
            assert!(owner.panel.pending_action.is_some());
            assert!(owner.panel.take_action(&owner.model.snapshot()).is_none());
            assert!(
                owner.command(&queued).is_err(),
                "native dispatch remains idle-only"
            );
            let result = if properties {
                RtcResult::Properties {
                    graph: "science".into(),
                    values: owner.values.clone(),
                }
            } else {
                RtcResult::Status {
                    lifecycle_state: RtcState::Running,
                    running: true,
                    owned_nodes: 1,
                    owned_links: 2,
                    discarded_buffers: 0,
                }
            };
            owner.model.apply(RtcEvent::Reply {
                generation: request.generation,
                reply: RtcReply {
                    accepted: Some(true),
                    id: request.id,
                    session_id: Some("session-a".into()),
                    state: Some(RtcState::Running),
                    response: Ok((RtcOutcome::Observed, result)),
                },
            });
            let snapshot = owner.model.snapshot();
            owner.panel.update(&snapshot);
            owner.panel.update_recovery(&snapshot, Some(owner.now));
            if changed_owner {
                owner.long("pipewireao.correction-control.owner-instance", 502);
                owner.read();
                assert!(
                    owner.panel.take_action(&owner.model.snapshot()).is_none(),
                    "changed owner cancels queued intent"
                );
                assert!(owner.panel.pending_action.is_none());
                assert!(
                    owner.panel.loops.recovery[&owner.binding.id]
                        .reconciliation
                        .is_none()
                );
            } else {
                let action = owner.panel.take_action(&owner.model.snapshot()).unwrap();
                assert!(matches!(action, RtcPanelAction::ReconcileRecovery { .. }));
                assert_eq!(
                    owner.command(&action).unwrap(),
                    RtcCommand::Properties {
                        graph: "science".into()
                    }
                );
                assert!(
                    owner.panel.take_action(&owner.model.snapshot()).is_none(),
                    "one read only, no second action"
                );
                assert!(
                    owner.command(&action).is_err(),
                    "never replay explicit reconciliation"
                );
                assert!(!owner.can_close());
            }
        }
    }
    let mut owner = Owner::new();
    owner.holding();
    let actions = click(&mut owner, "Release hold");
    assert!(matches!(
        actions.as_slice(),
        [RtcPanelAction::AllowCorrectionClose {
            owner_instance: 501,
            request_token: 8,
            ..
        }]
    ));
    let command = owner.command(&actions[0]).unwrap();
    assert!(matches!(&command, RtcCommand::PropertiesSet { values, .. }
        if *values == [(format!("{PREFIX}release-token"), RtcScalar::Long(3))].into()));
    owner.acknowledge_release(command);
    assert!(
        click(&mut owner, "Close").is_empty(),
        "release is not close"
    );
    owner.released();
    assert!(matches!(
        click(&mut owner, "Close").as_slice(),
        [RtcPanelAction::SetCorrectionLoop { closed: true, .. }]
    ));
    let mut owner = Owner::new();
    owner.values.remove("controller:closed");
    owner.read();
    assert!(
        click(&mut owner, "Close").is_empty(),
        "unknown state stays disabled"
    );
}

#[test]
fn double_click_release_cannot_become_a_close_after_owner_adoption() {
    for reconcile in [false, true] {
        let mut owner = Owner::new();
        owner.holding();
        if reconcile {
            reconnect_held_owner(&mut owner);
        }
        let context = egui::Context::default();
        let frame = |owner: &mut Owner, time, events| {
            let mut actions = Vec::new();
            let snapshot = owner.model.snapshot();
            let output = context.run_test_ui(
                egui::RawInput {
                    time: Some(time),
                    events,
                    ..Default::default()
                },
                |ui| {
                    owner
                        .panel
                        .show_correction_loops(ui, &snapshot, &mut actions)
                },
            );
            (output, actions)
        };
        frame(&mut owner, 1.0, vec![]);
        let (output, _) = frame(&mut owner, 1.01, vec![]);
        let position = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text)
                    if text.galley.text()
                        == if reconcile {
                            "Reconcile"
                        } else {
                            "Release hold"
                        } =>
                {
                    Some(text.pos + text.galley.size() / 2.)
                }
                _ => None,
            })
            .unwrap();
        let click = || {
            vec![
                egui::Event::PointerMoved(position),
                egui::Event::PointerButton {
                    pos: position,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
                egui::Event::PointerButton {
                    pos: position,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        };
        let (_, actions) = frame(&mut owner, 1.05, click());
        if reconcile {
            assert!(matches!(
                actions.as_slice(),
                [RtcPanelAction::ReconcileRecovery { .. }]
            ));
            let command = owner.command(&actions[0]).unwrap();
            assert!(!command.is_mutation());
            owner.reply(
                command,
                RtcResult::Properties {
                    graph: "science".into(),
                    values: owner.values.clone(),
                },
                false,
            );
            owner.reference(43);
            owner.reference(44);
        } else {
            assert!(matches!(
                actions.as_slice(),
                [RtcPanelAction::AllowCorrectionClose { .. }]
            ));
            let command = owner.command(&actions[0]).unwrap();
            owner.acknowledge_release(command);
            owner.released();
        }
        frame(&mut owner, 1.07, vec![]);
        let (_, actions) = frame(&mut owner, 1.1, click());
        assert!(
            actions.is_empty(),
            "one double-click gesture must not release and close"
        );
        let (_, actions) = frame(&mut owner, 1.15, click());
        assert!(
            actions.is_empty(),
            "a third rapid click is still the same gesture"
        );
        let (_, actions) = frame(&mut owner, 2.0, click());
        if reconcile {
            assert!(matches!(
                actions.as_slice(),
                [RtcPanelAction::AllowCorrectionClose { .. }]
            ));
        } else {
            assert!(matches!(
                actions.as_slice(),
                [RtcPanelAction::SetCorrectionLoop { closed: true, .. }]
            ));
        }
    }
}

#[test]
fn staging_acknowledgments_and_scope_generations_cannot_be_replaced() {
    let mut owner = Owner::new();
    let action = owner.action(false).unwrap();
    let command = owner.command(&action).unwrap();
    owner.ack(command, 8);
    assert!(owner.action(false).is_none());
    assert!(
        owner.action(true).is_none(),
        "native staging generation must advance"
    );
    let mut owner = Owner::new();
    owner.holding();
    let action = owner.action(true).unwrap();
    let command = owner.command(&action).unwrap();
    owner.ack(command, 9);
    assert!(owner.action(true).is_none());
    assert!(
        !owner.can_close(),
        "release must advance native generation again"
    );
    for field in [
        "pipewireao-recovery:requested-generation",
        "pipewireao-recovery:recovery-generation",
    ] {
        let mut owner = Owner::new();
        owner.holding();
        owner.long(field, 99);
        owner.read();
        assert!(owner.action(true).is_none());
        assert!(!owner.can_close());
    }
}

#[test]
fn changed_inhibition_or_foreign_release_latches_without_continuation() {
    for state in ["applied", "released"] {
        let mut owner = Owner::new();
        owner.holding();
        owner.state(state);
        owner.set(
            "pipewireao-recovery:closure-inhibited",
            RtcScalar::Bool(false),
        );
        owner.read();
        assert!(owner.action(true).is_none());
        assert!(!owner.can_close());
        owner.state("applied");
        owner.set(
            "pipewireao-recovery:closure-inhibited",
            RtcScalar::Bool(true),
        );
        owner.read();
        assert!(
            owner.action(true).is_none(),
            "contradictory evidence does not recover a latched operation"
        );
    }
}

#[test]
fn loop_reset_and_session_reset_remain_distinct_explicit_actions() {
    let mut owner = Owner::new();
    let context = egui::Context::default();
    let frame = |owner: &mut Owner, events, time, state| {
        let mut snapshot = owner.model.snapshot();
        snapshot.state = Some(state);
        let mut actions = Vec::new();
        let output = context.run_test_ui(
            egui::RawInput {
                events,
                time: Some(time),
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(700., 400.),
                )),
                ..Default::default()
            },
            |ui| {
                owner.panel.show_controls(ui, &snapshot, &mut actions);
                owner
                    .panel
                    .show_correction_loops(ui, &snapshot, &mut actions);
            },
        );
        (output, actions)
    };
    frame(&mut owner, vec![], 1.0, crate::rtc::RtcState::Running);
    let (output, actions) = frame(&mut owner, vec![], 1.01, crate::rtc::RtcState::Running);
    assert!(actions.is_empty());
    let mut resets: Vec<_> = output
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.text() == "Reset" => {
                Some(text.pos + text.galley.size() / 2.)
            }
            _ => None,
        })
        .collect();
    resets.sort_by(|a, b| a.y.total_cmp(&b.y));
    assert_eq!(
        resets.len(),
        2,
        "one whole-session and one scoped loop Reset"
    );
    for (index, position) in resets.into_iter().enumerate() {
        let state = if index == 0 {
            crate::rtc::RtcState::Ready
        } else {
            crate::rtc::RtcState::Running
        };
        frame(&mut owner, vec![], 1.5 + index as f64, state);
        let (_, actions) = frame(
            &mut owner,
            vec![
                egui::Event::PointerMoved(position),
                egui::Event::PointerButton {
                    pos: position,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
                egui::Event::PointerButton {
                    pos: position,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            2. + index as f64,
            state,
        );
        if index == 0 {
            assert!(matches!(
                actions.as_slice(),
                [RtcPanelAction::Command(RtcCommand::Reset)]
            ));
        } else {
            assert!(
                matches!(actions.as_slice(), [RtcPanelAction::RestoreReference { binding, .. }] if binding == &owner.binding)
            );
            assert!(
                matches!(owner.command(&actions[0]).unwrap(), RtcCommand::PropertiesSet { values, .. }
                if values == [(format!("{PREFIX}request-token"), RtcScalar::Long(8))].into())
            );
        }
    }
}

#[test]
fn narrow_loop_table_keeps_actions_reachable_and_columns_stable() {
    let mut owner = Owner::new();
    owner.holding();
    let context = egui::Context::default();
    let frame = |owner: &mut Owner, events| {
        let snapshot = owner.model.snapshot();
        let mut actions = Vec::new();
        let output = context.run_test_ui(
            egui::RawInput {
                events,
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(350., 300.),
                )),
                ..Default::default()
            },
            |ui| {
                owner
                    .panel
                    .show_correction_loops(ui, &snapshot, &mut actions)
            },
        );
        assert!(
            actions.is_empty(),
            "layout or scrolling must not issue a native action"
        );
        output
    };
    frame(&mut owner, vec![]);
    frame(&mut owner, vec![]);
    frame(
        &mut owner,
        vec![
            egui::Event::PointerMoved(egui::pos2(250., 80.)),
            egui::Event::MouseWheel {
                source: egui::MouseWheelSource::Wheel,
                phase: egui::TouchPhase::Move,
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(-80., 0.),
                modifiers: egui::Modifiers::NONE,
            },
        ],
    );
    // Settle egui's wheel smoothing before comparing column geometry across states.
    for _ in 0..60 {
        frame(&mut owner, vec![]);
    }
    let output = frame(&mut owner, vec![]);
    let position = |output: &egui::FullOutput, label| {
        output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text() == label => {
                    assert!(
                        shape.clip_rect.contains(text.pos + text.galley.size() / 2.),
                        "{label} must be reachable after horizontal scroll"
                    );
                    Some(text.pos)
                }
                _ => None,
            })
            .unwrap()
    };
    let name = position(&output, "Correction");
    for label in ["Open", "Flat held", "Release hold", "Reset"] {
        assert!(
            (position(&output, label).y - name.y).abs() < 1.,
            "{label} must share the loop's centerline"
        );
    }
    let reset = position(&output, "Reset");
    let actions = position(&output, "Actions");
    position(&output, "Release hold");
    owner.release();
    owner.released();
    let output = frame(&mut owner, vec![]);
    assert_eq!(position(&output, "Reset"), reset);
    assert_eq!(position(&output, "Actions"), actions);
    position(&output, "Close");
    assert!((position(&output, "Ready to close").y - name.y).abs() < 1.);
    owner
        .panel
        .loops
        .recovery
        .get_mut(&owner.binding.id)
        .unwrap()
        .failure = Some(
        "A long owner recovery failure that must not resize the table or move its actions".into(),
    );
    let output = frame(&mut owner, vec![]);
    assert_eq!(position(&output, "Reset"), reset);
    assert_eq!(position(&output, "Actions"), actions);
}

#[test]
fn loop_actions_fit_their_cell_at_native_and_larger_fonts() {
    for font_scale in [1., 1.25] {
        for held in [false, true] {
            let mut owner = Owner::new();
            if held {
                owner.holding();
            }
            let context = egui::Context::default();
            context.global_style_mut(|style| {
                // egui 0.37's default ButtonStyle uses Body. Keep Button distinct.
                style
                    .text_styles
                    .get_mut(&egui::TextStyle::Body)
                    .unwrap()
                    .size *= font_scale;
            });
            let snapshot = owner.model.snapshot();
            let mut frame = || {
                context.run_test_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(440., 300.),
                        )),
                        ..Default::default()
                    },
                    |ui| {
                        owner
                            .panel
                            .show_correction_loops(ui, &snapshot, &mut Vec::new())
                    },
                )
            };
            frame();
            let output = frame();
            for label in [if held { "Release hold" } else { "Open" }, "Reset"] {
                let text = output
                    .shapes
                    .iter()
                    .find_map(|shape| match &shape.shape {
                        egui::Shape::Text(text) if text.galley.text() == label => {
                            Some(text.galley.rect.translate(text.pos.to_vec2()))
                        }
                        _ => None,
                    })
                    .unwrap();
                let (rect, clip) = output
                    .shapes
                    .iter()
                    .filter_map(|shape| match &shape.shape {
                        egui::Shape::Rect(rect)
                            if rect.rect.contains_rect(text)
                                && rect.rect.width() < 250.
                                && rect.rect.height() < 50. =>
                        {
                            Some((rect.rect, shape.clip_rect))
                        }
                        _ => None,
                    })
                    .min_by(|a, b| a.0.area().total_cmp(&b.0.area()))
                    .expect("painted button frame");
                assert!(
                    clip.expand(0.1).contains_rect(rect),
                    "{label} clipped at font scale {font_scale}: {rect:?} outside {clip:?}"
                );
            }
        }
    }
}

fn observe_failed_recovery_command(owner: &mut Owner, command: RtcCommand, unknown: bool) {
    use crate::rtc::{RtcRejection, RtcRequest};
    let mut snapshot = owner.model.snapshot();
    let request = RtcRequest {
        id: "failed-command".into(),
        generation: snapshot.generation,
        session_id: snapshot.session_id.clone(),
        command,
    };
    snapshot.last = Some(if unknown {
        RtcLastOutcome::Unknown {
            request,
            detail: "lost reply".into(),
        }
    } else {
        RtcLastOutcome::Rejected {
            request,
            accepted: false,
            rejection: RtcRejection {
                field: "control".into(),
                message: "refused".into(),
            },
        }
    });
    // Exercise recovery's correlation independently of the model's disconnect policy.
    owner.panel.update_recovery(&snapshot, Some(owner.now));
}

#[test]
fn recovery_outcome_correlation_ignores_unrelated_failures() {
    for unknown in [false, true] {
        for phase in 0..4 {
            let commands = [
                RtcCommand::Parameter {
                    graph: "science".into(),
                    parameter: "tweeter-shape-offset".into(),
                    element_type: "Float32".into(),
                    dimensions: vec![1],
                    schema: "test".into(),
                    path: "/tmp/test".into(),
                },
                RtcCommand::PropertiesSet {
                    guard: None,
                    graph: "science".into(),
                    values: [("tweeter:gain".into(), RtcScalar::Float(0.5))].into(),
                },
                RtcCommand::Properties {
                    graph: "science".into(),
                },
                RtcCommand::Status,
                RtcCommand::PropertiesSet {
                    guard: None,
                    graph: "other".into(),
                    values: [(format!("{PREFIX}request-token"), RtcScalar::Long(8))].into(),
                },
                RtcCommand::PropertiesSet {
                    guard: None,
                    graph: "science".into(),
                    values: [(format!("{PREFIX}request-token"), RtcScalar::Long(9))].into(),
                },
                RtcCommand::PropertiesSet {
                    guard: None,
                    graph: "science".into(),
                    values: [(format!("{PREFIX}release-token"), RtcScalar::Long(2))].into(),
                },
                RtcCommand::PropertiesSet {
                    guard: None,
                    graph: "science".into(),
                    values: [
                        (format!("{PREFIX}request-token"), RtcScalar::Long(8)),
                        ("tweeter:gain".into(), RtcScalar::Float(0.5)),
                    ]
                    .into(),
                },
            ];
            for command in commands {
                let mut owner = Owner::new();
                if phase == 0 {
                    owner.request();
                } else {
                    owner.holding();
                }
                if phase >= 2 {
                    owner.release();
                }
                if phase == 3 {
                    owner.released();
                }
                let detail = format!("phase={phase}, unknown={unknown}, {command:?}");
                observe_failed_recovery_command(&mut owner, command, unknown);
                let control = &owner.panel.loops.recovery[&owner.binding.id];
                assert!(
                    control.failure.is_none(),
                    "unrelated outcome poisoned recovery: {detail}"
                );
                assert_eq!(control.operation.as_ref().unwrap().token, 8);
                owner.status();
                owner.read();
                assert!(
                    owner.panel.loops.recovery[&owner.binding.id]
                        .failure
                        .is_none(),
                    "{detail}"
                );
                assert_eq!(owner.action(true).is_some(), phase == 1, "{detail}");
                assert_eq!(owner.can_close(), phase == 3, "{detail}");
            }
        }
    }
}

#[test]
fn recovery_outcome_correlation_latches_matching_request_and_release_failures() {
    for unknown in [false, true] {
        for release in [false, true] {
            let mut owner = Owner::new();
            if release {
                owner.holding();
            }
            let action = owner.action(release).unwrap();
            let command = owner.command(&action).unwrap();
            observe_failed_recovery_command(&mut owner, command, unknown);
            assert!(
                owner.panel.loops.recovery[&owner.binding.id]
                    .failure
                    .is_some()
            );
            owner.status();
            owner.read();
            assert!(
                owner.panel.loops.recovery[&owner.binding.id]
                    .failure
                    .is_some(),
                "matching failure must remain sticky"
            );
            assert!(owner.action(false).is_none());
            assert!(owner.action(true).is_none());
            assert!(!owner.can_close());
            assert!(
                owner.command(&action).is_err(),
                "failed intent is never replayed"
            );
        }
    }
}

fn reconnect_held_owner(owner: &mut Owner) {
    owner.panel = RtcPanel::default();
    owner
        .panel
        .update_correction_loops(std::slice::from_ref(&owner.binding), true, false);
    owner.status();
    owner.read();
}

fn begin_reconciliation(owner: &mut Owner) {
    let snapshot = owner.model.snapshot();
    let action = owner
        .panel
        .reconciliation_action(&owner.binding, &snapshot)
        .expect("explicit reconciliation available");
    let command = owner.command(&action).unwrap();
    assert_eq!(
        command,
        RtcCommand::Properties {
            graph: "science".into()
        }
    );
    assert!(!command.is_mutation());
    owner.reply(
        command,
        RtcResult::Properties {
            graph: "science".into(),
            values: owner.values.clone(),
        },
        false,
    );
    let control = &owner.panel.loops.recovery[&owner.binding.id];
    assert!(
        control.operation.is_none(),
        "reconciliation never invents a submitted Operation"
    );
    assert!(
        control
            .reconciliation
            .as_ref()
            .unwrap()
            .verified_sequence
            .is_none()
    );
    assert!(owner.action(true).is_none());
    assert!(!owner.can_close());
}

#[test]
fn reconciliation_requires_explicit_read_then_advancing_post_intent_reference() {
    let mut owner = Owner::new();
    owner.holding();
    reconnect_held_owner(&mut owner);
    assert_eq!(
        owner
            .panel
            .loops
            .recovery_label(&owner.binding.id, owner.now)
            .unwrap()
            .0,
        "Recovery needs reconciliation"
    );
    assert!(owner.action(true).is_none());
    let context = egui::Context::default();
    let output = context.run_test_ui(egui::RawInput::default(), |ui| {
        let mut actions = Vec::new();
        owner
            .panel
            .show_correction_loops(ui, &owner.model.snapshot(), &mut actions);
        assert!(
            actions.is_empty(),
            "render never reconciles or submits a mutation"
        );
    });
    assert!(output.shapes.iter().any(
        |shape| matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text() == "Reconcile")
    ));
    begin_reconciliation(&mut owner);
    assert_eq!(
        owner
            .panel
            .loops
            .recovery_label(&owner.binding.id, owner.now)
            .unwrap()
            .0,
        "Waiting for reference"
    );
    owner.now += 1_000_000;
    owner.status();
    owner.read();
    assert!(
        owner.action(true).is_none(),
        "read without sequence advancement is insufficient"
    );
    let mut cached = owner.model.snapshot();
    cached
        .properties
        .get_mut("science")
        .unwrap()
        .insert(format!("{PREFIX}observation-sequence"), RtcScalar::Long(99));
    owner.panel.update_recovery(&cached, Some(owner.now));
    assert!(
        owner.action(true).is_none(),
        "cached map/status/repaint is not a new Properties reply"
    );
    owner.reference(43);
    assert!(
        owner.action(true).is_none(),
        "first post-intent frame only establishes the witness"
    );
    owner.reference(44);
    assert!(owner.action(true).is_some());
    assert!(!owner.can_close());
    assert_eq!(owner.values["controller:closed"], RtcScalar::Bool(false));
}

#[test]
fn refused_release_requires_reconciliation_and_a_separate_release() {
    let mut owner = Owner::new();
    owner.holding();
    owner.release();
    owner.long("pipewireao-recovery:active-generation", 10);
    owner.state("release_refused");
    owner.read();

    for (native_generation, sequence) in [(11, 43), (12, 45)] {
        let snapshot = owner.model.snapshot();
        let controls =
            LoopControl::from_observations(&owner.panel.loops, &snapshot, Some(owner.now));
        assert_eq!(
            controls[0].detail,
            "Release hold was refused · correction remains held"
        );
        assert_eq!(controls[0].choices.len(), 1);
        assert_eq!(controls[0].choices[0].label, "Reconcile");
        assert!(owner.action(true).is_none());
        assert!(!owner.can_close());
        begin_reconciliation(&mut owner);

        for sample in sequence..=sequence + 1 {
            owner.now += 1_000_000;
            owner.long("pipewireao-recovery:observation-sequence", sample);
            owner.long(
                "pipewireao-recovery:observation-monotonic-nanoseconds",
                owner.now as i64,
            );
            owner.read();
            assert_eq!(owner.action(true).is_some(), sample == sequence + 1);
            assert!(!owner.can_close());
        }
        let action = owner.action(true).unwrap();
        let command = owner.command(&action).unwrap();
        assert_eq!(
            command,
            RtcCommand::PropertiesSet {
                guard: None,
                graph: "science".into(),
                values: [(format!("{PREFIX}release-token"), RtcScalar::Long(3))].into(),
            }
        );
        owner.read(); // The previous refusal remains the baseline until adoption.
        assert!(!owner.can_close());
        owner.ack(command, native_generation);
        owner.long(
            "pipewireao-recovery:requested-generation",
            native_generation as i64,
        );
        owner.long(
            "pipewireao-recovery:active-generation",
            native_generation as i64,
        );
        if native_generation == 12 {
            owner.state("released");
            owner.set(
                "pipewireao-recovery:closure-inhibited",
                RtcScalar::Bool(false),
            );
            owner.set("pipewireao-recovery:close-guarded", RtcScalar::Bool(true));
            owner.now += 1_000_000;
            owner.long("pipewireao-recovery:observation-sequence", sequence + 2);
            owner.long(
                "pipewireao-recovery:observation-monotonic-nanoseconds",
                owner.now as i64,
            );
        }
        owner.read();
    }
    assert!(owner.can_close());
    assert_eq!(owner.values["controller:closed"], RtcScalar::Bool(false));
}

#[test]
fn reconciliation_rejects_changed_identity_generations_and_owner_failures() {
    for changed in 0..8 {
        let mut owner = Owner::new();
        owner.holding();
        reconnect_held_owner(&mut owner);
        begin_reconciliation(&mut owner);
        match changed {
            0 => owner.long("pipewireao.correction-control.owner-instance", 502),
            1 => owner.long("pipewireao-recovery:request-token", 9),
            2 => owner.long("pipewireao-recovery:recovery-generation", 4),
            3 => {
                owner.long("pipewireao-recovery:requested-generation", 10);
                owner.long("pipewireao-recovery:active-generation", 10);
            }
            4 => {
                owner.long("controller:requested-generation", 5);
                owner.long("controller:active-generation", 5);
            }
            5 => owner.state("unknown"),
            6 => owner.state("release_refused"),
            _ => owner.set(
                "pipewireao.correction-control.controller:closed.fault",
                RtcScalar::String("latched fault".into()),
            ),
        }
        owner.read();
        assert!(
            owner.panel.loops.recovery[&owner.binding.id]
                .failure
                .is_some(),
            "changed case {changed}"
        );
        assert!(owner.action(true).is_none());
        assert!(!owner.can_close());
        assert!(
            owner
                .panel
                .reconciliation_action(&owner.binding, &owner.model.snapshot())
                .is_none(),
            "no generic fault clear"
        );
    }
    for state in ["pending", "unknown", "release_pending", "release_refused"] {
        let mut owner = Owner::new();
        owner.holding();
        owner.state(state);
        reconnect_held_owner(&mut owner);
        assert!(
            owner
                .panel
                .reconciliation_action(&owner.binding, &owner.model.snapshot())
                .is_none(),
            "cannot reconcile {state}"
        );
    }
}

#[test]
fn reconciliation_requires_fresh_timestamp_and_preserves_deadline() {
    for changed in 0..4 {
        let mut owner = Owner::new();
        owner.holding();
        reconnect_held_owner(&mut owner);
        begin_reconciliation(&mut owner);
        let started = owner.now;
        owner.now += 1_000_000;
        owner.long("pipewireao-recovery:observation-sequence", 43);
        let stamp = match changed {
            0 => started,
            1 => owner.now + 1,
            2 => owner.now - 100_000_000,
            _ => owner.now,
        };
        owner.long(
            "pipewireao-recovery:observation-monotonic-nanoseconds",
            stamp as i64,
        );
        if changed == 3 {
            owner.set(
                "pipewireao-recovery:reference-reached",
                RtcScalar::Bool(false),
            );
        }
        owner.read();
        assert!(
            owner.action(true).is_none(),
            "stale/future/pre-intent/unreached case {changed}"
        );
        owner.now += 100_000_000;
        owner
            .panel
            .update_recovery(&owner.model.snapshot(), Some(owner.now));
        assert!(
            owner.panel.loops.recovery[&owner.binding.id]
                .failure
                .is_some()
        );
        assert!(
            owner
                .panel
                .reconciliation_action(&owner.binding, &owner.model.snapshot())
                .is_none(),
            "timeout never retries automatically"
        );
    }
}

#[test]
fn reconciliation_is_invalidated_by_connection_session_and_binding_changes() {
    for changed in 0..4 {
        let mut owner = Owner::new();
        owner.holding();
        reconnect_held_owner(&mut owner);
        begin_reconciliation(&mut owner);
        owner.reference(43);
        assert!(
            owner.action(true).is_none(),
            "first post-intent frame only establishes the witness"
        );
        owner.reference(44);
        assert!(owner.action(true).is_some());
        let mut snapshot = owner.model.snapshot();
        match changed {
            0 => snapshot.connected = false,
            1 => snapshot.generation += 1,
            2 => snapshot.session_id = Some("session-b".into()),
            _ => owner.panel.update_correction_loops(&[], true, false),
        }
        owner.panel.update(&snapshot);
        assert!(
            owner
                .panel
                .loops
                .recovery
                .values()
                .all(|control| control.reconciliation.is_none())
        );
        assert!(
            owner
                .panel
                .recovery_action(&owner.binding, &snapshot, true)
                .is_none()
        );
    }
}

#[test]
fn reconciled_release_still_needs_adoption_and_a_separate_close() {
    let mut owner = Owner::new();
    owner.holding();
    reconnect_held_owner(&mut owner);
    begin_reconciliation(&mut owner);
    owner.reference(43);
    assert!(
        owner.action(true).is_none(),
        "first post-intent frame only establishes the witness"
    );
    owner.reference(44);
    owner.release();
    assert!(!owner.can_close());
    owner.released();
    assert!(owner.can_close());
    assert_eq!(
        owner.values["controller:closed"],
        RtcScalar::Bool(false),
        "release is not closure"
    );
    owner.reply(
        RtcCommand::PropertiesSet {
            guard: None,
            graph: "science".into(),
            values: [("controller:closed".into(), RtcScalar::Bool(true))].into(),
        },
        RtcResult::PropertiesSet {
            graph: "science".into(),
            generations: [(
                "controller".into(),
                Some(RtcGeneration {
                    requested: 5,
                    active: Some(4),
                }),
            )]
            .into(),
            active_adoption_observed: false,
        },
        false,
    );
    assert!(
        !owner.can_close(),
        "accepted explicit Close is not replayed while adopting"
    );
    owner.long("controller:requested-generation", 5);
    owner.set(
        "pipewireao.correction-control.controller:closed.requested",
        RtcScalar::Bool(true),
    );
    owner.set(
        "pipewireao.correction-control.controller:closed.state",
        RtcScalar::String("Closing".into()),
    );
    owner.read();
    assert!(
        owner.panel.loops.recovery[&owner.binding.id]
            .failure
            .is_none()
    );
    owner.long("controller:active-generation", 5);
    owner.set("controller:closed", RtcScalar::Bool(true));
    owner.set(
        "pipewireao.correction-control.controller:closed.state",
        RtcScalar::String("Closed".into()),
    );
    owner.set("pipewireao-recovery:close-guarded", RtcScalar::Bool(false));
    owner.read();
    let control = &owner.panel.loops.recovery[&owner.binding.id];
    assert!(control.failure.is_none());
    assert!(control.reconciliation.is_none());
}

#[test]
fn reconciliation_ignores_unrelated_failures_but_release_unknown_stays_sticky() {
    for unknown in [false, true] {
        let mut owner = Owner::new();
        owner.holding();
        reconnect_held_owner(&mut owner);
        begin_reconciliation(&mut owner);
        observe_failed_recovery_command(
            &mut owner,
            RtcCommand::Properties {
                graph: "science".into(),
            },
            unknown,
        );
        assert!(
            owner.panel.loops.recovery[&owner.binding.id]
                .failure
                .is_none()
        );
        owner.reference(43);
        assert!(
            owner.action(true).is_none(),
            "first post-intent frame only establishes the witness"
        );
        owner.reference(44);
        let action = owner.action(true).unwrap();
        let command = owner.command(&action).unwrap();
        observe_failed_recovery_command(&mut owner, command, unknown);
        owner.status();
        owner.read();
        assert!(
            owner.panel.loops.recovery[&owner.binding.id]
                .failure
                .is_some()
        );
        assert!(owner.action(false).is_none());
        assert!(owner.action(true).is_none());
        assert!(!owner.can_close());
    }
}

#[test]
fn explicit_reset_after_released_manual_poke_preserves_hold_and_token_guards() {
    for reconciled in [false, true] {
        let mut owner = Owner::new();
        owner.holding();
        if reconciled {
            reconnect_held_owner(&mut owner);
            begin_reconciliation(&mut owner);
            owner.reference(43);
            assert!(
                owner.action(true).is_none(),
                "first post-intent frame only establishes the witness"
            );
            owner.reference(44);
        }
        assert!(
            owner.action(false).is_none(),
            "Reset cannot replace an inhibited hold"
        );
        owner.release();
        owner.released();
        let old_token = owner.panel.loops.recovery[&owner.binding.id]
            .evidence
            .as_ref()
            .unwrap()
            .token;
        owner.set(
            "pipewireao-recovery:reference-reached",
            RtcScalar::Bool(false),
        );
        owner.now += 1_000_000;
        owner.long(
            "pipewireao-recovery:observation-monotonic-nanoseconds",
            owner.now as i64,
        );
        owner.read();
        assert!(
            !owner.can_close(),
            "manual edit invalidates reference; Close is still guarded"
        );
        let action = owner
            .action(false)
            .expect("a new explicit Reset may restore the edited reference");
        let command = owner.command(&action).unwrap();
        assert!(matches!(command, RtcCommand::PropertiesSet { values, .. }
            if values == [(format!("{PREFIX}request-token"), RtcScalar::Long(old_token + 1))].into()));
        assert!(
            owner.action(false).is_none(),
            "never replay the newly pending Reset"
        );
        assert!(owner.action(true).is_none());
        assert!(!owner.can_close());
    }
}

#[test]
fn explicit_reconciliation_retires_only_local_failure_after_new_owner_evidence() {
    for legacy_false_fault in [false, true] {
        let mut owner = Owner::new();
        owner.holding();
        if legacy_false_fault {
            // State left by the old blanket unrelated-parameter failure latch.
            owner
                .panel
                .loops
                .recovery
                .get_mut(&owner.binding.id)
                .unwrap()
                .failure = Some("Parameter tweeter-shape-offset was rejected".into());
        } else {
            observe_failed_recovery_command(
                &mut owner,
                RtcCommand::PropertiesSet {
                    guard: None,
                    graph: "science".into(),
                    values: [(format!("{PREFIX}request-token"), RtcScalar::Long(8))].into(),
                },
                false,
            );
            assert!(
                owner
                    .panel
                    .reconciliation_action(&owner.binding, &owner.model.snapshot())
                    .is_none()
            );
        }
        assert!(owner.action(true).is_none());
        owner.reference(43);
        assert!(
            owner.panel.loops.recovery[&owner.binding.id]
                .failure
                .is_some(),
            "read alone never clears a failure"
        );
        let history = owner.model.snapshot().history;
        begin_reconciliation(&mut owner);
        assert!(
            owner.model.snapshot().history.starts_with(&history),
            "prior outcomes remain in history"
        );
        owner.reference(44);
        assert!(owner.action(true).is_none());
        owner.reference(45);
        assert!(owner.action(true).is_some());
        assert!(!owner.can_close());
    }
}

#[test]
fn transport_unknown_cannot_be_revived_by_reconciliation() {
    let mut owner = Owner::new();
    owner.holding();
    let action = owner.action(true).unwrap();
    let command = owner.command(&action).unwrap();
    let request = owner.model.request(command).unwrap();
    owner.model.apply(RtcEvent::Unknown {
        generation: request.generation,
        id: request.id,
        detail: "lost release reply".into(),
    });
    let snapshot = owner.model.snapshot();
    owner.panel.update(&snapshot);
    owner.panel.update_recovery(&snapshot, Some(owner.now));
    assert!(!snapshot.connected);
    assert!(
        owner
            .panel
            .reconciliation_action(&owner.binding, &snapshot)
            .is_none()
    );
    assert!(owner.command(&action).is_err());
    owner.model.connect();
    assert!(
        owner
            .panel
            .reconciliation_action(&owner.binding, &owner.model.snapshot())
            .is_none(),
        "unverified reconnect is insufficient"
    );
}

#[test]
fn accepted_close_blocks_repeat_reset_until_observed_adoption() {
    for reconciled in [false, true] {
        let mut owner = Owner::new();
        owner.holding();
        if reconciled {
            reconnect_held_owner(&mut owner);
            begin_reconciliation(&mut owner);
            owner.reference(43);
            owner.reference(44);
        }
        owner.release();
        owner.released();
        assert!(owner.action(false).is_some());
        owner.reply(
            RtcCommand::PropertiesSet {
                guard: None,
                graph: "science".into(),
                values: [("controller:closed".into(), RtcScalar::Bool(true))].into(),
            },
            RtcResult::PropertiesSet {
                graph: "science".into(),
                generations: [(
                    "controller".into(),
                    Some(RtcGeneration {
                        requested: 5,
                        active: Some(4),
                    }),
                )]
                .into(),
                active_adoption_observed: false,
            },
            false,
        );
        assert!(
            owner.action(false).is_none(),
            "cached Open cannot replace an adopting Close"
        );
        assert!(!owner.can_close(), "never replay accepted Close");
    }
}

#[test]
fn reconciled_release_cannot_accept_regressed_native_or_foreign_controller_generations() {
    for native in [false, true] {
        let mut owner = Owner::new();
        owner.holding();
        reconnect_held_owner(&mut owner);
        begin_reconciliation(&mut owner);
        owner.reference(43);
        owner.reference(44);
        owner.release();
        owner.released();
        if native {
            owner.long("pipewireao-recovery:requested-generation", 9);
            owner.long("pipewireao-recovery:active-generation", 9);
        } else {
            owner.long("controller:requested-generation", 5);
            owner.long("controller:active-generation", 5);
        }
        owner.read();
        assert!(
            owner.panel.loops.recovery[&owner.binding.id]
                .failure
                .is_some()
        );
        assert!(!owner.can_close());
        assert!(owner.action(false).is_none());
        assert!(
            owner
                .panel
                .reconciliation_action(&owner.binding, &owner.model.snapshot())
                .is_none()
        );
    }
}

#[test]
fn explicit_reconciliation_state_supersedes_retired_rejection_but_preserves_history() {
    use crate::rtc::RtcRejection;
    let mut owner = Owner::new();
    owner.holding();
    let command = RtcCommand::PropertiesSet {
        guard: None,
        graph: "science".into(),
        values: [(format!("{PREFIX}request-token"), RtcScalar::Long(8))].into(),
    };
    let request = owner.model.request(command).unwrap();
    owner.model.apply(RtcEvent::Reply {
        generation: request.generation,
        reply: RtcReply {
            accepted: Some(false),
            id: request.id,
            session_id: Some("session-a".into()),
            state: Some(RtcState::Running),
            response: Err(RtcRejection {
                field: "control".into(),
                message: "previous request rejected".into(),
            }),
        },
    });
    owner.panel.update(&owner.model.snapshot());
    owner
        .panel
        .update_recovery(&owner.model.snapshot(), Some(owner.now));
    owner.reference(43);
    begin_reconciliation(&mut owner);
    let context = egui::Context::default();
    let snapshot = owner.model.snapshot();
    assert!(
        snapshot
            .history
            .iter()
            .any(|last| matches!(last, RtcLastOutcome::Rejected { .. }))
    );
    let output = context.run_test_ui(egui::RawInput::default(), |ui| {
        owner
            .panel
            .show_correction_loops(ui, &snapshot, &mut Vec::new());
    });
    let labels: Vec<_> = output
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            egui::Shape::Text(text) => Some(text.galley.text()),
            _ => None,
        })
        .collect();
    assert!(labels.contains(&"Waiting for reference"));
    assert!(!labels.contains(&"Update rejected"));
    assert_eq!(
        owner.model.snapshot().history,
        snapshot.history,
        "render preserves failure history"
    );
    owner.reference(44);
    owner.reference(45);
    owner.release();
    owner.released();
    let request = owner
        .model
        .request(RtcCommand::PropertiesSet {
            guard: None,
            graph: "science".into(),
            values: [("controller:closed".into(), RtcScalar::Bool(true))].into(),
        })
        .unwrap();
    owner.model.apply(RtcEvent::Reply {
        generation: request.generation,
        reply: RtcReply {
            accepted: Some(false),
            id: request.id,
            session_id: Some("session-a".into()),
            state: Some(RtcState::Running),
            response: Err(RtcRejection {
                field: "control".into(),
                message: "later Close rejected".into(),
            }),
        },
    });
    owner.panel.update(&owner.model.snapshot());
    owner
        .panel
        .update_recovery(&owner.model.snapshot(), Some(owner.now));
    let output = context.run_test_ui(egui::RawInput::default(), |ui| {
        owner
            .panel
            .show_correction_loops(ui, &owner.model.snapshot(), &mut Vec::new());
    });
    assert!(
        output.shapes.iter().any(|shape| matches!(&shape.shape,
        egui::Shape::Text(text) if text.galley.text() == "Update rejected")),
        "a later rejected Close must remain visible in the row"
    );
}

#[test]
fn temporary_update_batch_blocks_actions_without_discarding_recovery_proof() {
    for reconciled in [false, true] {
        let mut owner = Owner::new();
        owner.holding();
        if reconciled {
            reconnect_held_owner(&mut owner);
            begin_reconciliation(&mut owner);
            owner.reference(43);
            owner.reference(44);
        }
        owner
            .panel
            .update_correction_loops(std::slice::from_ref(&owner.binding), true, true);
        let control = &owner.panel.loops.recovery[&owner.binding.id];
        assert_eq!(control.operation.is_some(), !reconciled);
        assert_eq!(control.reconciliation.is_some(), reconciled);
        assert!(owner.action(true).is_none());
        assert!(owner.action(false).is_none());
        owner
            .panel
            .update_correction_loops(std::slice::from_ref(&owner.binding), true, false);
        assert!(
            owner.action(true).is_some(),
            "same identity retains its proof after the batch"
        );
    }
}

#[test]
fn reconciliation_first_witness_does_not_cancel_qualification_deadline() {
    let mut owner = Owner::new();
    owner.holding();
    reconnect_held_owner(&mut owner);
    begin_reconciliation(&mut owner);
    owner.reference(43);
    assert!(owner.action(true).is_none());
    owner.now += 100_000_000;
    owner
        .panel
        .update_recovery(&owner.model.snapshot(), Some(owner.now));
    assert!(
        owner.panel.loops.recovery[&owner.binding.id]
            .failure
            .is_some()
    );
    assert!(owner.action(true).is_none());
}

#[test]
fn remote_choices_use_native_proof_and_preview_does_not_begin_operation() {
    use crate::rtc_bridge::LoopIntent;
    let mut owner = Owner::new();
    let snapshot = owner.model.snapshot();
    let choices = LoopControl::from_observations(&owner.panel.loops, &snapshot, Some(owner.now));
    let restore = choices[0]
        .choices
        .iter()
        .find(|choice| matches!(choice.intent, LoopIntent::Restore { .. }))
        .unwrap();
    let mut panel = owner.panel.clone();
    assert!(
        panel
            .resolve_loop_intent(&owner.binding.id, &restore.intent, &snapshot, None)
            .is_err()
    );
    let stale_owner = match restore.intent {
        LoopIntent::Restore { owner, token } => LoopIntent::Restore {
            owner: owner + 1,
            token,
        },
        _ => unreachable!(),
    };
    assert!(
        panel
            .resolve_loop_intent(&owner.binding.id, &stale_owner, &snapshot, Some(owner.now))
            .is_err()
    );
    let mut panel = owner.panel.clone();
    assert_eq!(
        panel
            .resolve_loop_intent(
                &owner.binding.id,
                &restore.intent,
                &snapshot,
                Some(owner.now)
            )
            .unwrap(),
        restore.command
    );
    // Preview itself did not reserve the recovery operation in the live engine.
    assert_eq!(
        owner
            .panel
            .resolve_loop_intent(
                &owner.binding.id,
                &restore.intent,
                &snapshot,
                Some(owner.now)
            )
            .unwrap(),
        restore.command
    );
}

#[test]
fn remote_release_rejects_expired_host_reference_evidence() {
    use crate::rtc_bridge::LoopIntent;
    let mut owner = Owner::new();
    owner.holding();
    let snapshot = owner.model.snapshot();
    let controls = LoopControl::from_observations(&owner.panel.loops, &snapshot, Some(owner.now));
    let release = controls[0]
        .choices
        .iter()
        .find(|choice| matches!(choice.intent, LoopIntent::Release { .. }))
        .unwrap();
    let now = owner.now + 10_000_000_000;
    assert!(
        owner
            .panel
            .resolve_loop_intent(&owner.binding.id, &release.intent, &snapshot, Some(now))
            .is_err()
    );
}

fn coupled_owner() -> (Owner, CorrectionLoopBinding) {
    let mut owner = Owner::new();
    let peer = CorrectionLoopBinding {
        id: "llowfs".into(),
        title: "LLOWFS".into(),
        graph: owner.binding.graph.clone(),
        property: "llowfs:closed".into(),
    };
    owner.panel.loops.recovery.clear();
    owner
        .panel
        .update_correction_loops(&[owner.binding.clone(), peer.clone()], true, false);
    owner.set("pipewireao-recovery:version", RtcScalar::Int(2));
    owner.set("pipewireao-recovery:controller-count", RtcScalar::Int(2));
    owner.values.remove("pipewireao-recovery:controller");
    for (index, controller) in [(1, "controller"), (2, "llowfs")] {
        let key = format!("{PREFIX}controller-{index}");
        owner.set(&key, RtcScalar::String(controller.into()));
        for field in ["close-guarded", "ready"] {
            owner.set(&format!("{key}-{field}"), RtcScalar::Bool(false));
        }
        for field in ["observation-sequence", "observation-monotonic-nanoseconds"] {
            owner.long(&format!("{key}-{field}"), 0);
        }
        set_loop_readback(&mut owner, controller, false, 3);
    }
    owner.read();
    (owner, peer)
}

fn set_loop_readback(owner: &mut Owner, controller: &str, closed: bool, generation: i64) {
    let property = format!("{controller}:closed");
    let control = format!("pipewireao.correction-control.{property}.");
    owner.set(&property, RtcScalar::Bool(closed));
    owner.set(&format!("{control}requested"), RtcScalar::Bool(closed));
    owner.set(&format!("{control}fault"), RtcScalar::String(String::new()));
    let state = if closed { "Closed" } else { "Open" };
    owner.set(&format!("{control}state"), RtcScalar::String(state.into()));
    owner.long(&format!("{controller}:requested-generation"), generation);
    owner.long(&format!("{controller}:active-generation"), generation);
}

fn can_close_loop(owner: &Owner, binding: &CorrectionLoopBinding) -> bool {
    owner
        .panel
        .loops
        .validate_correction_close(binding, &owner.model.snapshot(), Some(owner.now))
        .is_ok()
}

#[test]
fn v2_remote_loop_actions_match_the_controller_by_name() {
    let (mut owner, peer) = coupled_owner();
    set_loop_readback(&mut owner, "llowfs", true, 4);
    owner.read();
    let choices = LoopControl::from_observations(
        &owner.panel.loops,
        &owner.model.snapshot(),
        Some(owner.now),
    );
    let command = |binding: &CorrectionLoopBinding, closed| RtcCommand::PropertiesSet {
        guard: None,
        graph: binding.graph.clone(),
        values: [(binding.property.clone(), RtcScalar::Bool(closed))].into(),
    };
    assert_eq!(choices[0].choices[0].command, command(&owner.binding, true));
    assert_eq!(choices[0].choices[1].label, "Reset loops");
    assert_eq!(choices[1].choices.len(), 1);
    assert_eq!(choices[1].choices[0].command, command(&peer, false));
    assert!(
        !can_close_loop(&owner, &peer)
            || choices[1]
                .choices
                .iter()
                .all(|choice| choice.label != "Close")
    );
}

#[test]
fn v2_reset_is_one_graph_operation_and_first_close_needs_selected_branch() {
    let (mut owner, peer) = coupled_owner();
    assert!(
        owner
            .panel
            .recovery_action(&peer, &owner.model.snapshot(), false)
            .is_none()
    );
    owner.long("llowfs:requested-generation", 4);
    owner.request();
    set_loop_readback(&mut owner, "llowfs", false, 4);
    owner.reference(41);
    owner.reference(42);
    owner.release();
    for index in 1..=2 {
        owner.set(
            &format!("{PREFIX}controller-{index}-close-guarded"),
            RtcScalar::Bool(true),
        );
        owner.long(
            &format!("{PREFIX}controller-{index}-observation-sequence"),
            43,
        );
        owner.long(
            &format!("{PREFIX}controller-{index}-observation-monotonic-nanoseconds"),
            owner.now as i64,
        );
    }
    owner.set(
        &format!("{PREFIX}controller-2-ready"),
        RtcScalar::Bool(true),
    );
    owner.released();
    assert!(!owner.can_close());
    assert!(can_close_loop(&owner, &peer));

    let proof = RecoveryClose {
        owner_instance: 501,
        request_token: 8,
        recovery_generation: 3,
        release_generation: 10,
        controllers: vec![("controller".into(), 4), ("llowfs".into(), 4)],
    };
    let intent = LoopIntent::GuardedClose(Box::new(proof.clone()));
    assert!(
        owner
            .panel
            .resolve_loop_intent(
                &peer.id,
                &LoopIntent::Set(true),
                &owner.model.snapshot(),
                Some(owner.now)
            )
            .is_err()
    );
    let close = owner
        .panel
        .resolve_loop_intent(&peer.id, &intent, &owner.model.snapshot(), Some(owner.now))
        .unwrap();
    assert!(
        matches!(&close, RtcCommand::PropertiesSet {guard: Some(value), ..} if **value == proof)
    );
    owner.reply(
        close,
        RtcResult::PropertiesSet {
            graph: peer.graph.clone(),
            generations: [(
                "llowfs".into(),
                Some(RtcGeneration {
                    requested: 5,
                    active: Some(4),
                }),
            )]
            .into(),
            active_adoption_observed: false,
        },
        false,
    );
    set_loop_readback(&mut owner, "llowfs", true, 5);
    owner.set(
        &format!("{PREFIX}controller-2-close-guarded"),
        RtcScalar::Bool(false),
    );
    owner.set(
        &format!("{PREFIX}reference-reached"),
        RtcScalar::Bool(false),
    );
    owner.set(
        &format!("{PREFIX}controller-1-ready"),
        RtcScalar::Bool(true),
    );
    owner.long(&format!("{PREFIX}controller-1-observation-sequence"), 42);
    owner.read();
    assert!(
        !owner.can_close(),
        "release needs a newer selected-branch observation"
    );
    owner.long(&format!("{PREFIX}controller-1-observation-sequence"), 44);
    owner.read();
    assert!(owner.can_close());
    let snapshot = owner.model.snapshot();
    let id = &owner.binding.id;
    assert!(
        owner
            .panel
            .resolve_loop_intent(id, &intent, &snapshot, Some(owner.now))
            .is_err()
    );
    let second = owner
        .panel
        .loops
        .actions(&owner.binding, &snapshot)
        .next()
        .unwrap()
        .intent
        .unwrap();
    let command = owner
        .panel
        .resolve_loop_intent(id, &second, &snapshot, Some(owner.now))
        .unwrap();
    assert!(
        matches!(command, RtcCommand::PropertiesSet {guard: Some(value), ..}
        if value.controllers == [("controller".into(), 4), ("llowfs".into(), 5)])
    );
    set_loop_readback(&mut owner, "llowfs", true, 6);
    owner.read();
    assert!(
        !owner.can_close(),
        "a changed peer generation invalidates continuation"
    );
    assert_ne!(
        owner
            .panel
            .loops
            .recovery_label(&owner.binding.id, owner.now)
            .unwrap()
            .0,
        "Ready to close"
    );
}

#[test]
fn v2_recovery_rejects_a_skipped_controller_generation() {
    let (mut owner, _) = coupled_owner();
    owner.long("llowfs:requested-generation", 4);
    owner.request();
    set_loop_readback(&mut owner, "llowfs", false, 5);
    owner.reference(41);
    owner.reference(42);
    assert!(owner.action(true).is_none());
}

#[test]
fn malformed_v2_scope_never_admits_close_or_group_recovery() {
    for (name, bad_value) in [
        ("controller-2", RtcScalar::String("controller".into())),
        ("controller-count", RtcScalar::Int(17)),
        ("controller-2-ready", RtcScalar::Int(1)),
        ("controller-2-observation-sequence", RtcScalar::Long(-1)),
    ] {
        let (mut owner, peer) = coupled_owner();
        owner.set(&format!("{PREFIX}{name}"), bad_value);
        owner.read();
        assert!(!owner.can_close());
        assert!(!can_close_loop(&owner, &peer));
        assert!(owner.action(false).is_none());
    }
}

#[test]
fn guarded_close_retains_the_observed_proof_across_panel_and_bridge_dispatch() {
    use crate::rtc_bridge::{self as wire, Action, Event, Profile};
    let mut owner = Owner::new();
    owner.holding();
    owner.release();
    owner.released();
    let snapshot = owner.model.snapshot();
    let proof = Box::new(RecoveryClose {
        owner_instance: 501,
        request_token: 8,
        recovery_generation: 3,
        release_generation: 10,
        controllers: vec![("controller".into(), 4)],
    });
    let controls = LoopControl::from_observations(&owner.panel.loops, &snapshot, Some(owner.now));
    let response = wire::Response {
        generation: 7,
        id: 0,
        event: Event::Loops(controls),
    };
    let bytes = wire::encode_response_for(Profile::Full, &response).unwrap();
    let Event::Loops(choices) = wire::decode_response_for(Profile::Full, &bytes)
        .unwrap()
        .event
    else {
        panic!("missing loop choices")
    };
    let close = choices[0]
        .choices
        .iter()
        .find(|c| c.label == "Close")
        .unwrap();
    assert_eq!(close.intent, LoopIntent::GuardedClose(proof.clone()));
    let native = crate::rtc::RtcRequest {
        id: "close".into(),
        generation: snapshot.generation,
        session_id: snapshot.session_id.clone(),
        command: close.command.clone(),
    };
    let request = wire::Request {
        generation: 7,
        id: 1,
        action: Action::Loop {
            request: native.clone(),
            intent: close.intent.clone(),
            graph_serial: 50,
            loop_id: owner.binding.id.clone(),
        },
    };
    assert!(wire::encode_request(&request).is_err());
    let bytes = wire::encode_request_for(Profile::Full, &request).unwrap();
    assert!(wire::decode_request(&bytes).is_err());
    let Action::Loop {
        request,
        intent,
        loop_id,
        ..
    } = wire::decode_request_for(Profile::Full, &bytes)
        .unwrap()
        .action
    else {
        panic!("missing loop intent")
    };
    assert_eq!(request, native);
    let resolved = owner
        .panel
        .resolve_loop_intent(&loop_id, &intent, &snapshot, Some(owner.now))
        .unwrap();
    assert_eq!(resolved, request.command);
    let generic = wire::Request {
        generation: 7,
        id: 2,
        action: Action::Command(native),
    };
    assert!(wire::encode_request_for(Profile::Full, &generic).is_err());
    let action = RtcPanelAction::SetCorrectionLoop {
        binding: owner.binding.clone(),
        generation: snapshot.generation,
        session_id: snapshot.session_id.clone().unwrap(),
        closed: true,
        guard: Some(proof.clone()),
    };
    assert_eq!(owner.command(&action).unwrap(), resolved);
    for field in 0..5 {
        let mut stale = proof.clone();
        match field {
            0 => stale.owner_instance += 1,
            1 => stale.request_token += 1,
            2 => stale.recovery_generation += 1,
            3 => stale.release_generation += 1,
            _ => stale.controllers[0].1 += 1,
        }
        assert!(
            owner
                .panel
                .resolve_loop_intent(
                    &loop_id,
                    &LoopIntent::GuardedClose(stale),
                    &snapshot,
                    Some(owner.now)
                )
                .is_err()
        );
    }
    owner.panel.pending_action = Some((snapshot.generation, snapshot.session_id.clone(), action));
    owner.long("controller:requested-generation", 5);
    owner.long("controller:active-generation", 5);
    owner.read();
    assert!(owner.panel.take_action(&owner.model.snapshot()).is_none());
    assert!(owner.panel.pending_action.is_none());
}
