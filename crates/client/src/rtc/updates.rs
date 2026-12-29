//! Transport-neutral ordered update sequencing. No I/O is performed here.
use super::{RtcLastOutcome, RtcRequest, RtcSnapshot};
use std::collections::VecDeque;

/// Require one graph, a nonempty scalar operation when present, and distinct artifact targets.
pub fn transaction_graph<'a>(
    scalar: Option<&'a super::RtcCommand>,
    artifacts: impl IntoIterator<Item = &'a crate::artifact::ParameterBinding>,
) -> Result<&'a str, String> {
    let mut graph = match scalar {
        Some(super::RtcCommand::PropertiesSet { graph, values, .. }) if !values.is_empty() => {
            Some(graph.as_str())
        }
        Some(super::RtcCommand::PropertiesSet { .. }) => {
            return Err("The scalar transaction is empty".into());
        }
        Some(_) => return Err("Expected a scalar property update".into()),
        None => None,
    };
    let mut targets = std::collections::BTreeSet::new();
    for binding in artifacts {
        if graph.is_some_and(|graph| graph != binding.graph) || !targets.insert(&binding.parameter)
        {
            return Err("A transaction requires one graph and unique parameter targets".into());
        }
        if targets.len() > 64 {
            return Err("At most 64 parameter targets may be staged".into());
        }
        graph = Some(&binding.graph);
    }
    graph.ok_or_else(|| "Stage at least one update operation".into())
}

/// Ordered, bounded submissions; the host owns transport and resource preparation.
pub struct UpdateBatch<T> {
    generation: u64,
    session_id: String,
    remaining: VecDeque<T>,
    waiting: Option<String>,
    acknowledged: usize,
    failed_before_send: bool,
    total: usize,
    ready: bool,
    stopped: Option<String>,
}

/// Progress determined from owned RTC snapshots.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum UpdateProgress {
    /// The submitted operation has no matching completion yet.
    Waiting,
    /// The host may submit the next staged operation.
    Ready,
    /// The sequence must end; no operation may be retried.
    Stopped(String),
    /// All operations were acknowledged.
    Complete,
}

impl<T> UpdateBatch<T> {
    /// Admit one nonempty bounded sequence against a fresh, idle session.
    pub fn new(snapshot: &RtcSnapshot, updates: Vec<T>) -> Result<Self, String> {
        if updates.is_empty() || updates.len() > 65 {
            return Err("Stage between 1 and 65 update operations".into());
        }
        if !snapshot.connected || !snapshot.fresh_status || snapshot.pending.is_some() {
            return Err("A fresh, idle RTC session is required to submit updates".into());
        }
        Ok(Self {
            generation: snapshot.generation,
            session_id: snapshot
                .session_id
                .clone()
                .ok_or("RTC session identity is missing")?,
            total: updates.len(),
            remaining: updates.into(),
            waiting: None,
            acknowledged: 0,
            failed_before_send: false,
            ready: false,
            stopped: None,
        })
    }

    /// Advance only on a matching acknowledgement; terminal stops remain stopped.
    pub fn observe(&mut self, snapshot: &RtcSnapshot) -> UpdateProgress {
        if let Some(reason) = &self.stopped {
            return UpdateProgress::Stopped(reason.clone());
        }
        self.ready = false;
        let progress = self.progress(snapshot);
        if let UpdateProgress::Stopped(reason) = &progress {
            self.stopped = Some(reason.clone());
        }
        self.ready = matches!(progress, UpdateProgress::Ready);
        progress
    }

