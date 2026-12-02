//! Management codecs over the shared bounded browser transport.
use super::transport::{Endpoint, Transport};
use pipewireao_gui::{
    management::{self as protocol, Action, Event, Request, Response},
    simulator_settings,
};

pub(super) struct ManagementClient {
    transport: Transport,
    expected: Option<fn(&Event) -> bool>,
}

impl ManagementClient {
    pub(super) fn connect_selected(
        origin: &str,
        token: &str,
        attachment: Option<&str>,
        repaint: impl Fn() + 'static,
    ) -> Result<Self, String> {
        Transport::connect(
            origin,
            token,
            attachment,
            Endpoint {
                path: "/management",
                protocol: protocol::PROTOCOL,
                maximum_request: protocol::MAX_REQUEST,
                maximum_response: protocol::MAX_RESPONSE,
            },
            repaint,
        )
        .map(|transport| Self {
            transport,
            expected: None,
        })
    }

    pub(super) fn busy(&self) -> bool {
        self.transport.busy()
    }

    pub(super) fn submit(&mut self, action: Action) -> Result<u64, String> {
        let expected: fn(&Event) -> bool = match &action {
            Action::BindRtc { .. } => |event: &Event| matches!(event, Event::RtcBound { .. }),
            Action::Reconnect { .. } => {
                |event: &Event| matches!(event, Event::SessionSelected { .. })
            }
            Action::File { .. } => |event: &Event| matches!(event, Event::File { .. }),
            Action::Catalog { .. } => |event: &Event| matches!(event, Event::Catalog { .. }),
            Action::Prepare { .. } => |event: &Event| matches!(event, Event::Prepared { .. }),
            Action::Import { .. } => |event: &Event| matches!(event, Event::Registered { .. }),
            Action::Simulator {
                request: simulator_settings::Request::Describe(_),
            } => |event: &Event| matches!(event, Event::SimulatorDescription { .. }),
            Action::Simulator { .. } => |event: &Event| matches!(event, Event::SimulatorJob { .. }),
        };
        let id = self.transport.submit(|generation, id| {
            protocol::encode_request(&Request {
                generation,
                id,
                action,
            })
        })?;
        self.expected = Some(expected);
        Ok(id)
    }

    pub(super) fn poll(&mut self) -> (Vec<Response>, Option<String>) {
        let (responses, failure) = self.transport.poll(
            |bytes| {
                let response = protocol::decode_response(bytes)?;
                if !matches!(response.event, Event::Ready { .. } | Event::Error { .. })
                    && !self
                        .expected
                        .is_some_and(|matches| matches(&response.event))
                {
                    return Err("Unexpected management response kind".into());
                }
                Ok(response)
            },
            |response| {
                (
                    response.generation,
                    response.id,
                    matches!(response.event, Event::Ready { .. }),
                )
            },
        );
        if failure.is_some()
            || responses
                .iter()
                .any(|response| !matches!(response.event, Event::Ready { .. }))
        {
            self.expected = None;
        }
        (responses, failure)
    }
}
