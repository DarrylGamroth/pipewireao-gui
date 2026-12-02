//! POD transport consumers of the typed native control backend.

use crate::{
    backend::{Backend, Profile},
    service::{BinaryTransport, Receive},
};

pub(crate) fn sessions_connection(
    socket: &mut dyn BinaryTransport,
    backend: &Backend,
) -> Result<(), String> {
    use pipewireao_gui::session_bridge::{self as protocol, Event, Response};
    let mut session = backend.open_sessions()?;
    socket
        .send(protocol::encode_response(&session.hello())?)
        .map_err(|_| "Session selection delivery stopped")?;
    loop {
        match receive(socket, protocol::MAX_REQUEST)? {
            Receive::Binary(bytes) => {
                let request = protocol::decode_request(&bytes)?;
                let id = request.id;
                let response = session.request(request).unwrap_or_else(|detail| Response {
                    generation: session.generation(),
                    id,
                    event: Event::Error { detail },
                });
                socket
                    .send(protocol::encode_response(&response)?)
                    .map_err(|_| "Session selection delivery stopped")?;
            }
            Receive::Closed => return Ok(()),
            Receive::Idle | Receive::Control => {}
        }
    }
}

pub(crate) fn management_connection(
    socket: &mut dyn BinaryTransport,
    backend: &Backend,
) -> Result<(), String> {
    use pipewireao_gui::management::{self, ErrorKind, Event, Response};
    let mut session = backend.open_management()?;
    socket
        .send(management::encode_response(&session.hello())?)
        .map_err(|_| "Management initial response delivery stopped")?;
    loop {
        while let Some(response) = session.poll() {
            socket
                .send(management::encode_response(&response)?)
                .map_err(|_| "Management response delivery stopped")?;
        }
        match receive(socket, management::MAX_REQUEST)? {
            Receive::Binary(bytes) => {
                let request = management::decode_request(&bytes)?;
                let id = request.id;
                if let Err(detail) = session.request(request) {
                    let response = Response {
                        generation: session.generation(),
                        id,
                        event: Event::Error {
                            kind: ErrorKind::Rejected,
                            detail,
                        },
                    };
                    socket
                        .send(management::encode_response(&response)?)
                        .map_err(|_| "Management rejection delivery stopped")?;
                }
            }
            Receive::Closed => return Ok(()),
            Receive::Idle | Receive::Control => {}
        }
    }
}

pub(crate) fn rtc_connection(
    socket: &mut dyn BinaryTransport,
    backend: &Backend,
    full: bool,
) -> Result<(), String> {
    use pipewireao_gui::rtc_bridge::{self, Event, Response};
    let mut session = backend.open_rtc(if full {
        Profile::Full
    } else {
        Profile::Restricted
    })?;
    loop {
        while let Some(response) = session.poll() {
            socket
                .send(rtc_bridge::encode_response_for(
                    session.profile(),
                    &response,
                )?)
                .map_err(|_| "RTC response delivery stopped")?;
        }
        match receive(socket, rtc_bridge::MAX_MESSAGE)? {
            Receive::Binary(bytes) => {
                let request = rtc_bridge::decode_request_for(session.profile(), &bytes)?;
                let id = request.id;
                if let Err(detail) = session.request(request) {
                    let response = Response {
                        generation: session.generation(),
                        id,
                        event: Event::Rejected(detail),
                    };
                    socket
                        .send(rtc_bridge::encode_response_for(
                            session.profile(),
                            &response,
                        )?)
                        .map_err(|_| "RTC rejection delivery stopped")?;
                }
            }
            Receive::Closed => return Ok(()),
            Receive::Idle | Receive::Control => {}
        }
    }
}

use crate::service::receive;
