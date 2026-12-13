//! Bounded browser request transport state, independent of WebSocket and UI frames.
//!
//! Session and management codecs retain their own message validation and byte limits.
//! This module owns only receive admission, correlation and connection retirement.
//! Timestamps and timeout budgets are seconds on one monotonic clock.

use std::collections::VecDeque;

/// A message timestamped by its WebSocket callback.
pub struct Receipt {
    pub at: f64,
    pub bytes: Vec<u8>,
}

/// One browser socket's bounded binary inbox. Admission precedes the JS-to-Rust copy.
pub struct Inbox {
    messages: VecDeque<Receipt>,
    bytes: usize,
    maximum: usize,
    message_limit: usize,
    byte_limit: usize,
    pub(crate) failure: Option<String>,
}

impl Inbox {
    pub fn new(maximum: usize) -> Self {
        Self::with_limits(maximum, 4, maximum.saturating_mul(2))
    }

    pub(crate) fn with_limits(maximum: usize, message_limit: usize, byte_limit: usize) -> Self {
        Self {
            messages: VecDeque::new(),
            bytes: 0,
            maximum,
            message_limit,
            byte_limit,
            failure: None,
        }
    }

    pub fn push(
        &mut self,
        at: f64,
        size: usize,
        copy: impl FnOnce() -> Vec<u8>,
    ) -> Result<(), String> {
        if let Some(error) = &self.failure {
            return Err(error.clone());
        }
        if size > self.maximum
            || self.messages.len() >= self.message_limit
            || self
                .bytes
                .checked_add(size)
                .is_none_or(|total| total > self.byte_limit)
        {
            let error = "Browser receive limit exceeded".to_owned();
            self.fail(error.clone());
            return Err(error);
        }
        let bytes = copy();
        if bytes.len() != size {
            let error = "Browser message byte count changed".to_owned();
            self.fail(error.clone());
            return Err(error);
        }
        self.bytes += size;
        self.messages.push_back(Receipt { at, bytes });
        Ok(())
    }

    pub fn fail(&mut self, error: String) {
        self.failure.get_or_insert(error);
    }

    pub fn take(&mut self) -> (VecDeque<Receipt>, Option<String>) {
        self.bytes = 0;
        (std::mem::take(&mut self.messages), self.failure.take())
    }
}

/// One handshake and one submitted request at a time. Retirement is terminal.
pub struct Connection {
    generation: Option<u64>,
    next_id: u64,
    pending: Option<u64>,
    deadline: Option<f64>,
    request_timeout: f64,
    retired: bool,
}

impl Connection {
    pub fn new(now: f64, connect_timeout: f64, request_timeout: f64) -> Self {
        assert!(
            now.is_finite()
                && connect_timeout.is_finite()
                && connect_timeout > 0.0
                && request_timeout.is_finite()
                && request_timeout > 0.0
        );
        Self {
            generation: None,
            next_id: 0,
            pending: None,
            deadline: Some(now + connect_timeout),
            request_timeout,
            retired: false,
        }
    }

    pub fn busy(&self) -> bool {
        self.retired || self.generation.is_none() || self.pending.is_some()
    }
    pub fn retired(&self) -> bool {
        self.retired
    }

    pub fn check_deadline(&mut self, now: f64) -> Result<(), String> {
        if self.retired {
            return Err("Browser connection is retired; reconnect explicitly".into());
        }
        if !now.is_finite() || self.deadline.is_some_and(|deadline| now >= deadline) {
            let detail = if self.pending.is_some() {
                "Browser request timed out; submitted outcome unknown; no automatic retry"
            } else {
                "Browser connection timed out before Ready; reconnect explicitly"
            };
            self.retire();
            return Err(detail.into());
        }
        Ok(())
    }

    /// Prepare identity without claiming the request was sent.
    pub fn next_request(&mut self, now: f64) -> Result<(u64, u64), String> {
        // An unrelated unsent action must not consume the pending request's
        // terminal outcome. Polling reports its deadline through the owner.
        if self.busy() {
            return Err("Browser connection is unavailable or busy".into());
        }
        self.check_deadline(now)?;
        let id = self
            .next_id
            .checked_add(1)
            .ok_or("Browser request IDs exhausted")?;
        Ok((self.generation.expect("ready connection"), id))
    }

