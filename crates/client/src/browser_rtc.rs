//! Optional browser RTC transport with bounded selection and reply waits.

use crate::rtc_bridge::{Action, Event, Response};
#[cfg(any(test, target_arch = "wasm32"))]
use crate::{browser_transport::Receipt, rtc::RtcEvent};

// The native adapter has a 30-second budget. Leave time for the browser
// WebSocket handshake and delivery of the native outcome.
#[cfg(any(test, target_arch = "wasm32"))]
const TIMEOUT_SECONDS: f64 = 45.0;

#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
fn adapter_action(
    profile: crate::rtc_bridge::Profile,
    request: crate::rtc::RtcAdapterRequest,
    artifact: Option<crate::management::PreparedToken>,
) -> Result<Action, String> {
    use crate::rtc::{RtcAdapterRequest, RtcCapabilities, RtcCommand};
    use crate::rtc_bridge::Profile;
    match profile {
        Profile::Restricted => RtcCapabilities::BRIDGE,
        Profile::Full => RtcCapabilities::BRIDGE_FULL,
    }
    .check(&request)?;
    match (request, artifact) {
        (RtcAdapterRequest::Command(request), Some(token))
            if profile == Profile::Full && token != 0
                && matches!(&request.command, RtcCommand::Parameter { path, .. } if path.is_empty()) => {
            Ok(Action::PreparedParameter { request, token })
        }
        (_, Some(_)) => Err("A prepared artifact handle is valid only for its parameter request".into()),
        (RtcAdapterRequest::Command(request), None) if matches!(request.command, RtcCommand::Parameter { .. }) =>
            Err("Browser parameter updates require a prepared artifact handle; native paths are not accepted".into()),
        (RtcAdapterRequest::Enable(enabled), None) => Ok(Action::Enable(enabled)),
        (RtcAdapterRequest::Command(request), None) => Ok(Action::Command(request)),
        (RtcAdapterRequest::DmOffset {request,view_id,source,values,settings}, None) => Ok(Action::DmOffset {request,view_id,source,values,settings}),
    }
}

#[cfg_attr(not(any(test, target_arch = "wasm32")), allow(dead_code))]
fn close_diagnostic(reason: &str, pending: bool) -> String {
    let reason = reason.trim();
    let detail = if reason.is_empty() {
        "RTC control connection closed"
    } else {
        reason
    };
    if pending {
        format!("{detail}; pending outcomes remain unknown")
    } else {
        detail.to_owned()
    }
}

#[cfg(any(test, target_arch = "wasm32"))]
enum Failure {
    Detail(String),
    Closed(String),
}

#[cfg(any(test, target_arch = "wasm32"))]
struct Correlation {
    generation: Option<u64>,
    next_id: u64,
    pending: Option<(u64, Pending)>,
    deadline: Option<f64>,
    retired: bool,
}

#[cfg(any(test, target_arch = "wasm32"))]
enum Pending {
    Enable(bool),
    Command { id: String, mutation: bool },
}

#[cfg(any(test, target_arch = "wasm32"))]
impl Correlation {
    fn new(now: f64) -> Self {
        Self {
            generation: None,
            next_id: 0,
            pending: None,
            deadline: Some(now + TIMEOUT_SECONDS),
            retired: false,
        }
    }

    fn busy(&self) -> bool {
        self.retired || self.generation.is_none() || self.pending.is_some()
    }

    fn next(&self, action: &Action) -> Result<(u64, u64), String> {
        if self.busy() {
            return Err("RTC control connection is not ready or is busy".into());
        }
        let generation = self.generation.ok_or("RTC selection missing")?;
        let request = match action {
            Action::Enable(_) => None,
            Action::PreparedParameter { request, .. }
            | Action::Command(request)
            | Action::Loop { request, .. }
            | Action::DmOffset { request, .. } => Some(request),
        };
        if request.is_some_and(|request| request.generation != generation) {
            return Err("RTC request generation does not match selection".into());
        }
        Ok((
            generation,
            self.next_id
                .checked_add(1)
                .ok_or("RTC bridge request IDs exhausted")?,
        ))
    }

