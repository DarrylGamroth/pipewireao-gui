//! Native recovery controls consume owner evidence; they never schedule commands.

use super::{
    CorrectionLoopBinding, CorrectionLoops, LoopIntent, RecoveryClose, RtcCommand, RtcScalar,
    RtcSnapshot,
};
use crate::rtc::{RtcGeneration, RtcLastOutcome, RtcResult, RtcState};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

const PREFIX: &str = "pipewireao-recovery:";
const NODE: &str = "pipewireao-recovery";

#[derive(Clone, Debug)]
struct ControllerReadiness {
    guarded: bool,
    ready: bool,
    sequence: u64,
    timestamp_ns: u64,
}

#[derive(Clone, Debug)]
struct Evidence {
    owner: i64,
    token: i64,
    release_token: u64,
    requested: u64,
    active: u64,
    generation: u64,
    state: String,
    inhibited: bool,
    guarded: bool,
    reference: bool,
    sequence: u64,
    timestamp_ns: u64,
    timeout_ns: u64,
    running: bool,
    closed: bool,
    loop_requested: u64,
    loop_active: u64,
    loop_state: String,
    loop_target: bool,
    // The graph owns one recovery transaction. First-close evidence is scoped
    // separately to each named controller in the v2 tuple.
    controllers: Option<Arc<[String]>>,
    readiness: Option<ControllerReadiness>,
}
impl Evidence {
    fn parse(
        binding: &CorrectionLoopBinding,
        values: &BTreeMap<String, RtcScalar>,
    ) -> Result<Self, String> {
        let invalid = || "Recovery readback is missing or incompatible".to_owned();
        let long = |name: &str| match values.get(name) {
            Some(RtcScalar::Long(v)) => Ok(*v),
            _ => Err(invalid()),
        };
        let unsigned = |name: &str| u64::try_from(long(name)?).map_err(|_| invalid());
        let boolean = |name: &str| match values.get(name) {
            Some(RtcScalar::Bool(v)) => Ok(*v),
            _ => Err(invalid()),
        };
        let string = |name: &str| match values.get(name) {
            Some(RtcScalar::String(v)) => Ok(v.clone()),
            _ => Err(invalid()),
        };
        if values.get("pipewireao.correction-control.version") != Some(&RtcScalar::Int(1)) {
            return Err(invalid());
        }
        let (controller, controllers, readiness) = match values.get(&format!("{PREFIX}version")) {
            Some(RtcScalar::Int(1)) => (string(&format!("{PREFIX}controller"))?, None, None),
            Some(RtcScalar::Int(2)) => {
                let Some(RtcScalar::Int(count @ 1..=16)) =
                    values.get(&format!("{PREFIX}controller-count"))
                else {
                    return Err(invalid());
                };
                let mut names = Vec::new();
                let mut seen = BTreeSet::new();
                let mut selected = None;
                for index in 1..=*count {
                    let key = format!("{PREFIX}controller-{index}");
                    let name = string(&key)?;
                    if name.is_empty()
                        || name.len() > 128
                        || !name
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
                        || !seen.insert(name.clone())
                    {
                        return Err(invalid());
                    }
                    let proof = ControllerReadiness {
                        guarded: boolean(&format!("{key}-close-guarded"))?,
                        ready: boolean(&format!("{key}-ready"))?,
                        sequence: unsigned(&format!("{key}-observation-sequence"))?,
                        timestamp_ns: unsigned(&format!(
                            "{key}-observation-monotonic-nanoseconds"
                        ))?,
                    };
                    if binding.property == format!("{name}:closed") {
                        selected = Some((name.clone(), proof));
                    }
                    names.push(name);
                }
                let (controller, readiness) = selected.ok_or_else(invalid)?;
                (controller, Some(Arc::from(names)), Some(readiness))
            }
            _ => return Err(invalid()),
        };
        if binding.property != format!("{controller}:closed") {
            return Err(invalid());
        }
        let control = format!("pipewireao.correction-control.{}.", binding.property);
        if !string(&format!("{control}fault"))?.is_empty() {
            return Err("Correction fault is latched".into());
        }
        let timeout = match values.get(&format!("{PREFIX}reference-timeout-ms")) {
            Some(RtcScalar::Int(v @ 1..=60_000)) => *v as u64 * 1_000_000,
            _ => return Err(invalid()),
        };
        let owner = long("pipewireao.correction-control.owner-instance")?;
        let token = long(&format!("{PREFIX}request-token"))?;
        if owner <= 0 || token < 0 {
            return Err(invalid());
        }
        let running = match string("pipewireao.run-control.actual-state")?.as_str() {
            "running" => true,
            "stopped" => false,
            _ => return Err(invalid()),
        };
        let state = string(&format!("{PREFIX}state"))?;
        if !matches!(
            state.as_str(),
            "idle"
                | "pending"
                | "applied"
                | "release_pending"
                | "release_refused"
                | "released"
                | "unknown"
        ) {
            return Err(invalid());
        }
        let loop_state = string(&format!("{control}state"))?;
        if !matches!(
            loop_state.as_str(),
            "Open" | "Closed" | "Opening" | "Closing"
        ) {
            return Err(invalid());
        }
        Ok(Self {
            owner,
            token,
            release_token: unsigned(&format!("{PREFIX}release-token"))?,
            requested: unsigned(&format!("{PREFIX}requested-generation"))?,
            active: unsigned(&format!("{PREFIX}active-generation"))?,
            generation: unsigned(&format!("{PREFIX}recovery-generation"))?,
            state,
            inhibited: boolean(&format!("{PREFIX}closure-inhibited"))?,
            guarded: match &readiness {
                Some(proof) => proof.guarded,
                None => boolean(&format!("{PREFIX}close-guarded"))?,
            },
            reference: boolean(&format!("{PREFIX}reference-reached"))?,
            sequence: unsigned(&format!("{PREFIX}observation-sequence"))?,
            timestamp_ns: unsigned(&format!("{PREFIX}observation-monotonic-nanoseconds"))?,
            timeout_ns: timeout,
            running,
            closed: boolean(&binding.property)?,
            loop_requested: unsigned(&format!("{controller}:requested-generation"))?,
            loop_active: unsigned(&format!("{controller}:active-generation"))?,
            loop_state,
            loop_target: boolean(&format!("{control}requested"))?,
            controllers,
            readiness,
        })
    }
    fn fresh(&self, now: u64, after_sequence: u64) -> bool {
        self.running
            && self.reference
            && self.sequence > after_sequence
            && self.timestamp_ns > 0
            && now >= self.timestamp_ns
            && now - self.timestamp_ns < self.timeout_ns
    }
    fn first_close_ready(&self, now: u64, after_sequence: u64, partially_closed: bool) -> bool {
        let Some(proof) = &self.readiness else {
            return self.fresh(now, after_sequence);
        };
        (partially_closed || self.fresh(now, after_sequence))
            && self.running
            && proof.ready
            && proof.guarded
            && proof.sequence > after_sequence
            && proof.timestamp_ns > 0
            && now >= proof.timestamp_ns
            && now - proof.timestamp_ns < self.timeout_ns
    }
    fn coherent(&self) -> bool {
        self.loop_requested == self.loop_active
            && self.closed == self.loop_target
            && self.loop_state == if self.closed { "Closed" } else { "Open" }
    }
    fn held(&self) -> bool {
        self.inhibited
            && (self.state == "applied"
                || (self.state == "release_refused"
                    && self.generation > 0
                    && self.release_token == self.generation))
    }
    fn adopted(&self, native_generation: Option<u64>) -> bool {
        native_generation == Some(self.requested)
            && self.requested == self.active
            && self.coherent()
            && !self.closed
    }
}