    /// Called only after WebSocket send succeeds, using the preparation timestamp.
    pub fn submitted(&mut self, id: u64, now: f64) {
        debug_assert!(!self.busy() && id == self.next_id + 1 && now.is_finite());
        self.next_id = id;
        self.pending = Some(id);
        self.deadline = Some(now + self.request_timeout);
    }

    /// The caller identifies Ready after decoding with its own protocol codec.
    pub fn receive(
        &mut self,
        generation: u64,
        id: u64,
        ready: bool,
        now: f64,
    ) -> Result<(), String> {
        self.check_deadline(now)?;
        if self.generation.is_none() {
            if generation == 0 || id != 0 || !ready {
                self.retire();
                return Err("Browser service omitted its connection identity".into());
            }
            self.generation = Some(generation);
        } else if ready || Some(generation) != self.generation || Some(id) != self.pending {
            self.retire();
            return Err("Browser response does not match its outstanding request".into());
        }
        self.pending = None;
        self.deadline = None;
        Ok(())
    }

    /// Return every validated response preceding a failure. A reply's callback
    /// time determines whether it met the deadline, even when polling is delayed.
    pub fn drain<T>(
        &mut self,
        inbox: &mut Inbox,
        now: f64,
        decode: impl Fn(&[u8]) -> Result<T, String>,
        identity: impl Fn(&T) -> (u64, u64, bool),
    ) -> (Vec<T>, Option<String>) {
        if self.retired {
            return (Vec::new(), None);
        }
        let (messages, failure) = inbox.take();
        let mut responses = Vec::with_capacity(messages.len());
        for receipt in messages {
            let result = decode(&receipt.bytes).and_then(|response| {
                let (generation, id, ready) = identity(&response);
                self.receive(generation, id, ready, receipt.at)?;
                Ok(response)
            });
            match result {
                Ok(response) => responses.push(response),
                Err(error) => {
                    self.retire();
                    return (responses, Some(error));
                }
            }
        }
        if let Some(mut detail) = failure {
            if self.pending.is_some() {
                detail.push_str("; submitted outcome unknown");
            }
            self.retire();
            return (responses, Some(detail));
        }
        (responses, self.check_deadline(now).err())
    }