    fn sent(&mut self, id: u64, action: &Action, now: f64) {
        self.next_id = id;
        let request = match action {
            Action::Enable(enabled) => Pending::Enable(*enabled),
            Action::PreparedParameter { request, .. }
            | Action::Loop { request, .. }
            | Action::Command(request)
            | Action::DmOffset { request, .. } => Pending::Command {
                id: request.id.clone(),
                mutation: request.command.is_mutation(),
            },
        };
        self.pending = Some((id, request));
        self.deadline = Some(now + TIMEOUT_SECONDS);
    }

    fn check_deadline(&self, now: f64) -> Result<(), String> {
        if self.deadline.is_none_or(|deadline| now < deadline) {
            return Ok(());
        }
        let detail = match &self.pending {
            None => "RTC attachment timed out before verified selection",
            Some((_, Pending::Enable(_))) => "RTC write enablement timed out",
            Some((_, Pending::Command { mutation: true, .. })) => {
                "RTC request timed out. The submitted outcome is unknown"
            }
            Some((
                _,
                Pending::Command {
                    mutation: false, ..
                },
            )) => "RTC read timed out",
        };
        Err(detail.into())
    }

    fn retire(&mut self) {
        self.retired = true;
        self.pending = None;
        self.deadline = None;
    }

    fn fail(
        &mut self,
        mut responses: Vec<Response>,
        failure: Failure,
    ) -> Result<Vec<Response>, String> {
        let detail = match failure {
            Failure::Detail(detail) => detail,
            Failure::Closed(reason) => close_diagnostic(&reason, self.pending.is_some()),
        };
        self.retire();
        let Some(generation) = self.generation else {
            return Err(detail);
        };
        responses.push(Response {
            generation,
            id: 0,
            event: Event::Rtc(RtcEvent::ConnectionLost { generation, detail }),
        });
        Ok(responses)
    }

    fn drain(
        &mut self,
        profile: crate::rtc_bridge::Profile,
        messages: std::collections::VecDeque<Receipt>,
        failure: Option<Failure>,
        now: f64,
    ) -> Result<Vec<Response>, String> {
        if self.retired {
            return Ok(Vec::new());
        }
        let mut responses = Vec::with_capacity(messages.len());
        for receipt in messages {
            let result = crate::rtc_bridge::decode_response_for(profile, &receipt.bytes).and_then(
                |response| {
                    self.receive(&response, receipt.at)?;
                    Ok(response)
                },
            );
            match result {
                Ok(response) => {
                    responses.push(response);
                    if self.retired {
                        return Ok(responses);
                    }
                }
                Err(detail) => return self.fail(responses, Failure::Detail(detail)),
            }
        }
        if let Some(failure) = failure {
            return self.fail(responses, failure);
        }
        if let Err(detail) = self.check_deadline(now) {
            return self.fail(responses, Failure::Detail(detail));
        }
        Ok(responses)
    }

    fn receive(&mut self, response: &Response, at: f64) -> Result<(), String> {
        self.check_deadline(at)?;
        if let Event::Rtc(event) = &response.event {
            let generation = match event {
                RtcEvent::ConnectionLost { generation, .. }
                | RtcEvent::Reply { generation, .. }
                | RtcEvent::Unknown { generation, .. }
                | RtcEvent::NotSent { generation, .. } => *generation,
            };
            if generation != response.generation {
                return Err("RTC event generation differs from envelope".into());
            }
        }
        if self.generation.is_none() {
            if response.id == 0
                && response.generation != 0
                && let Event::Rejected(detail) = &response.event
            {
                // Preserve a failed verification's reason without establishing
                // a generation or authorizing any command on this connection.
                return Err(format!("RTC attachment rejected: {detail}"));
            }
            if response.id != 0
                || response.generation == 0
                || !matches!(response.event, Event::Selected(_))
            {
                return Err("RTC bridge omitted its verified selection".into());
            }
            self.generation = Some(response.generation);
            self.deadline = None;
            return Ok(());
        }
        if Some(response.generation) != self.generation {
            return Err("RTC bridge generation changed".into());
        }
        if response.id == 0
            && matches!(
                response.event,
                Event::Loops(_) | Event::ManagementContext { .. }
            )
        {
            return Ok(());
        }
        if response.id == 0 && matches!(response.event, Event::Rtc(RtcEvent::ConnectionLost { .. }))
        {
            self.retire();
            return Ok(());
        }
        let Some((id, inner_id)) = &self.pending else {
            return Err("Unexpected RTC bridge response".into());
        };
        if *id != response.id {
            return Err("RTC bridge response identity does not match pending request".into());
        }
        let matches = match (&response.event, inner_id) {
            (Event::Rejected(_), _) => true,
            (Event::Enabled(enabled), Pending::Enable(requested)) => enabled == requested,
            (Event::Rtc(RtcEvent::Reply { reply, .. }), Pending::Command { id, .. }) => {
                &reply.id == id
            }
            (
                Event::Rtc(
                    RtcEvent::Unknown { id: actual, .. } | RtcEvent::NotSent { id: actual, .. },
                ),
                Pending::Command { id, .. },
            ) => actual == id,
            _ => false,
        };
        if !matches {
            return Err("RTC response kind or nested identity does not match request".into());
        }
        self.pending = None;
        self.deadline = None;
        Ok(())
    }
}