#[derive(Clone, Debug)]
struct Release {
    baseline_sequence: u64,
    sent_ns: u64,
    native_generation: Option<u64>,
    verified_sequence: Option<u64>,
}
impl Release {
    fn adopted(&self, evidence: &Evidence, generation: u64) -> bool {
        evidence.adopted(self.native_generation)
            && evidence.state == "released"
            && !evidence.inhibited
            && evidence.guarded
            && evidence.release_token == generation
    }
}
#[derive(Clone, Debug)]
struct Operation {
    token: i64,
    baseline_generation: u64,
    baseline_sequence: u64,
    baseline_loop_generation: u64,
    baseline_native_generation: u64,
    sent_ns: u64,
    native_generation: Option<u64>,
    generation: Option<u64>,
    verified_sequence: Option<u64>,
    release: Option<Release>,
    close_requested: bool,
    loop_generation: Option<u64>,
    close_generation: Option<u64>,
}

fn matches_close(binding: &CorrectionLoopBinding, command: &RtcCommand) -> bool {
    matches!(command, RtcCommand::PropertiesSet { graph, values, .. }
        if graph == &binding.graph && values.len() == 1
            && values.get(&binding.property) == Some(&RtcScalar::Bool(true)))
}
fn matches_token(
    binding: &CorrectionLoopBinding,
    command: &RtcCommand,
    name: &str,
    token: i64,
) -> bool {
    matches!(command, RtcCommand::PropertiesSet { graph, values, .. }
        if graph == &binding.graph && values.len() == 1
            && values.get(&format!("{PREFIX}{name}")) == Some(&RtcScalar::Long(token)))
}
impl Operation {
    fn adopted(&self, evidence: &Evidence) -> bool {
        evidence.token == self.token
            && self.generation == Some(evidence.generation)
            && evidence.loop_active > self.baseline_loop_generation
            && if let Some(release) = &self.release {
                release.adopted(evidence, evidence.generation)
            } else {
                evidence.adopted(self.native_generation)
                    && evidence.state == "applied"
                    && evidence.inhibited
            }
    }
    fn matches_command(&self, binding: &CorrectionLoopBinding, command: &RtcCommand) -> bool {
        matches_token(binding, command, "request-token", self.token)
            || (self.release.is_some()
                && self
                    .generation
                    .and_then(|generation| i64::try_from(generation).ok())
                    .is_some_and(|generation| {
                        matches_token(binding, command, "release-token", generation)
                    }))
    }
}

#[derive(Clone, Debug)]
struct Reconciliation {
    owner: i64,
    token: i64,
    generation: u64,
    native_generation: u64,
    held_after_refusal: bool,
    loop_generation: u64,
    baseline_sequence: u64,
    started_ns: u64,
    verified_sequence: Option<u64>,
    qualified: bool,
    release: Option<Release>,
    close_generation: Option<u64>,
    retired_request: Option<String>,
}

impl Reconciliation {
    fn held(&self, evidence: &Evidence) -> bool {
        evidence.held() && (evidence.state == "release_refused") == self.held_after_refusal
    }

    fn matches_command(&self, binding: &CorrectionLoopBinding, command: &RtcCommand) -> bool {
        self.release.is_some()
            && i64::try_from(self.generation)
                .ok()
                .is_some_and(|generation| {
                    matches_token(binding, command, "release-token", generation)
                })
    }
}

#[derive(Clone, Default, Debug)]
pub(super) struct Recovery {
    evidence: Option<Evidence>,
    reference_after_sequence: u64,
    operation: Option<Operation>,
    reconciliation: Option<Reconciliation>,
    last_reply: Option<String>,
    failure: Option<String>,
    // Native contradictions cannot be retired by a new local read intent.
    owner_failure: bool,
    close_after_sequence: u64,
    close_observed: bool,
    close_accepted_at: Option<u64>,
}
impl Recovery {
    fn unresolved_first_close(
        &self,
        binding: &CorrectionLoopBinding,
        last: &RtcLastOutcome,
    ) -> bool {
        let request = match last {
            RtcLastOutcome::Unknown { request, .. }
            | RtcLastOutcome::Rejected {
                request,
                accepted: true,
                ..
            } => request,
            _ => return false,
        };
        self.evidence
            .as_ref()
            .is_some_and(|e| e.readiness.is_some() && e.guarded)
            && matches_close(binding, &request.command)
    }