    fn record_reply(&mut self, snapshot: &RtcSnapshot) -> Result<(), String> {
        if let Some(id) = &self.waiting
            && let Some(last) = &snapshot.last
        {
            let request = match last {
                RtcLastOutcome::Accepted { request, .. }
                | RtcLastOutcome::Rejected { request, .. }
                | RtcLastOutcome::Unknown { request, .. } => request,
            };
            if request.generation == self.generation
                && request.session_id.as_deref() == Some(&self.session_id)
                && &request.id == id
            {
                match last {
                    RtcLastOutcome::Accepted { .. } => {
                        self.acknowledged += 1;
                        self.waiting = None;
                    }
                    RtcLastOutcome::Rejected {
                        accepted,
                        rejection,
                        ..
                    } => {
                        // Dispatch removed this item from the queue even if it never reached the owner.
                        self.failed_before_send = rejection.before_send();
                        return Err(format!(
                            "Update {} — {}",
                            self.acknowledged + 1,
                            rejection.write_failure(*accepted)
                        ));
                    }
                    RtcLastOutcome::Unknown { detail, .. } => {
                        return Err(format!(
                            "Update {} has an unknown outcome: {detail}",
                            self.acknowledged + 1
                        ));
                    }
                }
            }
        }
        Ok(())
    }

    fn progress(&mut self, snapshot: &RtcSnapshot) -> UpdateProgress {
        if let Err(reason) = self.record_reply(snapshot) {
            return UpdateProgress::Stopped(reason);
        }
        if self.acknowledged == self.total {
            return UpdateProgress::Complete;
        }
        if !snapshot.connected
            || !snapshot.fresh_status
            || snapshot.generation != self.generation
            || snapshot.session_id.as_deref() != Some(&self.session_id)
        {
            return UpdateProgress::Stopped("RTC session changed or lost freshness".into());
        }
        if self.waiting.is_some() {
            if snapshot.pending.as_ref().is_some_and(|request| {
                request.generation == self.generation
                    && request.session_id.as_deref() == Some(&self.session_id)
                    && Some(&request.id) == self.waiting.as_ref()
            }) {
                return UpdateProgress::Waiting;
            }
            return UpdateProgress::Stopped(
                "Update completion is missing; outcome is unknown".into(),
            );
        }
        if snapshot.pending.is_some() {
            return UpdateProgress::Stopped(
                "Another RTC request interrupted the update sequence".into(),
            );
        }
        UpdateProgress::Ready
    }

    /// Inspect the next staged update after an observation reports readiness.
    pub fn next_update(&self) -> Option<&T> {
        self.ready.then(|| self.remaining.front()).flatten()
    }

    /// Record the one dispatched request and release its staged update.
    /// A failed admission leaves that update queued and cannot be retried automatically.
    pub fn mark_submitted(&mut self, request: &RtcRequest) -> Result<(), String> {
        if !self.ready || self.waiting.is_some() || self.remaining.is_empty() {
            return Err("The update sequence is not ready to submit".into());
        }
        if request.generation != self.generation
            || request.session_id.as_deref() != Some(&self.session_id)
        {
            self.ready = false;
            self.stopped = Some("RTC session changed before update submission".into());
            return Err(self.stopped.clone().unwrap());
        }
        self.remaining.pop_front();
        self.waiting = Some(request.id.clone());
        self.ready = false;
        Ok(())
    }

    /// Number of accepted operations, independent of active adoption.
    pub fn acknowledged(&self) -> usize {
        self.acknowledged
    }

    /// Number of operations staged when the sequence was admitted.
    pub fn total(&self) -> usize {
        self.total
    }

    /// Number of operations that have not been submitted.
    pub fn remaining(&self) -> usize {
        self.remaining.len() + usize::from(self.failed_before_send)
    }

    /// Settle queued receipts from this attachment without releasing another update.
    pub fn disconnected_status(mut self, snapshot: &RtcSnapshot) -> String {
        let outcome = self.record_reply(snapshot);
        if self.acknowledged == self.total {
            return format!("All {} operations acknowledged.", self.total);
        }
        let reason = match outcome {
            Err(reason) => reason,
            Ok(()) if self.waiting.is_some() => {
                format!("Update {} has an unknown outcome", self.acknowledged + 1)
            }
            Ok(()) => "Session disconnected".into(),
        };
        self.stopped_status(&reason)
    }