// Only called after transport correlation validation.
#[cfg_attr(not(any(test, target_arch = "wasm32")), allow(dead_code))]
fn adapter_event(response: Response) -> crate::rtc::RtcAdapterEvent {
    use crate::rtc::RtcAdapterEvent;
    match response.event {
        Event::ManagementContext { .. } => {
            unreachable!("management capability is consumed by the owning browser transport")
        }
        Event::Loops(_) => unreachable!("loop presentation is consumed by the browser transport"),
        Event::Selected(session) => RtcAdapterEvent::Selected {
            generation: response.generation,
            session,
        },
        Event::Enabled(enabled) => RtcAdapterEvent::Enabled(enabled),
        Event::Rtc(event) => RtcAdapterEvent::Rtc(event),
        Event::Rejected(detail) => RtcAdapterEvent::Rejected(detail),
    }
}

#[cfg(target_arch = "wasm32")]
mod socket {
    use super::{Correlation, Failure, Receipt};
    use crate::rtc_bridge::{self, Action, Request, Response};
    use js_sys::{Array, ArrayBuffer, Uint8Array};
    use std::{cell::RefCell, collections::VecDeque, rc::Rc};
    use wasm_bindgen::{JsCast, closure::Closure};
    use web_sys::{BinaryType, CloseEvent, Event, MessageEvent, WebSocket};

    fn now_sec() -> f64 {
        web_sys::window()
            .expect("browser window")
            .performance()
            .expect("browser performance clock")
            .now()
            / 1000.0
    }

    const MAX_QUEUED_MESSAGES: usize = 16;
    const MAX_QUEUED_BYTES: usize = 2 * rtc_bridge::MAX_MESSAGE;

    #[derive(Default)]
    struct Inbox {
        messages: VecDeque<Receipt>,
        bytes: usize,
        failure: Option<Failure>,
    }

    /// One explicitly attached control connection, with at most one request pending.
    pub struct BrowserRtc {
        ws: WebSocket,
        inbox: Rc<RefCell<Inbox>>,
        correlation: Correlation,
        profile: rtc_bridge::Profile,
        loops: Option<Vec<rtc_bridge::LoopControl>>,
        management_context: Option<(crate::simulator_settings::SessionFence, String)>,
        _message: Closure<dyn FnMut(MessageEvent)>,
        _error: Closure<dyn FnMut(Event)>,
        _close: Closure<dyn FnMut(CloseEvent)>,
    }

    impl BrowserRtc {
        /// Attach only after an explicit operator action. This does not enable updates.
        pub fn connect(
            origin: &str,
            token: &str,
            repaint: impl Fn() + 'static,
        ) -> Result<Self, String> {
            Self::connect_with_profile(origin, token, rtc_bridge::Profile::Restricted, repaint)
        }

