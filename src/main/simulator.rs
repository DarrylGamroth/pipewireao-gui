//! Narrow cold deployment management; never a live RTC command proxy.
use super::{
    PipeWireAoApp,
    configuration_service::{ConfigurationService, ServiceError},
};
use pipewireao_gui::{
    rtc::{RtcSessionEntry, RtcSessionRecord, RtcSessionVerification, RtcSnapshot},
    simulator_settings::{ResponseError, SessionFence},
};
use std::path::{Path, PathBuf};

struct PendingReconnect {
    view: String,
    fence: SessionFence,
    session_id: String,
    locator: String,
    runtime: PathBuf,
}

impl PendingReconnect {
    fn record(&self, entries: &[RtcSessionEntry]) -> Result<RtcSessionRecord, String> {
        let expected = self
            .runtime
            .join("pipewireao-rtc")
            .join("sessions")
            .join(format!("session-{}.pod", self.session_id));
        if Path::new(&self.locator) != expected {
            return Err(
                "Reconnect refused: receipt locator does not match the replacement session".into(),
            );
        }
        let mut matches = entries
            .iter()
            .filter(|entry| {
                matches!(
                    entry.verification,
                    RtcSessionVerification::Unverified | RtcSessionVerification::Verified
                ) && entry
                    .record
                    .as_ref()
                    .is_some_and(|record| record.session_id == self.session_id)
            })
            .filter_map(|entry| entry.record.as_ref());
        let record = matches
            .next()
            .ok_or("Reconnect refused: replacement session is not discoverable")?;
        if matches.next().is_some() {
            return Err("Reconnect refused: replacement session discovery is ambiguous".into());
        }
        Ok(record.clone())
    }
}

#[derive(Default)]
pub(super) struct SimulatorClient {
    service: Option<ConfigurationService>,
    pending_view: Option<String>,
    reconnect: Option<PendingReconnect>,
}

impl SimulatorClient {
    pub(super) fn busy(&self) -> bool {
        self.pending_view.is_some() || self.reconnect.is_some()
    }
}

impl PipeWireAoApp {
    pub(super) fn poll_simulator(&mut self, context: &super::egui::Context, now: f64) {
        let rtc = self.rtc_model.snapshot();
        let verified = self.native_shape_session_matches();
        let mut reconnect = None;
        for view in &mut self.views {
            let id = view.id().to_owned();
            if let Some(settings) = view.simulator_settings_mut() {
                settings.update(&rtc, verified);
                if let Some((fence, locator)) = settings.take_reconnect() {
                    if let Some(session_id) =
                        settings.job.as_ref().and_then(|job| job.session_id.clone())
                    {
                        if let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR") {
                            reconnect = Some(PendingReconnect {
                                view: id,
                                fence,
                                session_id,
                                locator,
                                runtime: runtime.into(),
                            });
                        } else {
                            settings.status =
                                "Reconnect refused: XDG_RUNTIME_DIR is required".into();
                        }
                    } else {
                        settings.status =
                            "Reconnect refused: receipt omitted the replacement session identity"
                                .into();
                    }
                }
            }
        }
        if let Some(reconnect) = reconnect {
            if self.simulator_reconnect_allowed(&reconnect.fence, &rtc) {
                self.rtc_auto_select = false;
                self.simulator_client.reconnect = Some(reconnect);
                self.refresh_rtc_sessions();
            } else {
                self.simulator_reconnect_error(
                    &reconnect.view,
                    "Reconnect refused: the selected RTC session changed".into(),
                );
            }
        }
        self.finish_simulator_reconnect();
        if let Some(result) = self
            .simulator_client
            .service
            .as_mut()
            .and_then(ConfigurationService::poll)
        {
            let result = result.map_err(|error| match error {
                ServiceError::Rejected(error) => ResponseError::Rejected(error),
                ServiceError::Unavailable(error) => ResponseError::Unavailable(error),
            });
            if let Some(id) = self.simulator_client.pending_view.take()
                && let Some(settings) = self
                    .views
                    .iter_mut()
                    .find(|view| view.id() == id)
                    .and_then(|view| view.simulator_settings_mut())
            {
                settings.receive(result);
            }
        }
        if self.simulator_client.pending_view.is_some() || self.panel_preview {
            return;
        }
        for view in &mut self.views {
            let id = view.id().to_owned();
            let Some(settings) = view.simulator_settings_mut() else {
                continue;
            };
            let Some(request) = settings.next_request(now) else {
                if let Some(delay) = settings.job_poll_delay(now) {
                    context.request_repaint_after(delay);
                }
                continue;
            };
            if self.simulator_client.service.is_none() {
                match ConfigurationService::simulator() {
                    Ok(service) => self.simulator_client.service = Some(service),
                    Err(error) => {
                        settings.receive(Err(ResponseError::Unavailable(error)));
                        break;
                    }
                }
            }
            match self
                .simulator_client
                .service
                .as_mut()
                .unwrap()
                .request(request.operation(), request.arguments())
            {
                Ok(()) => self.simulator_client.pending_view = Some(id),
                Err(error) => settings.receive(Err(ResponseError::Rejected(error))),
            }
            break;
        }
    }

    fn simulator_reconnect_allowed(&self, fence: &SessionFence, rtc: &RtcSnapshot) -> bool {
        !self.panel_preview
            && rtc.generation == fence.generation
            && rtc
                .session_id
                .as_ref()
                .is_none_or(|id| id == &fence.session_id)
            && self.rtc_selection_pending.is_none()
            && !self.rtc_attach_pending
            && self
                .rtc_selected_session
                .as_ref()
                .is_none_or(|selected| selected.record.session_id == fence.session_id)
    }

    fn simulator_reconnect_error(&mut self, view_id: &str, error: String) {
        if let Some(settings) = self
            .views
            .iter_mut()
            .find(|view| view.id() == view_id)
            .and_then(|view| view.simulator_settings_mut())
        {
            settings.status = error;
        }
    }

    pub(super) fn cancel_simulator_reconnect(&mut self) {
        self.simulator_client.reconnect = None;
    }

    fn finish_simulator_reconnect(&mut self) {
        if self.rtc_discovery.is_some() {
            return;
        }
        let Some(reconnect) = self.simulator_client.reconnect.take() else {
            return;
        };
        let record =
            if !self.simulator_reconnect_allowed(&reconnect.fence, &self.rtc_model.snapshot()) {
                Err("Reconnect refused: the selected RTC session changed".into())
            } else if let Some(error) = &self.rtc_discovery_error {
                Err(format!("Reconnect refused: {error}"))
            } else {
                reconnect.record(&self.rtc_session_entries)
            };
        match record {
            Ok(record) => self.select_rtc_session(record),
            Err(error) => self.simulator_reconnect_error(&reconnect.view, error),
        }
    }
}

#[cfg(test)]
#[path = "simulator/tests.rs"]
mod tests;