    fn completed_coupled_close(&self) -> bool {
        self.failure.is_none()
            && self.evidence.as_ref().is_some_and(|e| {
                e.readiness.is_some()
                    && !e.guarded
                    && e.closed
                    && e.coherent()
                    && e.state == "released"
                    && !e.inhibited
                    && self
                        .operation
                        .as_ref()
                        .and_then(|op| op.close_generation)
                        .or_else(|| {
                            self.reconciliation
                                .as_ref()
                                .and_then(|context| context.close_generation)
                        })
                        == Some(e.loop_active)
            })
    }

    fn observe(&mut self, binding: &CorrectionLoopBinding, snapshot: &RtcSnapshot, now: u64) {
        let Some(last) = &snapshot.last else {
            return;
        };
        let request = match last {
            RtcLastOutcome::Accepted { request, .. }
            | RtcLastOutcome::Rejected { request, .. }
            | RtcLastOutcome::Unknown { request, .. } => request,
        };
        if request.generation != snapshot.generation
            || request.session_id != snapshot.session_id
            || self.last_reply.as_ref() == Some(&request.id)
        {
            return;
        }
        self.last_reply = Some(request.id.clone());
        let mut read = false;
        match last {
            RtcLastOutcome::Accepted {
                request,
                result: RtcResult::Properties { graph, values },
                ..
            } if matches!(&request.command, RtcCommand::Properties { graph: target } if target == &binding.graph)
                && graph == &binding.graph =>
            {
                if !values.keys().any(|name| name.starts_with(PREFIX)) {
                    if self.evidence.is_some() {
                        self.owner_failure = true;
                        self.failure = Some("Recovery capability disappeared".into());
                    }
                    return;
                }
                read = true;
                match Evidence::parse(binding, values) {
                    Ok(evidence) => {
                        if !evidence.running {
                            // Stop preserves the owner and recovery. A later resume
                            // still needs a successful frame after this observation.
                            self.reference_after_sequence =
                                self.reference_after_sequence.max(evidence.sequence);
                        }
                        if self.evidence.as_ref().is_some_and(|old| {
                            old.owner != evidence.owner || old.controllers != evidence.controllers
                        }) {
                            self.owner_failure = true;
                            self.failure =
                                Some("Recovery owner or controller scope changed".into());
                        }
                        if evidence.state == "unknown" {
                            self.owner_failure = true;
                            self.failure = Some("Reference recovery outcome is unknown · reconcile before continuing".into());
                        } else if evidence.state == "release_refused" {
                            if !evidence.held() || !evidence.adopted(Some(evidence.active)) {
                                self.owner_failure = true;
                                self.failure =
                                    Some("Recovery refusal readback is inconsistent".into());
                            } else if self.reconciliation.as_ref().is_none_or(|context| {
                                !context.held_after_refusal
                                    || context.native_generation != evidence.active
                            }) {
                                self.failure = Some(
                                    "Release hold was refused · correction remains held".into(),
                                );
                            }
                        }
                        self.evidence = Some(evidence);
                    }
                    Err(error) => {
                        self.owner_failure = true;
                        self.failure = Some(error);
                    }
                }
            }
            RtcLastOutcome::Accepted {
                request,
                result:
                    RtcResult::PropertiesSet {
                        graph, generations, ..
                    },
                ..
            } if graph == &binding.graph
                && matches!(&request.command, RtcCommand::PropertiesSet { graph: target, .. } if target == &binding.graph) =>
            {
                if let (Some(op), RtcCommand::PropertiesSet { values, .. }) =
                    (&mut self.operation, &request.command)
                {
                    let generation = || {
                        generations
                            .get(NODE)
                            .and_then(Option::as_ref)
                            .map(|v: &RtcGeneration| v.requested)
                    };
                    let release_token = op
                        .generation
                        .and_then(|v| i64::try_from(v).ok())
                        .map(RtcScalar::Long);
                    if values.get(&format!("{PREFIX}request-token"))
                        == Some(&RtcScalar::Long(op.token))
                        && values.len() == 1
                        && op.native_generation.is_none()
                    {
                        op.native_generation = generation();
                        if op
                            .native_generation
                            .is_none_or(|generation| generation <= op.baseline_native_generation)
                        {
                            self.owner_failure = true;
                            self.failure =
                                Some("Recovery staging has no advancing native generation".into());
                        }
                    } else if let Some(release) = &mut op.release
                        && values.get(&format!("{PREFIX}release-token")) == release_token.as_ref()
                        && values.len() == 1
                        && release.native_generation.is_none()
                    {
                        release.native_generation = generation();
                        if release.native_generation.is_none_or(|generation| {
                            op.native_generation
                                .is_none_or(|previous| generation <= previous)
                        }) {
                            self.owner_failure = true;
                            self.failure =
                                Some("Recovery release has no advancing native generation".into());
                        }
                    }
                    if values.len() == 1
                        && values.get(&binding.property) == Some(&RtcScalar::Bool(true))
                        && op
                            .release
                            .as_ref()
                            .is_some_and(|release| release.verified_sequence.is_some())
                    {
                        op.close_requested = true;
                        if self
                            .evidence
                            .as_ref()
                            .is_some_and(|e| e.controllers.is_some())
                        {
                            let (controller, _) = binding
                                .property
                                .split_once(':')
                                .expect("validated recovery controller property");
                            self.close_accepted_at = Some(now);
                            op.close_generation = generations
                                .get(controller)
                                .and_then(Option::as_ref)
                                .map(|generation| generation.requested);
                            if op.close_generation.is_none()
                                || op.close_generation
                                    != op.loop_generation.and_then(|v| v.checked_add(1))
                            {
                                self.owner_failure = true;
                                self.failure =
                                    Some("Close has no matching controller generation".into());
                            }
                        }
                    }
                }
                if let (Some(context), RtcCommand::PropertiesSet { values, .. }) =
                    (&mut self.reconciliation, &request.command)
                {
                    if values.len() == 1
                        && values.get(&format!("{PREFIX}release-token"))
                            == i64::try_from(context.generation)
                                .ok()
                                .map(RtcScalar::Long)
                                .as_ref()
                        && let Some(release) = &mut context.release
                        && release.native_generation.is_none()
                    {
                        release.native_generation = generations
                            .get(NODE)
                            .and_then(Option::as_ref)
                            .map(|generation| generation.requested);
                        if release
                            .native_generation
                            .is_none_or(|generation| generation <= context.native_generation)
                        {
                            self.owner_failure = true;
                            self.failure =
                                Some("Recovery release has no advancing native generation".into());
                        }
                    } else if values.len() == 1
                        && values.get(&binding.property) == Some(&RtcScalar::Bool(true))
                        && context
                            .release
                            .as_ref()
                            .is_some_and(|release| release.verified_sequence.is_some())
                    {
                        let controller = binding
                            .property
                            .split_once(':')
                            .map(|(node, _)| node)
                            .unwrap_or("");
                        let generation = generations
                            .get(controller)
                            .and_then(Option::as_ref)
                            .map(|generation| generation.requested);
                        if generation.is_none()
                            || generation != context.loop_generation.checked_add(1)
                        {
                            self.owner_failure = true;
                            self.failure = Some(
                                "Reconciled close has no matching controller generation".into(),
                            );
                        } else {
                            context.close_generation = generation;
                            if self
                                .evidence
                                .as_ref()
                                .is_some_and(|e| e.readiness.is_some())
                            {
                                self.close_accepted_at = Some(now);
                            }
                        }
                    }
                }
            }
            RtcLastOutcome::Rejected { .. } | RtcLastOutcome::Unknown { .. }
                if self.unresolved_first_close(binding, last)
                    || self.operation.as_ref().is_some_and(|operation| {
                        operation.matches_command(binding, &request.command)
                    })
                    || self.reconciliation.as_ref().is_some_and(|context| {
                        context.matches_command(binding, &request.command)
                    }) =>
            {
                self.reference_after_sequence = self
                    .reference_after_sequence
                    .max(self.evidence.as_ref().map_or(0, |e| e.sequence));
                self.failure =
                    Some("Recovery request failed or outcome is unknown · no retry".into())
            }
            _ => {}
        }
        if read {
            self.reconcile(now);
        }
    }
    fn reconcile(&mut self, now: u64) {
        if self.reconciliation.is_some() {
            self.reconcile_existing(now);
            return;
        }
        let (Some(e), Some(op)) = (&self.evidence, &mut self.operation) else {
            return;
        };
        if e.token > op.token
            || e.generation < op.baseline_generation
            || op
                .generation
                .is_some_and(|generation| e.generation != generation)
        {
            self.owner_failure = true;
            self.failure = Some("Recovery operation token or generation changed".into());
        }
        if e.token == op.token {
            if (matches!(e.state.as_str(), "pending" | "applied" | "release_pending")
                && !e.inhibited)
                || (e.state == "released" && e.inhibited)
                || (matches!(e.state.as_str(), "release_pending" | "released")
                    && op.release.is_none())
            {
                self.owner_failure = true;
                self.failure =
                    Some("Recovery inhibition or release changed outside this operation".into());
            }
            if e.generation > op.baseline_generation {
                op.generation.get_or_insert(e.generation);
            }
            let expected = op
                .release
                .as_ref()
                .and_then(|r| r.native_generation)
                .or(op.native_generation);
            if expected.is_some_and(|v| e.requested > v) {
                self.owner_failure = true;
                self.failure = Some("Recovery transaction generation changed".into());
            }
            if e.controllers.is_some()
                && expected == Some(e.requested)
                && op
                    .close_generation
                    .or(op.loop_generation)
                    .is_none_or(|generation| {
                        e.loop_requested != generation || e.loop_active > generation
                    })
            {
                self.owner_failure = true;
                self.failure = Some("Coupled recovery controller generation changed".into());
            }
            let applied = e.adopted(expected)
                && op.generation == Some(e.generation)
                && e.loop_active > op.baseline_loop_generation
                && e.fresh(now, self.reference_after_sequence);
            if applied && e.state == "applied" && e.inhibited && e.sequence > op.baseline_sequence {
                op.verified_sequence.get_or_insert(e.sequence);
            }
            if let Some(release) = &mut op.release
                && applied
                && e.state == "released"
                && !e.inhibited
                && e.guarded
                && Some(e.release_token) == op.generation
                && e.sequence > release.baseline_sequence
            {
                release.verified_sequence.get_or_insert(e.sequence);
            }
        }
        if e.state == "released"
            && !e.inhibited
            && !e.guarded
            && e.closed
            && e.coherent()
            && op.release.is_some()
            && e.token == op.token
            && e.controllers.is_none()
        {
            self.operation = None;
        }
    }
    fn reconcile_existing(&mut self, now: u64) {
        let (Some(e), Some(context)) = (&self.evidence, &mut self.reconciliation) else {
            return;
        };
        if e.owner != context.owner
            || e.token != context.token
            || e.generation != context.generation
        {
            self.owner_failure = true;
            self.failure = Some("Reconciled recovery owner, token or generation changed".into());
            return;
        }
        let expected = context
            .release
            .as_ref()
            .and_then(|release| release.native_generation)
            .unwrap_or(context.native_generation);
        if e.requested > expected
            || e.active > e.requested
            || e.active < context.native_generation
            || (context.release.is_none() && e.requested != context.native_generation)
            || context.release.as_ref().is_some_and(|release| {
                release.verified_sequence.is_some()
                    && (e.requested != expected || e.active != expected)
            })
        {
            self.owner_failure = true;
            self.failure = Some("Reconciled recovery transaction generation changed".into());
            return;
        }
        let initial_loop = e.loop_requested == context.loop_generation
            && e.loop_active == context.loop_generation
            && e.coherent()
            && !e.closed;
        let closing_loop = context.close_generation.is_some_and(|generation| {
            e.loop_requested == generation
                && e.loop_target
                && (e.loop_active == context.loop_generation || e.loop_active == generation)
                && matches!(e.loop_state.as_str(), "Closing" | "Closed")
        });
        if !initial_loop && !closing_loop {
            self.owner_failure = true;
            self.failure = Some("Reconciled controller generation or state changed".into());
            return;
        }
        if context.release.is_none() {
            if !context.held(e) {
                self.owner_failure = true;
                self.failure = Some("Reconciled recovery hold changed".into());
                return;
            }
            if e.requested == e.active
                && e.sequence > context.baseline_sequence
                && e.timestamp_ns > context.started_ns
                && e.fresh(now, self.reference_after_sequence)
            {
                let first = context.verified_sequence.get_or_insert(e.sequence);
                context.qualified |= e.sequence > *first;
            }
            return;
        }
        if e.state == "release_refused" && e.held() && initial_loop {
            if context.held_after_refusal
                && e.requested == context.native_generation
                && e.active == context.native_generation
            {
                // This is the held baseline until the new release is staged.
                return;
            }
            if e.adopted(
                context
                    .release
                    .as_ref()
                    .and_then(|release| release.native_generation),
            ) {
                // Retire a conclusively refused release. Another attempt needs a new
                // explicit reconciliation and release intent.
                self.reconciliation = None;
                return;
            }
        }
        if !matches!(e.state.as_str(), "applied" | "release_pending" | "released")
            || (e.state == "released") == e.inhibited
            || (e.state == "released" && e.release_token != context.generation)
        {
            self.owner_failure = true;
            self.failure = Some("Reconciled recovery inhibition or release changed".into());
            return;
        }
        let release = context.release.as_mut().expect("release checked");
        if e.state == "released"
            && e.requested == e.active
            && Some(e.requested) == release.native_generation
            && e.guarded
            && !e.closed
            && initial_loop
            && e.sequence > release.baseline_sequence
            && e.fresh(now, self.reference_after_sequence)
        {
            release.verified_sequence.get_or_insert(e.sequence);
        }
        if e.state == "released"
            && !e.guarded
            && e.closed
            && e.coherent()
            && closing_loop
            && release.verified_sequence.is_some()
            && e.controllers.is_none()
        {
            self.reconciliation = None;
        }
    }

