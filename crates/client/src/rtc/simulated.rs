//! Deterministic RTC reply source for target-neutral client and panel tests.

use super::{RtcEvent, RtcReply, RtcRequest};

#[derive(Default)]
pub struct RtcSimulatedAdapter {
    pending: Option<RtcRequest>,
    event: Option<RtcEvent>,
}

impl RtcSimulatedAdapter {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn submit(&mut self, request: RtcRequest) -> Result<(), String> {
        if self.pending.is_some() || self.event.is_some() {
            return Err("simulated RTC request slot is occupied".into());
        }
        self.pending = Some(request);
        Ok(())
    }

    pub fn respond(&mut self, reply: RtcReply) -> Result<(), String> {
        let request = self
            .pending
            .as_ref()
            .ok_or("no simulated RTC request is pending")?;
        if request.id != reply.id {
            return Err("simulated RTC reply ID mismatch".into());
        }
        self.event = Some(RtcEvent::Reply {
            generation: request.generation,
            reply,
        });
        self.pending = None;
        Ok(())
    }

    pub fn unknown(&mut self, detail: String) -> Result<(), String> {
        let request = self
            .pending
            .take()
            .ok_or("no simulated RTC request is pending")?;
        self.event = Some(RtcEvent::Unknown {
            generation: request.generation,
            id: request.id,
            detail,
        });
        Ok(())
    }

    pub fn poll(&mut self) -> Option<RtcEvent> {
        self.event.take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rtc::RtcCommand;

    #[test]
    fn mismatched_reply_cannot_take_the_pending_slot_or_be_replayed() {
        let mut adapter = RtcSimulatedAdapter::new();
        let mut reply = RtcReply {
            id: "stale".into(),
            session_id: Some("owner".into()),
            accepted: Some(false),
            state: None,
            response: Err(crate::rtc::RtcRejection {
                field: "group".into(),
                message: "unavailable".into(),
            }),
        };
        assert!(adapter.respond(reply.clone()).is_err());
        adapter
            .submit(RtcRequest {
                generation: 9,
                id: "current".into(),
                session_id: reply.session_id.clone(),
                command: RtcCommand::StartGroup {
                    group: "processing".into(),
                },
            })
            .unwrap();
        assert!(adapter.respond(reply.clone()).is_err());
        assert!(adapter.poll().is_none());
        reply.id = "current".into();
        adapter.respond(reply.clone()).unwrap();
        assert!(adapter.respond(reply.clone()).is_err());
        assert_eq!(
            adapter.poll(),
            Some(RtcEvent::Reply {
                generation: 9,
                reply
            })
        );
        assert!(adapter.poll().is_none());
    }

    #[test]
    fn single_slot_and_unknown_preserve_identity() {
        let mut adapter = RtcSimulatedAdapter::new();
        let request = RtcRequest {
            id: "id".into(),
            generation: 2,
            session_id: Some("s".into()),
            command: RtcCommand::SessionStart,
        };
        adapter.submit(request.clone()).unwrap();
        assert!(adapter.submit(request.clone()).is_err());
        adapter.unknown("lost reply".into()).unwrap();
        assert!(adapter.submit(request).is_err());
        assert!(
            matches!(adapter.poll(), Some(RtcEvent::Unknown { generation: 2, id, .. }) if id == "id")
        );
    }
}
