//! Events socket admission, engineering correlation and ordered retirement.
use super::projection::{CHUNK_BYTES, MAX_FULL_SAMPLE, MAX_REPLY};
use crate::{
    bridge_protocol::HEADER_LEN,
    browser_transport::Inbox,
    client::{AdapterEvent, ConnectionGeneration, RequestStage},
    engineering::{self, Event, Request},
};

pub(super) fn inbox(full_profile: bool) -> Inbox {
    // Server credit bounds one sample. Keep the callback budget for two samples
    // plus control traffic while the page is hidden.
    let (messages, bytes) = if full_profile {
        (
            2 * MAX_FULL_SAMPLE / CHUNK_BYTES + 64,
            2 * MAX_FULL_SAMPLE + 2 * MAX_REPLY,
        )
    } else {
        (300, 12 * 1024 * 1024)
    };
    Inbox::with_limits(MAX_REPLY + HEADER_LEN, messages, bytes)
}

/// Deliver the admitted prefix before reporting the socket failure. The caller
/// stops at the first invalid frame, even if later bytes look valid.
pub(super) fn frames(inbox: &mut Inbox) -> impl Iterator<Item = Result<Vec<u8>, String>> + use<> {
    let (frames, failure) = inbox.take();
    frames
        .into_iter()
        .map(|frame| Ok(frame.bytes))
        .chain(failure.map(Err))
}

#[derive(Default)]
pub(super) struct Engineering {
    pub enabled: bool,
    pub pending: Option<(u64, Request)>,
    pub diagnostic: Option<String>,
}

impl Engineering {
    /// Record a verified stage before any fallible metadata projection.
    /// Returns whether the adapter needs to refresh its control projection.
    pub fn receive(
        &mut self,
        generation: ConnectionGeneration,
        id: u64,
        payload: &[u8],
        events: &mut Vec<AdapterEvent>,
    ) -> Result<bool, String> {
        let (expected, request) = self
            .pending
            .take()
            .ok_or("Unsolicited engineering response")?;
        if expected != id {
            return Err("Engineering response correlation mismatch".into());
        }
        match engineering::decode_event(payload)? {
            Event::Enabled(enabled) => {
                if request != Request::Enable(enabled) {
                    return Err("Unexpected engineering enable acknowledgement".into());
                }
                self.enabled = enabled;
                self.diagnostic = None;
            }
            Event::Stage {
                request: local,
                stage,
            } => {
                if request.request_id() != Some(local) {
                    return Err("Engineering request identity mismatch".into());
                }
                let stage = if matches!(stage, RequestStage::Submitted)
                    && matches!(request, Request::SetProperty { .. })
                {
                    // Unlike native graph-only completion, the bridge still owns
                    // the request slot, including for momentary properties.
                    self.pending = Some((id, request));
                    RequestStage::AwaitingReceipt
                } else {
                    stage
                };
                let unknown = matches!(stage, RequestStage::Indeterminate { .. });
                events.push(AdapterEvent::RequestStage {
                    generation,
                    request: local,
                    stage,
                });
                if !unknown {
                    return Ok(false);
                }
                self.enabled = false;
            }
            Event::Rejected {
                request: local,
                reason,
            } => {
                if local != request.request_id() {
                    return Err("Engineering rejection identity mismatch".into());
                }
                if let Some(request) = local {
                    events.push(AdapterEvent::RequestStage {
                        generation,
                        request,
                        stage: RequestStage::Rejected { reason },
                    });
                } else {
                    self.enabled = false;
                    self.diagnostic = Some(reason);
                }
            }
        }
        if !self.enabled {
            events.push(AdapterEvent::EngineeringAccessRevoked { generation });
        }
        Ok(true)
    }
}

pub(super) fn retire(
    events: &mut Vec<AdapterEvent>,
    generation: ConnectionGeneration,
    diagnostic: String,
) {
    // Graphs and samples belong to a dead attachment. Correlated outcomes
    // still belong to the operator. Fence queued edits before reducing them.
    events.retain(|event| matches!(event, AdapterEvent::RequestStage { .. }));
    if !events.is_empty() {
        events.insert(0, AdapterEvent::EngineeringAccessRevoked { generation });
    }
    events.push(AdapterEvent::Disconnected {
        generation,
        diagnostic: Some(diagnostic),
    });
}

#[cfg(test)]
mod tests;