    pub fn retire(&mut self) {
        self.retired = true;
        self.pending = None;
        self.deadline = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ready() -> Connection {
        let mut connection = Connection::new(0.0, 15.0, 150.0);
        connection.receive(7, 0, true, 1.0).unwrap();
        connection
    }

    #[test]
    fn idle_has_no_deadline_and_before_send_failure_consumes_no_identity() {
        let mut connection = ready();
        assert_eq!(connection.next_request(1000.0).unwrap(), (7, 1));
        assert_eq!(connection.next_request(1001.0).unwrap(), (7, 1));
        connection.submitted(1, 1001.0);
        assert!(connection.busy());
        connection.receive(7, 1, false, 1002.0).unwrap();
        assert_eq!(connection.next_request(1003.0).unwrap(), (7, 2));
    }

    #[test]
    fn deadlines_retire_without_replay_even_when_ui_clock_does_not_move() {
        let mut connection = Connection::new(10.0, 15.0, 150.0);
        assert!(connection.check_deadline(24.999).is_ok());
        assert!(
            connection
                .check_deadline(25.0)
                .unwrap_err()
                .contains("before Ready")
        );
        assert!(connection.receive(7, 0, true, 26.0).is_err());
        let mut connection = ready();
        connection.submitted(1, 2.0);
        assert!(connection.check_deadline(151.999).is_ok());
        assert!(
            connection
                .check_deadline(152.0)
                .unwrap_err()
                .contains("outcome unknown")
        );
        assert!(connection.next_request(153.0).is_err());
        assert!(connection.receive(7, 1, false, 154.0).is_err());
    }

    #[test]
    fn busy_submission_leaves_timeout_for_the_pending_owner() {
        let mut connection = ready();
        connection.submitted(1, 2.0);
        assert!(connection.next_request(152.0).is_err());
        assert!(!connection.retired());
        assert!(
            connection
                .check_deadline(152.0)
                .unwrap_err()
                .contains("outcome unknown")
        );
        assert!(connection.retired());
    }

    #[test]
    fn changed_generation_duplicate_ready_unsolicited_and_wrong_ids_retire() {
        for (generation, id, ready) in [(8, 1, false), (7, 0, true), (7, 2, false)] {
            let mut connection = self::ready();
            connection.submitted(1, 2.0);
            assert!(connection.receive(generation, id, ready, 3.0).is_err());
            assert!(connection.retired());
        }
        assert!(ready().receive(7, 1, false, 2.0).is_err());
        let mut connection = ready();
        connection.submitted(1, 2.0);
        connection.receive(7, 1, false, 3.0).unwrap();
        assert!(connection.receive(7, 1, false, 4.0).is_err());
    }

    #[test]
    fn management_receipts_precede_close_and_use_arrival_deadlines() {
        use crate::{
            management::{self, ErrorKind, Event, Response},
            simulator_settings::{Job, JobState},
        };

        let completed = Event::SimulatorJob {
            job: Job {
                id: "rebuild".into(),
                state: JobState::Complete,
                error: None,
                locator: None,
                session_id: None,
                stage: None,
            },
        };
        let rejected = Event::Error {
            kind: ErrorKind::Rejected,
            detail: "owner declined".into(),
        };
        let encode = |event| {
            management::encode_response(&Response {
                generation: 7,
                id: 1,
                event,
            })
            .unwrap()
        };
        let decode = management::decode_response;
        let identity = |reply: &Response| {
            (
                reply.generation,
                reply.id,
                matches!(reply.event, Event::Ready { .. }),
            )
        };
        for (receipt, close, expected) in [
            (
                Some((151.999, encode(completed.clone()))),
                true,
                Some("complete"),
            ),
            (Some((151.999, encode(rejected))), true, Some("rejected")),
            (
                Some((151.999, encode(completed.clone()))),
                false,
                Some("complete"),
            ),
            (Some((152.0, encode(completed.clone()))), false, None),
            (None, true, None),
            (None, false, None),
        ] {
            let mut connection = ready();
            connection.submitted(1, 2.0);
            let mut inbox = Inbox::new(management::MAX_RESPONSE);
            if let Some((at, bytes)) = receipt {
                inbox.push(at, bytes.len(), || bytes).unwrap();
            }
            if close {
                inbox.fail("closed".into());
            }
            let (responses, failure) = connection.drain(&mut inbox, 153.0, decode, identity);
            let actual = responses.first().map(|response| match &response.event {
                Event::SimulatorJob { job }
                    if job.id == "rebuild" && job.state == JobState::Complete =>
                {
                    "complete"
                }
                Event::Error {
                    kind: ErrorKind::Rejected,
                    detail,
                } if detail == "owner declined" => "rejected",
                other => panic!("unexpected receipt {other:?}"),
            });
            assert_eq!(actual, expected);
            assert_eq!(responses.len(), usize::from(expected.is_some()));
            assert_eq!(
                failure.as_deref(),
                if close {
                    Some(if expected.is_none() {
                        "closed; submitted outcome unknown"
                    } else {
                        "closed"
                    })
                } else if expected.is_none() {
                    Some("Browser request timed out; submitted outcome unknown; no automatic retry")
                } else {
                    None
                }
            );
            if failure.is_some() {
                assert!(connection.next_request(153.0).is_err());
                let late = encode(completed.clone());
                inbox.push(153.0, late.len(), || late).unwrap();
                assert!(
                    connection
                        .drain(&mut inbox, 153.0, decode, identity)
                        .0
                        .is_empty()
                );
            }
        }
    }

    #[test]
    fn inbox_bounds_copy_before_allocation_and_latch_failures() {
        let mut inbox = Inbox::new(4);
        assert!(
            inbox
                .push(0.0, 5, || panic!("oversize must not copy"))
                .is_err()
        );
        assert!(inbox.take().1.is_some());
        let mut inbox = Inbox::new(4);
        inbox.push(0.0, 4, || vec![1; 4]).unwrap();
        inbox.push(0.0, 4, || vec![2; 4]).unwrap();
        assert!(
            inbox
                .push(0.0, 1, || panic!("aggregate bound must not copy"))
                .is_err()
        );
        assert!(inbox.take().1.is_some());
        let mut inbox = Inbox::new(4);
        for _ in 0..4 {
            inbox.push(0.0, 0, Vec::new).unwrap();
        }
        assert!(
            inbox
                .push(0.0, 0, || panic!("message bound must not copy"))
                .is_err()
        );
        let mut inbox = Inbox::new(4);
        inbox.push(0.0, 3, || vec![1, 2, 3]).unwrap();
        assert_eq!(inbox.take().0[0].bytes, [1, 2, 3]);
        inbox.push(0.0, 4, || vec![4; 4]).unwrap();
    }
}