    fn reset_allowed(&self, now: u64) -> bool {
        let Some(e) = &self.evidence else {
            return false;
        };
        if self.failure.is_some()
            || !e.running
            || e.inhibited
            || !e.coherent()
            || !matches!(e.state.as_str(), "idle" | "released")
            || e.requested != e.active
        {
            return false;
        }
        let completed = if let Some(operation) = &self.operation {
            if operation.close_requested {
                return false;
            }
            operation
                .release
                .as_ref()
                .map(|release| (release, operation.token, operation.generation))
        } else if let Some(context) = &self.reconciliation {
            if context.close_generation.is_some() {
                return false;
            }
            context
                .release
                .as_ref()
                .map(|release| (release, context.token, Some(context.generation)))
        } else {
            return true;
        };
        completed.is_some_and(|(release, token, generation)| {
            e.state == "released"
                && token == e.token
                && generation == Some(e.generation)
                && e.release_token == e.generation
                && release.native_generation == Some(e.requested)
                && release
                    .verified_sequence
                    .is_some_and(|sequence| e.sequence >= sequence)
                && e.timestamp_ns > 0
                && now >= e.timestamp_ns
                && now - e.timestamp_ns < e.timeout_ns
        })
    }
    fn check_timeout(&mut self, now: u64) {
        if self.failure.is_some() {
            return;
        }
        if let (Some(e), Some(sent)) = (&self.evidence, self.close_accepted_at)
            && !self.completed_coupled_close()
            && (now < sent || now - sent >= e.timeout_ns)
        {
            self.owner_failure = true;
            self.failure = Some("Close adoption timed out · no retry".into());
            return;
        }
        if let (Some(e), Some(context)) = (&self.evidence, &self.reconciliation) {
            let adopted = context.release.as_ref().is_some_and(|release| {
                e.owner == context.owner
                    && e.token == context.token
                    && e.generation == context.generation
                    && e.loop_requested == context.loop_generation
                    && e.loop_active == context.loop_generation
                    && release.adopted(e, context.generation)
            });
            let pending = if let Some(release) = &context.release {
                release
                    .verified_sequence
                    .is_none()
                    .then_some(release.sent_ns)
            } else {
                (!context.qualified).then_some(context.started_ns)
            };
            if pending.is_some_and(|sent| now < sent || (!adopted && now - sent >= e.timeout_ns)) {
                self.reference_after_sequence = self.reference_after_sequence.max(e.sequence);
                self.failure = Some("Recovery reconciliation timed out · no retry".into());
            }
            return;
        }
        let (Some(e), Some(op)) = (&self.evidence, &self.operation) else {
            return;
        };
        let pending = if let Some(release) = &op.release {
            release
                .verified_sequence
                .is_none()
                .then_some(release.sent_ns)
        } else {
            op.verified_sequence.is_none().then_some(op.sent_ns)
        };
        // The deadline bounds unknown command adoption. An acknowledged, adopted
        // request may still await a successful frame; freshness continues to gate
        // Release hold and Close, without turning that wait into an unknown outcome.
        if pending.is_some_and(|sent| now < sent || (!op.adopted(e) && now - sent >= e.timeout_ns))
        {
            self.reference_after_sequence = self.reference_after_sequence.max(e.sequence);
            self.failure = Some("Recovery observation timed out · no retry".into());
        }
    }
    fn holding(&self, now: u64) -> bool {
        if let (Some(e), Some(context)) = (&self.evidence, &self.reconciliation) {
            return self.failure.is_none()
                && context.qualified
                && context.release.is_none()
                && context
                    .verified_sequence
                    .is_some_and(|sequence| e.sequence > sequence)
                && e.owner == context.owner
                && e.token == context.token
                && e.generation == context.generation
                && e.requested == context.native_generation
                && e.active == context.native_generation
                && e.loop_requested == context.loop_generation
                && e.loop_active == context.loop_generation
                && context.held(e)
                && e.coherent()
                && !e.closed
                && e.timestamp_ns > context.started_ns
                && e.fresh(now, self.reference_after_sequence);
        }
        let (Some(e), Some(op)) = (&self.evidence, &self.operation) else {
            return false;
        };
        self.failure.is_none()
            && op.release.is_none()
            && op.verified_sequence.is_some_and(|v| e.sequence > v)
            && e.token == op.token
            && Some(e.generation) == op.generation
            && e.state == "applied"
            && e.inhibited
            && op.native_generation == Some(e.requested)
            && e.requested == e.active
            && e.coherent()
            && !e.closed
            && e.fresh(now, self.reference_after_sequence)
    }
    fn close_allowed(&self, now: u64, partially_closed: bool) -> bool {
        let Some(e) = &self.evidence else {
            return false;
        };
        if self.failure.is_some()
            || !e.running
            || e.inhibited
            || !e.coherent()
            || e.requested != e.active
            || matches!(
                e.state.as_str(),
                "pending" | "release_pending" | "unknown" | "release_refused"
            )
        {
            return false;
        }
        if !e.guarded {
            return self.operation.is_none()
                && self.reconciliation.is_none()
                && matches!(e.state.as_str(), "idle" | "released");
        }
        let (release, token, generation) = if let Some(op) = &self.operation {
            let Some(release) = &op.release else {
                return false;
            };
            if op.close_requested {
                return false;
            }
            (release, op.token, op.generation)
        } else if let Some(context) = &self.reconciliation {
            let Some(release) = &context.release else {
                return false;
            };
            if e.owner != context.owner
                || context.close_generation.is_some()
                || e.loop_requested != context.loop_generation
                || e.loop_active != context.loop_generation
            {
                return false;
            }
            (release, context.token, Some(context.generation))
        } else {
            return false;
        };
        release
            .verified_sequence
            .is_some_and(|sequence| e.sequence >= sequence)
            && release.native_generation == Some(e.requested)
            && e.requested == e.active
            && token == e.token
            && generation == Some(e.generation)
            && e.release_token == e.generation
            && e.state == "released"
            && !e.closed
            && e.first_close_ready(
                now,
                self.reference_after_sequence
                    .max(
                        e.readiness
                            .as_ref()
                            .map_or(0, |_| release.baseline_sequence),
                    )
                    .max(self.close_after_sequence),
                partially_closed,
            )
    }
    pub(super) fn supersedes_request(&self, id: &str) -> bool {
        self.reconciliation
            .as_ref()
            .is_some_and(|context| context.retired_request.as_deref() == Some(id))
    }
    pub(super) fn advertised(&self) -> bool {
        self.evidence.is_some() || self.failure.is_some()
    }
    fn label(&self, now: u64, close_ready: impl FnOnce() -> bool) -> Option<(&str, &str)> {
        if let Some(error) = &self.failure {
            return Some((error, error));
        }
        let e = self.evidence.as_ref()?;
        if (e.inhibited || e.guarded) && self.operation.is_none() && self.reconciliation.is_none() {
            return Some((
                "Recovery needs reconciliation",
                "Reconcile explicitly reads and qualifies the existing protected reference.",
            ));
        }
        if !e.running
            && (e.inhibited
                || e.guarded
                || self.operation.is_some()
                || self.reconciliation.is_some())
        {
            return Some((
                "Recovery paused",
                "Processing is stopped; recovery remains protected.",
            ));
        }
        if self
            .reconciliation
            .as_ref()
            .is_some_and(|context| context.release.is_none() && !self.holding(now))
        {
            return Some((
                "Waiting for reference",
                "Reconciliation requires a fresh advancing owner frame after the explicit read.",
            ));
        }
        match e.state.as_str() {
            "pending" => Some((
                "Restoring reference…",
                "Closure remains inhibited until the owner confirms the reference.",
            )),
            "applied" if self.holding(now) => Some((
                "Flat held",
                "Release hold permits manual edits while correction remains open; Close is a separate action.",
            )),
            "applied" => Some((
                "Waiting for reference",
                "A fresh successful-frame command reference is required before release.",
            )),
            "release_pending" => Some((
                "Releasing…",
                "The loop remains open while the owner confirms release.",
            )),
            "released" if e.loop_state == "Closing" => Some((
                "Closing…",
                "Waiting for owner adoption of the requested close.",
            )),
            "released" if e.guarded && close_ready() => Some((
                "Ready to close",
                "Protection is released; Close remains an explicit action.",
            )),
            "released" if e.guarded => Some((
                "Waiting for reference",
                "Fresh matching release and controller evidence is required before closing.",
            )),
            _ => None,
        }
    }
}