    /// Explain a stopped sequence without implying rollback or retry.
    pub fn stopped_status(&self, reason: &str) -> String {
        format!(
            "{reason}. {} of {} operations acknowledged; {} not sent. No rollback or automatic retry.",
            self.acknowledged,
            self.total,
            self.remaining()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rtc::{
        RtcCommand, RtcOutcome, RtcRejection, RtcRequest, RtcResult, RtcScalar, RtcState,
    };
    use std::collections::BTreeMap;

    fn snapshot() -> RtcSnapshot {
        RtcSnapshot {
            connected: true,
            fresh_status: true,
            generation: 7,
            session_id: Some("session-a".into()),
            state: Some(RtcState::Running),
            ..Default::default()
        }
    }
    fn scalar() -> RtcCommand {
        RtcCommand::PropertiesSet {
            guard: None,
            graph: "processing".into(),
            values: BTreeMap::from([("loop:gain".into(), RtcScalar::Float(-0.3))]),
        }
    }
    fn parameter(name: &str) -> RtcCommand {
        RtcCommand::Parameter {
            graph: "processing".into(),
            parameter: name.into(),
            element_type: "F32_LE".into(),
            dimensions: vec![3],
            schema: "test/1".into(),
            path: "/not-opened-by-state-test".into(),
        }
    }
    fn dispatch(
        batch: &mut UpdateBatch<RtcCommand>,
        snapshot: &mut RtcSnapshot,
        id: &str,
    ) -> RtcRequest {
        assert!(matches!(batch.observe(snapshot), UpdateProgress::Ready));
        let request = RtcRequest {
            id: id.into(),
            generation: snapshot.generation,
            session_id: snapshot.session_id.clone(),
            command: batch.next_update().unwrap().clone(),
        };
        batch.mark_submitted(&request).unwrap();
        snapshot.pending = Some(request.clone());
        assert!(matches!(batch.observe(snapshot), UpdateProgress::Waiting));
        request
    }
    fn acknowledge(snapshot: &mut RtcSnapshot, request: RtcRequest, outcome: RtcOutcome) {
        snapshot.pending = None;
        let result = match &request.command {
            RtcCommand::PropertiesSet { graph, .. } => RtcResult::PropertiesSet {
                graph: graph.clone(),
                generations: BTreeMap::new(),
                active_adoption_observed: outcome == RtcOutcome::Active,
            },
            RtcCommand::Parameter {
                graph, parameter, ..
            } => RtcResult::Parameter {
                graph: graph.clone(),
                parameter: parameter.clone(),
                generation: None,
                active_adoption_observed: false,
            },
            _ => unreachable!(),
        };
        snapshot.last = Some(RtcLastOutcome::Accepted {
            request,
            outcome,
            result,
        });
    }
    #[test]
    fn transaction_targets_must_be_distinct_and_belong_to_one_graph() {
        use crate::artifact::{ArrayLayout, ParameterBinding};
        use crate::rtc::{RtcCommand, RtcScalar};

        let binding = |graph: &str, parameter: &str| ParameterBinding {
            title: parameter.into(),
            graph: graph.into(),
            parameter: parameter.into(),
            shape: vec![1],
            layout: ArrayLayout::RowMajor,
            schema: String::new(),
            units: None,
        };
        let a = binding("filter", "calibration");
        let b = binding("filter", "reference");
        let foreign = binding("other", "offset");
        let scalar = RtcCommand::PropertiesSet {
            guard: None,
            graph: "filter".into(),
            values: [("loop:gain".into(), RtcScalar::Int(1))].into(),
        };
        assert_eq!(
            transaction_graph(Some(&scalar), [&a, &b]).unwrap(),
            "filter"
        );
        assert_eq!(transaction_graph(None, [&a]).unwrap(), "filter");
        assert!(transaction_graph(Some(&scalar), [&foreign]).is_err());
        assert!(transaction_graph(None, [&a, &a]).is_err());
        assert!(transaction_graph(Some(&RtcCommand::Status), [&a]).is_err());
        assert!(transaction_graph(None, []).is_err());
        let empty = RtcCommand::PropertiesSet {
            guard: None,
            graph: "filter".into(),
            values: Default::default(),
        };
        assert!(transaction_graph(Some(&empty), [&a]).is_err());
        let many = (0..65)
            .map(|index| binding("filter", &index.to_string()))
            .collect::<Vec<_>>();
        assert!(transaction_graph(Some(&scalar), &many).is_err());
    }

    #[test]
    fn admission_cannot_continue_across_a_concurrent_request_or_a_new_owner() {
        let mut snapshot = snapshot();
        let mut batch = UpdateBatch::new(&snapshot, vec![scalar(), parameter("matrix")]).unwrap();
        assert!(matches!(batch.observe(&snapshot), UpdateProgress::Ready));
        let mut request = RtcRequest {
            id: "other".into(),
            generation: snapshot.generation,
            session_id: snapshot.session_id.clone(),
            command: RtcCommand::Status,
        };
        snapshot.pending = Some(request.clone());
        assert!(
            matches!(batch.observe(&snapshot),UpdateProgress::Stopped(reason) if reason.contains("interrupted"))
        );
        snapshot.pending = None;
        assert!(matches!(
            batch.observe(&snapshot),
            UpdateProgress::Stopped(_)
        ));
        assert!(batch.next_update().is_none());

        let mut batch = UpdateBatch::new(&snapshot, vec![scalar()]).unwrap();
        assert!(matches!(batch.observe(&snapshot), UpdateProgress::Ready));
        request.command = scalar();
        request.session_id = Some("other-owner".into());
        assert!(
            batch
                .mark_submitted(&request)
                .unwrap_err()
                .contains("session changed")
        );
        assert!(matches!(
            batch.observe(&snapshot),
            UpdateProgress::Stopped(_)
        ));
        assert!(batch.next_update().is_none());
        assert_eq!(batch.acknowledged(), 0);
    }

    #[test]
    fn mixed_sequence_preserves_order_and_advances_on_acknowledgement_not_adoption() {
        let mut snapshot = snapshot();
        let mut batch = UpdateBatch::new(
            &snapshot,
            vec![scalar(), parameter("offset"), parameter("reconstructor")],
        )
        .unwrap();
        let first = dispatch(&mut batch, &mut snapshot, "first");
        assert!(matches!(first.command, RtcCommand::PropertiesSet { .. }));
        acknowledge(&mut snapshot, first, RtcOutcome::Active);
        let second = dispatch(&mut batch, &mut snapshot, "second");
        assert!(
            matches!(&second.command, RtcCommand::Parameter { parameter, .. } if parameter == "offset")
        );
        acknowledge(&mut snapshot, second, RtcOutcome::Submitted);
        let third = dispatch(&mut batch, &mut snapshot, "third");
        assert!(
            matches!(&third.command, RtcCommand::Parameter { parameter, .. } if parameter == "reconstructor")
        );
        acknowledge(&mut snapshot, third, RtcOutcome::Submitted);
        assert!(matches!(batch.observe(&snapshot), UpdateProgress::Complete));
        assert_eq!(batch.acknowledged, 3);
        // Repeated display/polling of a completed reply cannot send or count it again.
        assert!(matches!(batch.observe(&snapshot), UpdateProgress::Complete));
        assert_eq!(batch.acknowledged, 3);
    }
    #[test]
    fn failed_step_reports_what_reached_the_owner_and_never_advances() {
        for (field, accepted, label, unsent) in [
            ("parameter", Some(true), "Accepted operation failed", 1),
            ("parameter", Some(false), "Rejected by owner", 1),
            ("control.before_send", Some(false), "Not submitted", 2),
            ("bridge.before_send", Some(false), "Not submitted", 2),
            ("transport", None, "unknown outcome", 1),
        ] {
            let mut snapshot = snapshot();
            let mut batch = UpdateBatch::new(
                &snapshot,
                vec![scalar(), parameter("offset"), parameter("reconstructor")],
            )
            .unwrap();
            let first = dispatch(&mut batch, &mut snapshot, "first");
            acknowledge(&mut snapshot, first, RtcOutcome::Submitted);
            let second = dispatch(&mut batch, &mut snapshot, "second");
            snapshot.pending = None;
            snapshot.fresh_status = false;
            snapshot.last = Some(match accepted {
                None => RtcLastOutcome::Unknown {
                    request: second,
                    detail: "fixture error".into(),
                },
                Some(accepted) => RtcLastOutcome::Rejected {
                    request: second,
                    accepted,
                    rejection: RtcRejection {
                        field: field.into(),
                        message: "fixture error".into(),
                    },
                },
            });
            let UpdateProgress::Stopped(reason) = batch.observe(&snapshot) else {
                panic!("batch continued after {label}");
            };
            let message = batch.stopped_status(&reason);
            assert!(
                message.contains("Update 2") && message.contains(label),
                "{message}"
            );
            assert!(message.contains("fixture error"));
            assert_eq!(message.contains("Read back"), accepted == Some(true));
            assert!(
                message.contains(&format!(
                    "1 of 3 operations acknowledged; {unsent} not sent"
                )),
                "{message}"
            );
            assert_eq!(batch.remaining(), unsent);
            assert!(batch.next_update().is_none());
            snapshot.fresh_status = true;
            assert_eq!(batch.observe(&snapshot), UpdateProgress::Stopped(reason));
        }
    }
    #[test]
    fn disconnect_settles_the_last_receipt_without_releasing_the_unsent_suffix() {
        for (reply, before_last, expected) in [
            (
                "accepted",
                false,
                "1 of 2 operations acknowledged; 1 not sent",
            ),
            ("accepted", true, "All 2 operations acknowledged"),
            (
                "rejected",
                false,
                "Update 1 — Rejected by owner: owner refused. 0 of 2 operations acknowledged; 1 not sent",
            ),
            (
                "missing",
                false,
                "Update 1 has an unknown outcome. 0 of 2 operations acknowledged; 1 not sent",
            ),
        ] {
            let mut snapshot = snapshot();
            let mut batch =
                UpdateBatch::new(&snapshot, vec![scalar(), parameter("offset")]).unwrap();
            let mut request = dispatch(&mut batch, &mut snapshot, "first");
            if before_last {
                acknowledge(&mut snapshot, request, RtcOutcome::Active);
                request = dispatch(&mut batch, &mut snapshot, "second");
            }
            match reply {
                "accepted" => acknowledge(&mut snapshot, request, RtcOutcome::Submitted),
                "rejected" => {
                    snapshot.last = Some(RtcLastOutcome::Rejected {
                        request,
                        accepted: false,
                        rejection: RtcRejection {
                            field: "control".into(),
                            message: "owner refused".into(),
                        },
                    })
                }
                _ => {}
            }
            snapshot.pending = None;
            snapshot.connected = false;
            snapshot.session_id = None;
            assert!(batch.disconnected_status(&snapshot).contains(expected));
        }
    }

    #[test]
    fn final_acknowledgement_remains_complete_when_connection_is_lost() {
        let mut snapshot = snapshot();
        let mut batch = UpdateBatch::new(&snapshot, vec![scalar(), parameter("offset")]).unwrap();
        let first = dispatch(&mut batch, &mut snapshot, "first");
        acknowledge(&mut snapshot, first, RtcOutcome::Active);
        let second = dispatch(&mut batch, &mut snapshot, "second");
        acknowledge(&mut snapshot, second, RtcOutcome::Submitted);
        snapshot.connected = false;
        snapshot.fresh_status = false;
        snapshot.session_id = None;
        assert_eq!(batch.observe(&snapshot), UpdateProgress::Complete);
        assert_eq!(batch.acknowledged(), 2);
        assert!(batch.next_update().is_none());
    }

    #[test]
    fn stale_identity_missing_reply_and_unrelated_reply_cannot_advance() {
        for fault in 0..5 {
            let mut snapshot = snapshot();
            let mut batch =
                UpdateBatch::new(&snapshot, vec![scalar(), parameter("offset")]).unwrap();
            let mut first = dispatch(&mut batch, &mut snapshot, "first");
            match fault {
                0 => snapshot.generation += 1,
                1 => snapshot.session_id = Some("replacement".into()),
                2 => snapshot.fresh_status = false,
                3 => {
                    snapshot.pending = None;
                }
                _ => {
                    first.id = "unrelated".into();
                    acknowledge(&mut snapshot, first, RtcOutcome::Active);
                }
            }
            assert!(matches!(
                batch.observe(&snapshot),
                UpdateProgress::Stopped(_)
            ));
            assert_eq!(batch.acknowledged, 0);
            assert_eq!(batch.remaining.len(), 1);
        }
    }
    #[test]
    fn admission_requires_a_nonempty_bounded_sequence_and_fresh_session() {
        assert!(UpdateBatch::<RtcCommand>::new(&snapshot(), Vec::new()).is_err());
        assert!(UpdateBatch::new(&snapshot(), (0..66).map(|_| scalar()).collect()).is_err());
        let mut stale = snapshot();
        stale.fresh_status = false;
        assert!(UpdateBatch::new(&stale, vec![scalar()]).is_err());
        stale = snapshot();
        stale.pending = Some(RtcRequest {
            id: "busy".into(),
            generation: stale.generation,
            session_id: stale.session_id.clone(),
            command: RtcCommand::Status,
        });
        assert!(UpdateBatch::new(&stale, vec![scalar()]).is_err());
    }
    #[test]
    fn opaque_staging_releases_only_one_update_per_matching_acknowledgement() {
        let mut snapshot = snapshot();
        let mut batch = UpdateBatch::new(&snapshot, vec![11_u64, 22, 33]).unwrap();
        assert_eq!(batch.next_update(), None);
        assert_eq!(batch.observe(&snapshot), UpdateProgress::Ready);
        assert_eq!(batch.next_update(), Some(&11));
        assert_eq!(batch.remaining(), 3);
        let request = RtcRequest {
            id: "first".into(),
            generation: snapshot.generation,
            session_id: snapshot.session_id.clone(),
            command: scalar(),
        };
        batch.mark_submitted(&request).unwrap();
        assert!(batch.mark_submitted(&request).is_err());
        assert_eq!(batch.next_update(), None);
        assert_eq!(batch.remaining(), 2);
        snapshot.pending = Some(request.clone());
        assert_eq!(batch.observe(&snapshot), UpdateProgress::Waiting);
        assert_eq!(batch.next_update(), None);
        acknowledge(&mut snapshot, request, RtcOutcome::Submitted);
        assert_eq!(batch.observe(&snapshot), UpdateProgress::Ready);
        assert_eq!(batch.next_update(), Some(&22));
        assert_eq!(batch.acknowledged(), 1);
        assert_eq!(batch.total(), 3);
    }

    #[test]
    fn stopping_on_lost_completion_cannot_resume_on_a_late_acceptance() {
        let mut snapshot = snapshot();
        let mut batch = UpdateBatch::new(&snapshot, vec![scalar(), parameter("offset")]).unwrap();
        let request = dispatch(&mut batch, &mut snapshot, "first");
        snapshot.pending = None;
        let stopped = batch.observe(&snapshot);
        assert!(matches!(stopped, UpdateProgress::Stopped(_)));
        acknowledge(&mut snapshot, request.clone(), RtcOutcome::Submitted);
        assert_eq!(batch.observe(&snapshot), stopped);
        assert_eq!(batch.acknowledged(), 0);
        assert_eq!(batch.remaining(), 1);
        assert!(batch.mark_submitted(&request).is_err());
        assert!(batch.next_update().is_none());
    }

    #[test]
    fn identical_request_id_from_another_generation_or_session_cannot_acknowledge() {
        for different_session in [false, true] {
            let mut snapshot = snapshot();
            let mut batch =
                UpdateBatch::new(&snapshot, vec![scalar(), parameter("offset")]).unwrap();
            let mut request = dispatch(&mut batch, &mut snapshot, "first");
            if different_session {
                request.session_id = Some("replacement".into());
            } else {
                request.generation += 1;
            }
            acknowledge(&mut snapshot, request, RtcOutcome::Submitted);
            assert!(matches!(
                batch.observe(&snapshot),
                UpdateProgress::Stopped(_)
            ));
            assert_eq!(batch.acknowledged(), 0);
            assert_eq!(batch.remaining(), 1);
        }
    }
}
