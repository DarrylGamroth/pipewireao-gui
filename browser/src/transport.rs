//! Shared browser socket ownership. Codecs and protocol policy stay with callers.

use std::{cell::RefCell, rc::Rc};

use js_sys::{Array, ArrayBuffer, Uint8Array};
use pipewireao_gui::browser_transport::{Connection, Inbox};
use wasm_bindgen::{JsCast, closure::Closure};
use web_sys::{BinaryType, MessageEvent, WebSocket};

// The owner can spend 120 seconds describing a cold simulator. The transport
// budget includes that operation and delivery margin; it never retries work.
const CONNECT_TIMEOUT_SECONDS: f64 = 15.0;
const REQUEST_TIMEOUT_SECONDS: f64 = 150.0;

pub(super) struct Endpoint {
    pub path: &'static str,
    pub protocol: &'static str,
    pub maximum_request: usize,
    pub maximum_response: usize,
}

pub(super) struct Transport {
    socket: WebSocket,
    inbox: Rc<RefCell<Inbox>>,
    connection: Connection,
    maximum_request: usize,
    _message: Closure<dyn FnMut(MessageEvent)>,
    _error: Closure<dyn FnMut(web_sys::Event)>,
    _close: Closure<dyn FnMut(web_sys::Event)>,
}

impl Transport {
    pub(super) fn connect(
        origin: &str,
        token: &str,
        attachment: Option<&str>,
        endpoint: Endpoint,
        repaint: impl Fn() + 'static,
    ) -> Result<Self, String> {
        let base = if let Some(host) = origin.strip_prefix("https://") {
            format!("wss://{host}")
        } else if let Some(host) = origin.strip_prefix("http://") {
            format!("ws://{host}")
        } else {
            return Err("Browser transport requires the browser origin".into());
        };
        let url = pipewireao_gui::session_bridge::endpoint(
            &format!("{base}{}", endpoint.path),
            attachment,
        )?;
        let protocols = Array::new();
        protocols.push(&endpoint.protocol.into());
        if !token.is_empty() {
            protocols.push(&format!("token.{token}").into());
        }
        let socket = WebSocket::new_with_str_sequence(&url, &protocols)
            .map_err(|_| "Could not attach browser transport")?;
        socket.set_binary_type(BinaryType::Arraybuffer);
        let inbox = Rc::new(RefCell::new(Inbox::new(endpoint.maximum_response)));
        let repaint: Rc<dyn Fn()> = Rc::new(repaint);
        let messages = Rc::clone(&inbox);
        let wake = Rc::clone(&repaint);
        let message_socket = socket.clone();
        let message = Closure::wrap(Box::new(move |event: MessageEvent| {
            let at = eframe::web::now_sec();
            let result = event
                .data()
                .dyn_into::<ArrayBuffer>()
                .map_err(|_| "Browser service sent non-binary data".to_owned())
                .and_then(|data| {
                    let bytes = Uint8Array::new(&data);
                    messages
                        .borrow_mut()
                        .push(at, bytes.length() as usize, || bytes.to_vec())
                });
            if let Err(error) = result {
                messages.borrow_mut().fail(error);
                let _ = message_socket.close();
            }
            wake();
        }) as Box<dyn FnMut(MessageEvent)>);
        socket.set_onmessage(Some(message.as_ref().unchecked_ref()));
        let failure = |detail: &'static str| {
            let inbox = Rc::clone(&inbox);
            let wake = Rc::clone(&repaint);
            Closure::wrap(Box::new(move |_: web_sys::Event| {
                inbox.borrow_mut().fail(detail.into());
                wake();
            }) as Box<dyn FnMut(web_sys::Event)>)
        };
        let error = failure("Browser connection failed");
        let close = failure("Browser connection closed");
        socket.set_onerror(Some(error.as_ref().unchecked_ref()));
        socket.set_onclose(Some(close.as_ref().unchecked_ref()));
        Ok(Self {
            socket,
            inbox,
            connection: Connection::new(
                eframe::web::now_sec(),
                CONNECT_TIMEOUT_SECONDS,
                REQUEST_TIMEOUT_SECONDS,
            ),
            maximum_request: endpoint.maximum_request,
            _message: message,
            _error: error,
            _close: close,
        })
    }

    pub(super) fn busy(&self) -> bool {
        self.connection.busy()
    }

    /// Encoding and send rejection leave the request unsubmitted and consume no id.
    pub(super) fn submit(
        &mut self,
        encode: impl FnOnce(u64, u64) -> Result<Vec<u8>, String>,
    ) -> Result<u64, String> {
        let now = eframe::web::now_sec();
        let (generation, id) = match self.connection.next_request(now) {
            Ok(identity) => identity,
            Err(error) => {
                if self.connection.retired() {
                    self.retire();
                }
                return Err(error);
            }
        };
        if self.socket.ready_state() != WebSocket::OPEN {
            return Err("Browser connection is not open".into());
        }
        let bytes = encode(generation, id)?;
        if bytes.len() > self.maximum_request
            || (self.socket.buffered_amount() as usize)
                .checked_add(bytes.len())
                .is_none_or(|total| total > self.maximum_request)
        {
            return Err("Browser send limit exceeded".into());
        }
        self.socket
            .send_with_u8_array(&bytes)
            .map_err(|_| "Browser send failed")?;
        self.connection.submitted(id, eframe::web::now_sec());
        Ok(id)
    }

    pub(super) fn poll<T>(
        &mut self,
        decode: impl Fn(&[u8]) -> Result<T, String>,
        identity: impl Fn(&T) -> (u64, u64, bool),
    ) -> (Vec<T>, Option<String>) {
        let result = self.connection.drain(
            &mut self.inbox.borrow_mut(),
            eframe::web::now_sec(),
            decode,
            identity,
        );
        if result.1.is_some() {
            self.retire();
        }
        result
    }

    pub(super) fn retire(&mut self) {
        self.connection.retire();
        self.socket.set_onmessage(None);
        self.socket.set_onerror(None);
        self.socket.set_onclose(None);
        let _ = self.socket.close();
    }
}

impl Drop for Transport {
    fn drop(&mut self) {
        self.retire();
    }
}