impl CorrectionLoops {
    /// Native hosts inject the same host monotonic clock; browser hosts leave it absent.
    pub fn update_recovery(&mut self, snapshot: &RtcSnapshot, now_ns: Option<u64>) {
        self.now_ns = if cfg!(target_arch = "wasm32") {
            None
        } else {
            now_ns
        };
        let Some(now) = self.now_ns else {
            return;
        };
        for binding in &self.bindings {
            let recovery = self.recovery.entry(binding.id.clone()).or_default();
            recovery.observe(binding, snapshot, now);
            recovery.check_timeout(now);
        }
        for binding in &self.bindings {
            let Some(scope) = self.recovery_action_scope(binding) else {
                continue;
            };
            let all_closed = scope
                .iter()
                .all(|member| self.recovery[&member.id].completed_coupled_close());
            let new_close = scope.iter().any(|member| {
                let control = &self.recovery[&member.id];
                !control.close_observed && control.completed_coupled_close()
            });
            if !all_closed && !new_close {
                continue;
            }
            let ids = scope
                .iter()
                .map(|member| member.id.clone())
                .collect::<Vec<_>>();
            for id in ids {
                let control = self.recovery.get_mut(&id).expect("verified recovery scope");
                if all_closed {
                    control.operation = None;
                    control.reconciliation = None;
                    control.close_observed = false;
                    control.close_accepted_at = None;
                    control.close_after_sequence = 0;
                } else if control.completed_coupled_close() {
                    control.close_observed = true;
                    control.close_accepted_at = None;
                } else if let Some(proof) =
                    control.evidence.as_ref().and_then(|e| e.readiness.as_ref())
                {
                    control.close_after_sequence = control.close_after_sequence.max(proof.sequence);
                }
            }
        }
    }
    fn recovery_available(&self, snapshot: &RtcSnapshot) -> bool {
        !cfg!(target_arch = "wasm32")
            && !self.lifecycle_controls_disabled
            && self.session_matches
            && !self.updates_pending
            && snapshot.connected
            && snapshot.fresh_status
            && snapshot.state == Some(RtcState::Running)
            && snapshot.session_id.is_some()
    }
    fn recovery_scope(
        &self,
        binding: &CorrectionLoopBinding,
    ) -> Option<Vec<&CorrectionLoopBinding>> {
        let proof = self.recovery.get(&binding.id)?.evidence.as_ref()?;
        let Some(names) = &proof.controllers else {
            return self
                .bindings
                .iter()
                .find(|member| *member == binding)
                .map(|member| vec![member]);
        };
        names
            .iter()
            .map(|name| {
                let property = format!("{name}:closed");
                let mut members = self
                    .bindings
                    .iter()
                    .filter(|member| member.graph == binding.graph && member.property == property);
                let member = members.next()?;
                if members.next().is_some() {
                    return None;
                }
                let evidence = self.recovery.get(&member.id)?.evidence.as_ref()?;
                (evidence.owner == proof.owner
                    && evidence.controllers == proof.controllers
                    && evidence.requested == proof.requested
                    && evidence.active == proof.active
                    && evidence.token == proof.token
                    && evidence.release_token == proof.release_token
                    && evidence.generation == proof.generation
                    && evidence.state == proof.state
                    && evidence.inhibited == proof.inhibited
                    && evidence.sequence == proof.sequence
                    && evidence.running == proof.running)
                    .then_some(member)
            })
            .collect()
    }