        /// Use only the profile explicitly advertised by the configured host.
        pub fn connect_with_profile(
            origin: &str,
            token: &str,
            profile: rtc_bridge::Profile,
            repaint: impl Fn() + 'static,
        ) -> Result<Self, String> {
            Self::connect_selected(origin, token, profile, None, repaint)
        }
        /// Connect one explicit opaque broker selection; fresh native attachment remains required.
        pub fn connect_selected(
            origin: &str,
            token: &str,
            profile: rtc_bridge::Profile,
            attachment: Option<&str>,
            repaint: impl Fn() + 'static,
        ) -> Result<Self, String> {
            if attachment.is_some_and(|id| {
                id.len() != 48
                    || !id
                        .bytes()
                        .all(|value| value.is_ascii_digit() || (b'a'..=b'f').contains(&value))
            }) {
                return Err("Invalid opaque session attachment".into());
            }
            let base = if let Some(authority) = origin.strip_prefix("https://") {
                format!("wss://{authority}")
            } else if let Some(authority) = origin.strip_prefix("http://") {
                format!("ws://{authority}")
            } else {
                return Err("RTC bridge requires the browser origin".into());
            };
            let protocols = Array::new();
            protocols.push(&profile.protocol().into());
            if !token.is_empty() {
                protocols.push(&format!("token.{token}").into());
            }
            let suffix = attachment.map_or_else(String::new, |id| format!("?attachment={id}"));
            let started = now_sec();
            let ws = WebSocket::new_with_str_sequence(&format!("{base}/rtc{suffix}"), &protocols)
                .map_err(|_| "Could not attach RTC controls")?;
            ws.set_binary_type(BinaryType::Arraybuffer);
            let inbox = Rc::new(RefCell::new(Inbox::default()));
            let repaint: Rc<dyn Fn()> = Rc::new(repaint);
            let message_inbox = Rc::clone(&inbox);
            let message_ws = ws.clone();
            let message_repaint = Rc::clone(&repaint);
            let message = Closure::wrap(Box::new(move |event: MessageEvent| {
                let at = now_sec();
                let mut inbox = message_inbox.borrow_mut();
                if inbox.failure.is_some() {
                    return;
                }
                let data = event.data().dyn_into::<ArrayBuffer>();
                let result = data
                    .map_err(|_| "RTC bridge sent non-binary data")
                    .and_then(|data| {
                        let bytes = Uint8Array::new(&data);
                        let len = bytes.length() as usize;
                        if len > rtc_bridge::MAX_MESSAGE
                            || inbox.messages.len() >= MAX_QUEUED_MESSAGES
                            || inbox
                                .bytes
                                .checked_add(len)
                                .is_none_or(|n| n > MAX_QUEUED_BYTES)
                        {
                            return Err("RTC bridge receive limit exceeded");
                        }
                        inbox.bytes += len;
                        inbox.messages.push_back(Receipt {
                            at,
                            bytes: bytes.to_vec(),
                        });
                        Ok(())
                    });
                if let Err(detail) = result {
                    inbox.failure = Some(Failure::Detail(detail.into()));
                    let _ = message_ws.close();
                }
                drop(inbox);
                message_repaint();
            }) as Box<dyn FnMut(MessageEvent)>);
            ws.set_onmessage(Some(message.as_ref().unchecked_ref()));
            let error_inbox = Rc::clone(&inbox);
            let error_repaint = Rc::clone(&repaint);
            let error = Closure::wrap(Box::new(move |_: Event| {
                error_inbox.borrow_mut().failure.get_or_insert_with(|| {
                    Failure::Detail("RTC controls unavailable or connection failed".into())
                });
                error_repaint();
            }) as Box<dyn FnMut(Event)>);
            let close_inbox = Rc::clone(&inbox);
            let close_repaint = Rc::clone(&repaint);
            let close = Closure::wrap(Box::new(move |event: CloseEvent| {
                close_inbox
                    .borrow_mut()
                    .failure
                    .get_or_insert_with(|| Failure::Closed(event.reason()));
                close_repaint();
            }) as Box<dyn FnMut(CloseEvent)>);
            ws.set_onerror(Some(error.as_ref().unchecked_ref()));
            ws.set_onclose(Some(close.as_ref().unchecked_ref()));
            Ok(Self {
                ws,
                inbox,
                correlation: Correlation::new(started),
                profile,
                loops: None,
                management_context: None,
                _message: message,
                _error: error,
                _close: close,
            })
        }

