//! Typed access to retained native RTC, management, and session handlers.

use super::{Backend, Profile};
use crate::pipewire_worker::PipeWireWorker;
use pipewireao_gui::{management, rtc_bridge, session_bridge};
use std::{sync::Arc, time::Instant};

#[path = "control_validation.rs"]
mod validation;

impl Backend {
    /// Open one RTC attachment with the configured capability profile.
    ///
    /// Every attachment starts read-only. Requests retain fresh native session
    /// verification, exact identity checks, explicit operator enablement, and
    /// retirement after unknown outcomes. Dropping it never replays requests.
    pub fn open_rtc(&self, profile: Profile) -> Result<RtcSession, String> {
        let control = match profile {
            Profile::Full => self.full_rtc.as_ref(),
            Profile::Restricted => self.rtc.as_ref(),
        }
        .ok_or("RTC controls unavailable")?;
        let worker = PipeWireWorker::start(Arc::new(|| {}), self.config.remote.clone())?;
        Ok(RtcSession {
            worker,
            attachment: control.attach()?,
        })
    }

    /// Open connection-fenced native management for this immutable target.
    /// A matching capability from a retained full RTC attachment is still
    /// required for RTC-dependent operations.
    pub fn open_management(&self) -> Result<ManagementSession, String> {
        Ok(ManagementSession {
            session: crate::management::ManagementSession::with_sessions(
                self.config
                    .view_document
                    .clone()
                    .ok_or("Management requires operator views")?,
                Arc::clone(&self.prepared),
                Arc::clone(self.sessions.as_ref().ok_or("Session broker unavailable")?),
                self.attachment.clone(),
                self.config.remote.clone(),
                self.config.allow_rtc_controls,
            )?,
        })
    }

    /// Open host-owned discovery and immutable attachment selection.
    /// Choices remain hints and do not grant native RTC authority.
    pub fn open_sessions(&self) -> Result<SessionConnection, String> {
        Ok(SessionConnection {
            session: crate::sessions::SessionConnection::new(Arc::clone(
                self.sessions
                    .as_ref()
                    .ok_or("Session selection unavailable")?,
            ))?,
        })
    }
}

/// One retained RTC attachment and its read-only native graph observer.
/// The native attachment and worker remain private so hosts cannot bypass
/// request validation or supply a stale or foreign graph snapshot.
pub struct RtcSession {
    worker: PipeWireWorker,
    attachment: crate::rtc::Attachment,
}
impl RtcSession {
    /// Configured capability profile; this does not enable mutations.
    pub fn profile(&self) -> rtc_bridge::Profile {
        self.attachment.profile()
    }

    /// Identity of this attachment, required by every request.
    pub fn generation(&self) -> u64 {
        self.attachment.generation()
    }

    /// Poll one owned native response after updating current graph identity.
    pub fn poll(&mut self) -> Option<rtc_bridge::Response> {
        self.attachment.update_graph(&self.worker.snapshot());
        self.attachment.poll()
    }

    /// Admit one typed request against the current native graph snapshot.
    /// An error establishes rejection before submission; submitted operations
    /// report their outcomes through `poll`, including unknown outcomes.
    pub fn request(&mut self, request: rtc_bridge::Request) -> Result<(), String> {
        validation::rtc(self.profile(), &request)?;
        self.attachment.update_graph(&self.worker.snapshot());
        self.attachment.request(request)
    }
}

/// Connection-fenced native management with owned responses.
pub struct ManagementSession {
    session: crate::management::ManagementSession,
}
impl ManagementSession {
    /// Identity required by every management request.
    pub fn generation(&self) -> u64 {
        self.session.generation()
    }

    /// Initial management availability for this connection.
    pub fn hello(&self) -> management::Response {
        self.session.hello()
    }

    /// Admit one request, preserving capability and immutable target checks.
    pub fn request(&mut self, request: management::Request) -> Result<(), String> {
        validation::management(&request)?;
        self.session.request(request)
    }

    /// Poll one owned response. Unknown mutating outcomes remain unknown.
    pub fn poll(&mut self) -> Option<management::Response> {
        self.session.poll()
    }

    pub(crate) fn wake_at(&self, pending_poll_at: Instant) -> Option<Instant> {
        self.session.wake_at(pending_poll_at)
    }
}

/// Connection-fenced host discovery and immutable attachment selection.
pub struct SessionConnection {
    session: crate::sessions::SessionConnection,
}
impl SessionConnection {
    /// Identity required by every selection request.
    pub fn generation(&self) -> u64 {
        self.session.generation()
    }

    /// Initial readiness response for this connection.
    pub fn hello(&self) -> session_bridge::Response {
        self.session.hello()
    }

    /// Apply one request without replacing any existing backend target.
    pub fn request(
        &mut self,
        request: session_bridge::Request,
    ) -> Result<session_bridge::Response, String> {
        validation::sessions(&request)?;
        self.session.request(request)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pipewireao_gui::simulator_settings::SessionFence;

    #[test]
    fn typed_management_preserves_generation_and_rtc_capability_checks() {
        let document = crate::configuration::Configuration::empty()
            .unwrap()
            .document;
        let mut session = ManagementSession {
            session: crate::management::ManagementSession::new(
                document,
                Arc::new(crate::management::PreparedRegistry::new()),
            )
            .unwrap(),
        };
        let generation = session.generation();
        assert_eq!(session.hello().generation, generation);
        let action = management::Action::BindRtc {
            fence: SessionFence {
                generation: 1,
                session_id: "unverified-session".into(),
            },
            capability: "unissued-capability".into(),
        };
        let stale = session
            .request(management::Request {
                generation: generation + 1,
                id: 1,
                action: action.clone(),
            })
            .unwrap_err();
        assert_eq!(stale, "Stale management request identity");
        assert!(
            session
                .request(management::Request {
                    generation,
                    id: 1,
                    action: action.clone(),
                })
                .is_err()
        );
        assert!(session.poll().is_none());
        let replay = session
            .request(management::Request {
                generation,
                id: 1,
                action,
            })
            .unwrap_err();
        assert_eq!(replay, "Stale management request identity");
    }
}