    // Recovery acts on the declared graph scope. Render a single set of
    // graph-wide actions in its first configured controller's row.
    fn recovery_action_scope(
        &self,
        binding: &CorrectionLoopBinding,
    ) -> Option<Vec<&CorrectionLoopBinding>> {
        let scope = self.recovery_scope(binding)?;
        (scope.first() == Some(&binding)).then_some(scope)
    }

    pub(crate) fn recovery_reset_label(
        &self,
        binding: &CorrectionLoopBinding,
    ) -> Option<&'static str> {
        let scope = self.recovery_action_scope(binding)?;
        Some(if scope.len() > 1 {
            "Reset loops"
        } else {
            "Reset"
        })
    }

    pub(crate) fn recovery_intent(
        &self,
        binding: &CorrectionLoopBinding,
        snapshot: &RtcSnapshot,
        release: bool,
    ) -> Option<LoopIntent> {
        if !self.recovery_available(snapshot) {
            return None;
        }
        let now = self.now_ns?;
        let control = self.recovery.get(&binding.id)?;
        let e = control.evidence.as_ref()?;
        let scope = self.recovery_action_scope(binding)?;
        if control.failure.is_some() || !e.running {
            return None;
        }
        if release {
            scope
                .iter()
                .all(|member| self.recovery[&member.id].holding(now))
                .then_some(LoopIntent::Release {
                    owner: e.owner,
                    token: e.token,
                })
        } else {
            if !scope
                .iter()
                .all(|member| self.recovery[&member.id].reset_allowed(now))
            {
                return None;
            }
            Some(LoopIntent::Restore {
                owner: e.owner,
                token: e.token.checked_add(1)?,
            })
        }
    }

    pub(crate) fn reconciliation_intent(
        &self,
        binding: &CorrectionLoopBinding,
        snapshot: &RtcSnapshot,
    ) -> Option<LoopIntent> {
        if !self.recovery_available(snapshot) || !self.bindings.contains(binding) {
            return None;
        }
        let scope = self.recovery_action_scope(binding)?;
        let now = self.now_ns?;
        if (snapshot.pending.is_some() && !super::background_read(snapshot))
            || !scope.iter().all(|member| {
                let control = &self.recovery[&member.id];
                let e = control.evidence.as_ref().expect("verified recovery scope");
                !control.owner_failure
                    && (control.failure.is_some()
                        || (control.operation.is_none() && control.reconciliation.is_none()))
                    && e.fresh(now, control.reference_after_sequence)
                    && !e.closed
                    && e.held()
                    && e.coherent()
                    && e.requested == e.active
                    && e.token > 0
                    && e.generation > 0
            })
        {
            return None;
        }
        let e = self.recovery.get(&binding.id)?.evidence.as_ref()?;
        Some(LoopIntent::Reconcile {
            owner: e.owner,
            token: e.token,
            native: e.requested,
            recovery: e.generation,
            controller: e.loop_active,
        })
    }

    pub(crate) fn recovery_intent_current(
        &self,
        binding: &CorrectionLoopBinding,
        intent: &LoopIntent,
        snapshot: &RtcSnapshot,
    ) -> bool {
        let current = match intent {
            LoopIntent::Reconcile { .. } => self.reconciliation_intent(binding, snapshot),
            LoopIntent::Restore { .. } => self.recovery_intent(binding, snapshot, false),
            LoopIntent::Release { .. } => self.recovery_intent(binding, snapshot, true),
            LoopIntent::Set(_) | LoopIntent::GuardedClose(_) => None,
        };
        current.as_ref() == Some(intent)
    }

    /// Recheck the exact explicit recovery intent at native dispatch.
    pub(super) fn recovery_command(
        &mut self,
        binding: &CorrectionLoopBinding,
        intent: &LoopIntent,
        snapshot: &RtcSnapshot,
        now_ns: Option<u64>,
    ) -> Result<RtcCommand, String> {
        if !self.recovery_available(snapshot) || snapshot.pending.is_some() {
            return Err("Recovery session changed; refresh before applying".into());
        }
        let now = now_ns.ok_or("Native monotonic clock is unavailable")?;
        self.update_recovery(snapshot, Some(now));
        if !self.recovery_intent_current(binding, intent, snapshot) {
            return Err("Recovery owner or operation changed; select the action again".into());
        }
        let scope = self
            .recovery_action_scope(binding)
            .ok_or("Recovery controller scope changed")?
            .into_iter()
            .cloned()
            .collect::<Vec<_>>();
        if matches!(intent, LoopIntent::Reconcile { .. }) {
            for member in &scope {
                let control = self
                    .recovery
                    .get_mut(&member.id)
                    .expect("verified recovery scope");
                let e = control.evidence.as_ref().expect("verified recovery scope");
                control.operation = None;
                control.failure = None;
                control.reconciliation = Some(Reconciliation {
                    owner: e.owner,
                    token: e.token,
                    generation: e.generation,
                    native_generation: e.requested,
                    held_after_refusal: e.state == "release_refused",
                    loop_generation: e.loop_active,
                    baseline_sequence: e.sequence,
                    started_ns: now,
                    verified_sequence: None,
                    qualified: false,
                    release: None,
                    close_generation: None,
                    retired_request: snapshot.history.iter().rev().find_map(|last| {
                        let request = match last {
                            RtcLastOutcome::Accepted { request, .. }
                            | RtcLastOutcome::Rejected { request, .. }
                            | RtcLastOutcome::Unknown { request, .. } => request,
                        };
                        super::request_matches(member, snapshot, request)
                            .then(|| request.id.clone())
                    }),
                });
            }
            return Ok(RtcCommand::Properties {
                graph: binding.graph.clone(),
            });
        }
        let selected = &self.recovery[&binding.id];
        let e = selected.evidence.as_ref().expect("verified recovery scope");
        let (name, token) = if matches!(intent, LoopIntent::Release { .. }) {
            let generation = selected
                .operation
                .as_ref()
                .and_then(|operation| operation.generation)
                .or_else(|| {
                    selected
                        .reconciliation
                        .as_ref()
                        .map(|context| context.generation)
                })
                .ok_or("Recovery generation is unknown")?;
            let token = i64::try_from(generation).map_err(|_| "Recovery generation exhausted")?;
            for member in &scope {
                let control = self
                    .recovery
                    .get_mut(&member.id)
                    .expect("verified recovery scope");
                let release = Release {
                    baseline_sequence: control
                        .evidence
                        .as_ref()
                        .expect("verified recovery scope")
                        .sequence,
                    sent_ns: now,
                    native_generation: None,
                    verified_sequence: None,
                };
                if let Some(operation) = &mut control.operation {
                    operation.release = Some(release);
                } else {
                    control
                        .reconciliation
                        .as_mut()
                        .expect("holding reconciliation")
                        .release = Some(release);
                }
            }
            ("release-token", token)
        } else {
            let token = e
                .token
                .checked_add(1)
                .ok_or("Recovery request tokens exhausted")?;
            for member in &scope {
                let control = self
                    .recovery
                    .get_mut(&member.id)
                    .expect("verified recovery scope");
                let e = control.evidence.as_ref().expect("verified recovery scope");
                control.reconciliation = None;
                control.operation = Some(Operation {
                    token,
                    baseline_generation: e.generation,
                    baseline_sequence: e.sequence,
                    baseline_loop_generation: e.loop_active,
                    baseline_native_generation: e.requested,
                    sent_ns: now,
                    native_generation: None,
                    generation: None,
                    verified_sequence: None,
                    release: None,
                    close_requested: false,
                    loop_generation: e
                        .controllers
                        .as_ref()
                        .and_then(|_| e.loop_active.checked_add(1)),
                    close_generation: None,
                });
            }
            ("request-token", token)
        };
        Ok(RtcCommand::PropertiesSet {
            guard: None,
            graph: binding.graph.clone(),
            values: [(format!("{PREFIX}{name}"), RtcScalar::Long(token))].into(),
        })
    }
    /// Report readiness using the same peer and release checks as dispatch.
    pub fn recovery_label(&self, id: &str, now_ns: u64) -> Option<(&str, &str)> {
        let control = self.recovery.get(id).filter(|proof| proof.advertised())?;
        control.label(now_ns, || {
            self.bindings
                .iter()
                .find(|binding| binding.id == id)
                .is_some_and(|binding| self.close_proof(binding, control, now_ns).is_ok())
        })
    }

    /// Ordinary hold stays available; the first close after recovery needs its owner proof.
    pub(crate) fn validate_correction_close(
        &self,
        binding: &CorrectionLoopBinding,
        snapshot: &RtcSnapshot,
        now_ns: Option<u64>,
    ) -> Result<Option<Box<RecoveryClose>>, String> {
        let capability = snapshot
            .properties
            .get(&binding.graph)
            .is_some_and(|values| values.keys().any(|name| name.starts_with(PREFIX)));
        let Some(control) = self.recovery.get(&binding.id) else {
            return if capability {
                Err("Refresh recovery evidence before closing".into())
            } else {
                Ok(None)
            };
        };
        if control.evidence.is_none() && control.failure.is_none() && !capability {
            return Ok(None);
        }
        if !self.recovery_available(snapshot) {
            return Err("Recovery inhibits close or fresh release evidence is unavailable".into());
        }
        self.close_proof(
            binding,
            control,
            now_ns.ok_or("Native monotonic clock is unavailable")?,
        )
    }

    fn close_proof(
        &self,
        binding: &CorrectionLoopBinding,
        control: &Recovery,
        now: u64,
    ) -> Result<Option<Box<RecoveryClose>>, String> {
        let mut partially_closed = false;
        let mut guard = None;
        if let Some(e) = control.evidence.as_ref().filter(|e| e.guarded) {
            let scope = self
                .recovery_scope(binding)
                .ok_or("Coupled recovery controller scope changed")?;
            let mut controllers = Vec::with_capacity(scope.len());
            for member in scope {
                let peer = &self.recovery[&member.id];
                let evidence = peer.evidence.as_ref().expect("verified recovery scope");
                if peer.failure.is_some() || !evidence.coherent() {
                    return Err("Recovery controller state changed".into());
                }
                let name = member
                    .property
                    .strip_suffix(":closed")
                    .ok_or("Invalid correction target")?;
                controllers.push((name.to_owned(), evidence.loop_active as i64));
                if evidence.closed {
                    if !peer.completed_coupled_close() {
                        return Err("Coupled recovery peer close is unverified".into());
                    }
                    partially_closed = true;
                }
            }
            // These unsigned counters came from nonnegative native Longs.
            let proof = RecoveryClose {
                owner_instance: e.owner,
                request_token: e.token,
                recovery_generation: e.generation as i64,
                release_generation: e.active as i64,
                controllers,
            };
            proof.validate()?;
            guard = Some(Box::new(proof));
        }
        if !control.close_allowed(now, partially_closed) {
            return Err("Recovery inhibits close or fresh release evidence is unavailable".into());
        }
        Ok(guard)
    }
}

#[cfg(test)]
mod tests;