        /// Drain a management capability received only on this verified full RTC
        /// transport. It must be bound on the separate management socket before
        /// session-scoped management can use that native context.
        pub fn take_management_context(
            &mut self,
        ) -> Option<(crate::simulator_settings::SessionFence, String)> {
            self.management_context.take()
        }

        /// Drain host-authored loop presentation; it never changes enablement.
        pub fn take_loop_controls(&mut self) -> Option<Vec<rtc_bridge::LoopControl>> {
            self.loops.take()
        }

        /// Submit one deliberate host-authored choice without retry.
        pub fn submit_loop(
            &mut self,
            request: crate::rtc::RtcRequest,
            loop_id: String,
            intent: rtc_bridge::LoopIntent,
            graph_serial: u64,
        ) -> Result<(), String> {
            if self.profile != rtc_bridge::Profile::Full {
                return Err("Loop intent requires full profile".into());
            }
            self.transport_submit(Action::Loop {
                request,
                loop_id,
                intent,
                graph_serial,
            })
        }

        /// Whether a response is still outstanding, including an opt-in change.
        pub fn busy(&self) -> bool {
            self.correlation.busy()
        }

        /// Send exactly once. Requests are never retained for reconnection or retry.
        fn transport_submit(&mut self, action: Action) -> Result<(), String> {
            if self.busy() || self.ws.ready_state() != WebSocket::OPEN {
                return Err("RTC control connection is not ready or is busy".into());
            }
            let (generation, id) = self.correlation.next(&action)?;
            let request = Request {
                generation,
                id,
                action,
            };
            let bytes = rtc_bridge::encode_request_for(self.profile, &request)?;
            if self.ws.buffered_amount() as usize + bytes.len() > rtc_bridge::MAX_MESSAGE {
                return Err("RTC bridge send limit exceeded".into());
            }
            self.ws
                .send_with_u8_array(&bytes)
                .map_err(|_| "RTC bridge send failed")?;
            self.correlation.sent(id, &request.action, now_sec());
            Ok(())
        }

        /// Drain a bounded callback inbox. Any invalid envelope retires the connection.
        fn transport_poll(&mut self) -> Result<Vec<Response>, String> {
            if self.correlation.retired {
                return Ok(Vec::new());
            }
            let (messages, failure) = {
                let mut inbox = self.inbox.borrow_mut();
                inbox.bytes = 0;
                (std::mem::take(&mut inbox.messages), inbox.failure.take())
            };
            let responses = self
                .correlation
                .drain(self.profile, messages, failure, now_sec());
            if self.correlation.retired {
                self.close();
            }
            responses
        }

        fn close(&self) {
            self.ws.set_onmessage(None);
            self.ws.set_onerror(None);
            self.ws.set_onclose(None);
            let _ = self.ws.close();
        }
    }

    impl crate::rtc::RtcAdapter for BrowserRtc {
        type Artifact = crate::management::PreparedToken;

        fn capabilities(&self) -> crate::rtc::RtcCapabilities {
            match self.profile {
                rtc_bridge::Profile::Restricted => crate::rtc::RtcCapabilities::BRIDGE,
                rtc_bridge::Profile::Full => crate::rtc::RtcCapabilities::BRIDGE_FULL,
            }
        }
        fn busy(&self) -> bool {
            BrowserRtc::busy(self)
        }

        fn submit(
            &mut self,
            request: crate::rtc::RtcAdapterRequest,
            artifact: Option<Self::Artifact>,
        ) -> Result<(), String> {
            let action = super::adapter_action(self.profile, request, artifact)?;
            self.transport_submit(action)
        }

        fn poll(&mut self) -> Result<Vec<crate::rtc::RtcAdapterEvent>, String> {
            let responses = self.transport_poll()?;
            let mut events = Vec::new();
            for response in responses {
                match response.event {
                    rtc_bridge::Event::Loops(loops) => self.loops = Some(loops),
                    rtc_bridge::Event::ManagementContext { fence, capability } => {
                        self.management_context = Some((fence, capability))
                    }
                    _ => events.push(super::adapter_event(response)),
                }
            }
            Ok(events)
        }
    }

