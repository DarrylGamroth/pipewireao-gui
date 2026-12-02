//! Browser session picker and its separate opaque-choice protocol.

use super::transport::{Endpoint, Transport};
use pipewireao_gui::{
    rtc::{
        RtcSelectedSession, RtcSessionEntry, RtcSessionRecord, RtcSessionVerification, RtcState,
    },
    session_bridge::{self as protocol, Action, Choice, Event, Request, Response},
    view_panel::{RtcSessionPicker, RtcSessionPickerAction, RtcSessionPickerView},
};

pub(super) struct SessionClient {
    transport: Transport,
    choices: Vec<Choice>,
    error: Option<String>,
    picker: RtcSessionPicker,
}

impl SessionClient {
    pub(super) fn connect(
        origin: &str,
        token: &str,
        repaint: impl Fn() + 'static,
    ) -> Result<Self, String> {
        let transport = Transport::connect(
            origin,
            token,
            None,
            Endpoint {
                path: "/sessions",
                protocol: protocol::PROTOCOL,
                maximum_request: protocol::MAX_REQUEST,
                maximum_response: protocol::MAX_RESPONSE,
            },
            repaint,
        )?;
        Ok(Self {
            transport,
            choices: Vec::new(),
            error: None,
            picker: RtcSessionPicker,
        })
    }

    pub(super) fn busy(&self) -> bool {
        self.transport.busy()
    }
    pub(super) fn choices(&self) -> &[Choice] {
        &self.choices
    }
    pub(super) fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub(super) fn submit(&mut self, action: Action) -> Result<u64, String> {
        let id = self.transport.submit(|generation, id| {
            protocol::encode_request(&Request {
                generation,
                id,
                action,
            })
        })?;
        self.error = None;
        Ok(id)
    }

    /// Ready is returned once; the host may then request the read-only catalogue.
    pub(super) fn poll(&mut self) -> (Vec<Response>, Option<String>) {
        let (responses, failure) = self.transport.poll(protocol::decode_response, |response| {
            (
                response.generation,
                response.id,
                response.event == Event::Ready,
            )
        });
        for response in &responses {
            match &response.event {
                Event::Choices { choices, error } => {
                    self.choices = choices.clone();
                    self.error = error.clone();
                }
                Event::Error { detail } => self.error = Some(detail.clone()),
                _ => {}
            }
        }
        (responses, failure)
    }

    /// Return a deliberate action before submitting it, so the host can revoke
    /// prior enablement before selecting another immutable attachment context.
    pub(super) fn show_picker(
        &mut self,
        ui: &mut egui::Ui,
        selected: Option<&RtcSelectedSession>,
        fresh_status: bool,
        state: Option<RtcState>,
    ) -> Option<Action> {
        let entries = self
            .choices
            .iter()
            .filter_map(|choice| match choice {
                Choice::Session { hint, detail, .. } => Some(RtcSessionEntry {
                    record: Some(RtcSessionRecord {
                        label: hint.label.clone(),
                        session_id: hint.session_id.clone(),
                        owner_pid: hint.owner_pid,
                        incarnation: hint.incarnation,
                        // Display-only placeholder: requests carry the opaque choice id.
                        remote: "Host-advertised session".into(),
                        node_name: hint.node_name.clone(),
                    }),
                    verification: RtcSessionVerification::Unverified,
                    detail: detail.clone(),
                }),
                Choice::Malformed { detail } => Some(RtcSessionEntry {
                    record: None,
                    verification: RtcSessionVerification::Malformed,
                    detail: detail.clone(),
                }),
                Choice::Standalone { .. } => None,
            })
            .collect::<Vec<_>>();
        let busy = self.busy();
        let action = ui
            .add_enabled_ui(!busy, |ui| {
                self.picker.show(
                    ui,
                    RtcSessionPickerView {
                        entries: &entries,
                        refreshing: busy,
                        selecting_session: None,
                        selected,
                        fresh_status,
                        fresh_state: state,
                        error: self.error.as_deref(),
                    },
                )
            })
            .inner;
        let mut standalone = None;
        for choice in &self.choices {
            if let Choice::Standalone { id, label } = choice
                && ui
                    .add_enabled(!busy, egui::Button::new(format!("Standalone · {label}")))
                    .clicked()
            {
                standalone = Some(Action::Select {
                    choice_id: *id,
                    current_attachment: None,
                });
            }
        }
        if standalone.is_some() {
            return standalone;
        }
        match action? {
            RtcSessionPickerAction::Refresh => Some(Action::Refresh),
            RtcSessionPickerAction::VerifyAndSelect(record) => {
                self.choices.iter().find_map(|choice| match choice {
                    Choice::Session { id, hint, .. }
                        if hint.session_id == record.session_id
                            && hint.owner_pid == record.owner_pid
                            && hint.incarnation == record.incarnation
                            && hint.node_name == record.node_name =>
                    {
                        Some(Action::Select {
                            choice_id: *id,
                            current_attachment: None,
                        })
                    }
                    _ => None,
                })
            }
        }
    }
}
