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