    impl Drop for BrowserRtc {
        fn drop(&mut self) {
            self.close();
        }
    }
}

#[cfg(target_arch = "wasm32")]
pub use socket::BrowserRtc;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rtc::{
        RtcCommand, RtcRequest, RtcSelectedSession, RtcSessionLifecycle, RtcSessionRecord,
    };

    fn selected() -> Response {
        Response {
            generation: 19,
            id: 0,
            event: Event::Selected(RtcSelectedSession {
                record: RtcSessionRecord {
                    label: "test".into(),
                    session_id: "owner".into(),
                    owner_pid: 42,
                    incarnation: 1,
                    remote: "fixture".into(),
                    node_name: "session".into(),
                },
                global_id: 3,
                object_serial: 4,
                query_token: 5,
                lifecycle: RtcSessionLifecycle::Running,
            }),
        }
    }
    fn command() -> Action {
        Action::Command(RtcRequest {
            id: "gui-19-1".into(),
            generation: 19,
            session_id: None,
            command: RtcCommand::Status,
        })
    }

    #[test]
    fn queued_reply_precedes_loss_and_invalid_envelopes_end_delivery() {
        use crate::rtc::{RtcOutcome, RtcReply, RtcResult, RtcState};
        use crate::rtc_bridge::{Profile, encode_response};

        let reply = Response {
            generation: 19,
            id: 1,
            event: Event::Rtc(RtcEvent::Reply {
                generation: 19,
                reply: RtcReply {
                    accepted: Some(true),
                    id: "gui-19-1".into(),
                    session_id: Some("owner".into()),
                    state: Some(RtcState::Running),
                    response: Ok((
                        RtcOutcome::Observed,
                        RtcResult::Status {
                            lifecycle_state: RtcState::Running,
                            running: true,
                            owned_nodes: 0,
                            owned_links: 0,
                            discarded_buffers: 0,
                        },
                    )),
                },
            }),
        };
        let valid = encode_response(&reply).unwrap();
        let invalid = encode_response(&Response {
            id: 2,
            ..reply.clone()
        })
        .unwrap();
        for (messages, resolved, detail) in [
            (vec![valid.clone()], true, "closed"),
            (vec![], false, "closed; pending outcomes remain unknown"),
            (
                vec![invalid.clone(), valid.clone()],
                false,
                "RTC bridge response identity does not match pending request",
            ),
            (
                vec![valid.clone(), invalid],
                true,
                "Unexpected RTC bridge response",
            ),
        ] {
            let mut correlation = Correlation::new(0.0);
            correlation.receive(&selected(), 1.0).unwrap();
            correlation.sent(1, &command(), 2.0);
            let responses = correlation
                .drain(
                    Profile::Restricted,
                    messages
                        .into_iter()
                        .map(|bytes| Receipt { at: 3.0, bytes })
                        .collect(),
                    Some(Failure::Closed("closed".into())),
                    100.0,
                )
                .unwrap();
            let loss = Response {
                generation: 19,
                id: 0,
                event: Event::Rtc(RtcEvent::ConnectionLost {
                    generation: 19,
                    detail: detail.into(),
                }),
            };
            let expected = if resolved {
                vec![reply.clone(), loss]
            } else {
                vec![loss]
            };
            assert_eq!(responses, expected);
        }
    }

    #[test]
    fn expiry_retires_the_browser_and_distinguishes_reads_from_unknown_writes() {
        let mut waiting = Correlation::new(0.0);
        let drain = |connection: &mut Correlation, at| {
            connection.drain(
                crate::rtc_bridge::Profile::Full,
                Default::default(),
                None,
                at,
            )
        };
        assert!(
            drain(&mut waiting, TIMEOUT_SECONDS)
                .unwrap_err()
                .contains("before verified selection")
        );
        assert!(waiting.retired);

        let mut mutation = command();
        let Action::Command(request) = &mut mutation else {
            unreachable!()
        };
        request.command = RtcCommand::SessionStop;
        request.session_id = Some("owner".into());
        for (action, reason) in [
            (Action::Enable(true), "enablement timed out"),
            (command(), "read timed out"),
            (mutation, "outcome is unknown"),
        ] {
            let mut connection = Correlation::new(0.);
            connection.receive(&selected(), 1.).unwrap();
            let (_, id) = connection.next(&action).unwrap();
            connection.sent(id, &action, 2.);
            assert!(
                drain(&mut connection, 1. + TIMEOUT_SECONDS)
                    .unwrap()
                    .is_empty()
            );
            let loss = drain(&mut connection, 2. + TIMEOUT_SECONDS).unwrap();
            assert!(matches!(loss.as_slice(), [Response {
                generation:19,id:0,event:Event::Rtc(RtcEvent::ConnectionLost{generation:19, detail})
            }] if detail.contains(reason)));
            assert!(connection.next(&action).is_err());
            assert!(
                drain(&mut connection, 3. + TIMEOUT_SECONDS)
                    .unwrap()
                    .is_empty()
            );
        }
    }

    #[test]
    fn initial_rejection_keeps_its_reason_without_verifying_a_session() {
        let mut correlation = Correlation::new(0.0);
        let detail = "RTC attachment timed out waiting for another RTC operation";
        let rejected = Response {
            generation: 19,
            id: 0,
            event: Event::Rejected(detail.into()),
        };
        assert!(
            correlation
                .receive(&rejected, 1.0)
                .unwrap_err()
                .contains(detail)
        );
        assert!(correlation.generation.is_none());
        assert!(correlation.pending.is_none());
        assert!(correlation.next(&Action::Enable(true)).is_err());
        assert!(correlation.next(&command()).is_err());
    }

    #[test]
    fn close_diagnostic_distinguishes_initial_rejection_from_unknown_pending_outcomes() {
        let reason = "RTC attachment rejected: RTC client capacity reached; disconnect an unused GUI or wait for cleanup";
        let initial = Correlation::new(0.0);
        assert_eq!(close_diagnostic(reason, initial.pending.is_some()), reason);
        assert_eq!(close_diagnostic("", false), "RTC control connection closed");
        let mut attached = Correlation::new(0.0);
        attached.receive(&selected(), 1.0).unwrap();
        attached.sent(1, &command(), 2.0);
        assert_eq!(
            close_diagnostic(reason, attached.pending.is_some()),
            format!("{reason}; pending outcomes remain unknown")
        );
        assert!(
            attached.pending.is_some(),
            "closure diagnostics do not resolve an issued request"
        );
        // An explicit reconnect starts with no verified generation or enable action.
        let reconnected = Correlation::new(0.0);
        assert!(reconnected.generation.is_none());
        assert!(reconnected.pending.is_none());
        assert!(reconnected.next(&Action::Enable(true)).is_err());
        assert!(reconnected.next(&command()).is_err());
    }

    #[test]
    fn prepared_artifacts_use_the_shared_adapter_contract_and_never_accept_native_paths() {
        use crate::rtc::{RtcAdapterRequest, RtcCommand};
        use crate::rtc_bridge::Profile;
        let request = |path: &str| {
            RtcAdapterRequest::Command(RtcRequest {
                id: "parameter".into(),
                generation: 1,
                session_id: Some("session".into()),
                command: RtcCommand::Parameter {
                    graph: "graph".into(),
                    parameter: "offset".into(),
                    element_type: "F32_LE".into(),
                    dimensions: vec![1],
                    schema: String::new(),
                    path: path.into(),
                },
            })
        };
        assert!(matches!(
            adapter_action(Profile::Full, request(""), Some(7)),
            Ok(Action::PreparedParameter { token: 7, .. })
        ));
        assert!(adapter_action(Profile::Restricted, request(""), Some(7)).is_err());
        assert!(adapter_action(Profile::Full, request(""), None).is_err());
        assert!(adapter_action(Profile::Full, request("/host/file"), Some(7)).is_err());
        assert!(adapter_action(Profile::Full, request(""), Some(0)).is_err());
        let read = RtcAdapterRequest::Command(RtcRequest {
            id: "read".into(),
            generation: 1,
            session_id: None,
            command: RtcCommand::Status,
        });
        assert!(adapter_action(Profile::Full, read, Some(7)).is_err());
    }

    #[test]
    fn shared_events_preserve_selection_rejection_and_unknown_without_envelopes() {
        use crate::rtc::RtcAdapterEvent;
        let selection = selected();
        let Event::Selected(session) = selection.event.clone() else {
            unreachable!()
        };
        assert_eq!(
            adapter_event(selection),
            RtcAdapterEvent::Selected {
                generation: 19,
                session
            }
        );
        assert_eq!(
            adapter_event(Response {
                generation: 19,
                id: 2,
                event: Event::Rejected("disabled".into())
            }),
            RtcAdapterEvent::Rejected("disabled".into())
        );
        let unknown = RtcEvent::Unknown {
            generation: 19,
            id: "gui-19-1".into(),
            detail: "lost reply".into(),
        };
        assert_eq!(
            adapter_event(Response {
                generation: 19,
                id: 3,
                event: Event::Rtc(unknown.clone())
            }),
            RtcAdapterEvent::Rtc(unknown)
        );
    }

    #[test]
    fn selection_and_exact_outer_and_inner_response_identity_are_required() {
        let mut correlation = Correlation::new(0.0);
        assert!(correlation.next(&command()).is_err());
        correlation.receive(&selected(), 1.0).unwrap();
        assert_eq!(correlation.next(&command()).unwrap(), (19, 1));
        correlation.sent(1, &command(), 2.0);
        assert!(correlation.next(&Action::Enable(true)).is_err());
        let valid = Response {
            generation: 19,
            id: 1,
            event: Event::Rtc(RtcEvent::Unknown {
                generation: 19,
                id: "gui-19-1".into(),
                detail: "lost reply".into(),
            }),
        };
        for invalid in [
            Response {
                generation: 20,
                ..valid.clone()
            },
            Response {
                id: 2,
                ..valid.clone()
            },
            Response {
                event: Event::Enabled(true),
                ..valid.clone()
            },
            Response {
                event: Event::Rtc(RtcEvent::Unknown {
                    generation: 20,
                    id: "gui-19-1".into(),
                    detail: "wrong generation".into(),
                }),
                ..valid.clone()
            },
            Response {
                event: Event::Rtc(RtcEvent::Unknown {
                    generation: 19,
                    id: "stale".into(),
                    detail: "wrong request".into(),
                }),
                ..valid.clone()
            },
        ] {
            assert!(correlation.receive(&invalid, 3.0).is_err());
            assert!(correlation.busy());
        }
        correlation.receive(&valid, 3.0).unwrap();
        assert!(!correlation.busy());
        assert!(correlation.receive(&valid, 3.0).is_err());
        assert_eq!(correlation.next(&Action::Enable(true)).unwrap(), (19, 2));
    }

    #[test]
    fn enable_and_unsolicited_loss_cannot_be_confused_with_owner_replies() {
        let mut correlation = Correlation::new(0.0);
        assert!(
            correlation
                .receive(
                    &Response {
                        generation: 19,
                        id: 0,
                        event: Event::Enabled(true)
                    },
                    4.0
                )
                .is_err()
        );
        correlation.receive(&selected(), 1.0).unwrap();
        assert!(correlation.receive(&selected(), 1.0).is_err());
        correlation.sent(1, &Action::Enable(true), 2.0);
        assert!(
            correlation
                .receive(
                    &Response {
                        generation: 19,
                        id: 1,
                        event: Event::Enabled(false)
                    },
                    4.0
                )
                .is_err()
        );
        correlation
            .receive(
                &Response {
                    generation: 19,
                    id: 1,
                    event: Event::Enabled(true),
                },
                4.0,
            )
            .unwrap();
        correlation.sent(2, &command(), 3.0);
        correlation
            .receive(
                &Response {
                    generation: 19,
                    id: 0,
                    event: Event::Rtc(RtcEvent::ConnectionLost {
                        generation: 19,
                        detail: "owner replaced".into(),
                    }),
                },
                4.0,
            )
            .unwrap();
        assert!(correlation.busy());
    }
}
