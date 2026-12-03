//! Owner-described startup settings and durable management receipts.
//! Scientific validation and deployment remain with the management owner.

mod form;

use crate::rtc::RtcSnapshot;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SessionFence {
    pub generation: u64,
    pub session_id: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Description {
    pub session_id: String,
    pub configuration_sha256: String,
    pub package: Value,
    pub settings: Value,
    pub schema: Value,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum JobState {
    Queued,
    Preparing,
    Stopping,
    Starting,
    Complete,
    Failed,
    Unknown,
}
impl JobState {
    fn active(self) -> bool {
        matches!(
            self,
            Self::Queued | Self::Preparing | Self::Stopping | Self::Starting
        )
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Job {
    pub id: String,
    pub state: JobState,
    pub error: Option<String>,
    pub locator: Option<String>,
    pub session_id: Option<String>,
    pub stage: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "operation", content = "arguments", deny_unknown_fields)]
pub enum Request {
    Describe(SessionFence),
    Rebuild {
        fence: SessionFence,
        configuration_sha256: String,
        settings: Value,
    },
    Job(String),
}
impl Request {
    pub fn operation(&self) -> &'static str {
        match self {
            Self::Describe(_) => "describe",
            Self::Rebuild { .. } => "start_rebuild",
            Self::Job(_) => "job",
        }
    }
    pub fn arguments(&self) -> Value {
        match self {
            Self::Describe(fence) => json!({"session_id":fence.session_id}),
            Self::Rebuild {
                fence,
                configuration_sha256,
                settings,
            } => {
                json!({"session_id":fence.session_id,"configuration_sha256":configuration_sha256,"settings":settings,"resume_running":true})
            }
            Self::Job(id) => json!({"id":id}),
        }
    }
}

pub enum ResponseError {
    Rejected(String),
    Unavailable(String),
}

/// Drafts are connection-local; accepted jobs outlive endpoint loss.
#[derive(Default)]
pub struct SimulatorSettings {
    fence: Option<SessionFence>,
    description: Option<Description>,
    draft: Value,
    attempted: bool,
    description_requested: bool,
    unsupported: bool,
    pending: Option<Request>,
    queued: Option<Request>,
    pub job: Option<Job>,
    job_fence: Option<SessionFence>,
    uncertain_start: bool,
    start_error: Option<String>,
    next_poll: f64,
    pub status: String,
    reconnect: Option<(SessionFence, String)>,
    reconnect_allowed: bool,
}

impl SimulatorSettings {
    pub fn update(&mut self, rtc: &RtcSnapshot, verified: bool) {
        let fence = (verified && rtc.connected && rtc.fresh_status)
            .then(|| {
                rtc.session_id.as_ref().map(|id| SessionFence {
                    generation: rtc.generation,
                    session_id: id.clone(),
                })
            })
            .flatten();
        if self.fence != fence {
            self.fence = fence;
            self.description = None;
            self.draft = Value::Null;
            self.attempted = false;
            self.description_requested = false;
            self.unsupported = false;
            self.queued = None;
            if self.job.is_none() && self.start_error.is_none() {
                self.status.clear();
            }
        }
        // Native disconnection does not advance generation. A new attachment does.
        self.reconnect_allowed = self.job_fence.as_ref().is_some_and(|old| {
            old.generation == rtc.generation
                && rtc
                    .session_id
                    .as_ref()
                    .is_none_or(|id| id == &old.session_id)
        });
    }

    pub fn take_reconnect(&mut self) -> Option<(SessionFence, String)> {
        self.reconnect.take()
    }

    pub fn next_request(&mut self, now: f64) -> Option<Request> {
        if self.pending.is_some() {
            return None;
        }
        if matches!(self.queued, Some(Request::Job(_))) && now < self.next_poll {
            return None;
        }
        let request = if let Some(request) = self.queued.take() {
            request
        } else if self.description_requested
            && !self.attempted
            && !self.uncertain_start
            && self
                .job
                .as_ref()
                .is_none_or(|job| matches!(job.state, JobState::Complete | JobState::Failed))
        {
            let fence = self.fence.clone()?;
            Request::Describe(fence)
        } else if let Some(job) = &self.job {
            if !job.state.active() || now < self.next_poll {
                return None;
            }
            Request::Job(job.id.clone())
        } else {
            return None;
        };
        if matches!(request, Request::Describe(_)) {
            self.attempted = true;
            self.description_requested = false;
        }
        if matches!(request, Request::Job(_)) {
            self.next_poll = now + 1.0;
        }
        self.pending = Some(request.clone());
        Some(request)
    }

    pub fn job_poll_delay(&self, now: f64) -> Option<std::time::Duration> {
        let queued = matches!(self.queued, Some(Request::Job(_)));
        let active = self.job.as_ref().is_some_and(|job| job.state.active());
        (self.pending.is_none() && (queued || active))
            .then(|| std::time::Duration::from_secs_f64((self.next_poll - now).max(0.0)))
    }

    /// Settle a queued user action while retaining the last validated receipt.
    pub fn reject_unsent_request(&mut self, detail: &str) {
        if let Some(request) = self.queued.take() {
            self.status = detail.into();
            if matches!(request, Request::Rebuild { .. }) {
                self.start_error = Some(detail.into());
            }
        }
    }

    pub fn receive(&mut self, result: Result<Value, ResponseError>) {
        let Some(request) = self.pending.take() else {
            return;
        };
        if matches!(&request, Request::Describe(old) if self.fence.as_ref() != Some(old)) {
            return;
        }
        match result {
            Ok(value) => {
                if let Err(error) = self.accept(&request, value) {
                    self.failed_response(&request, error, false);
                }
            }
            Err(ResponseError::Rejected(error)) => self.failed_response(&request, error, true),
            Err(ResponseError::Unavailable(error)) => self.failed_response(&request, error, false),
        }
    }

    fn failed_response(&mut self, request: &Request, error: String, rejected: bool) {
        self.status = error.clone();
        match request {
            Request::Describe(_)
                if rejected
                    && matches!(
                        error.as_str(),
                        "ArgumentError: unsupported management request domain"
                            | "unsupported management request domain"
                            | "Management owner: ArgumentError: unsupported management request domain"
                            | "Management owner: unsupported management request domain"
                    ) =>
            {
                self.unsupported = true;
                self.status = "Edit startup settings in the HIL configuration.".into();
            }
            Request::Rebuild { fence, .. } => {
                self.start_error = Some(error.clone());
                if !rejected {
                    self.uncertain_start = true;
                    self.job_fence = Some(fence.clone());
                    self.status = format!("Unknown rebuild outcome · {error}. No automatic retry.");
                }
            }
            Request::Job(_) => {
                if let Some(job) = &mut self.job
                    && !matches!(job.state, JobState::Complete | JobState::Failed)
                {
                    job.state = JobState::Unknown;
                    job.error = Some(error);
                }
            }
            _ => {}
        }
    }

    fn accept(&mut self, request: &Request, value: Value) -> Result<(), String> {
        match request {
            Request::Describe(fence) => {
                let description: Description =
                    serde_json::from_value(value).map_err(|e| e.to_string())?;
                if description.session_id != fence.session_id {
                    return Err("Description belongs to a different session".into());
                }
                if description.configuration_sha256.len() != 64
                    || !description
                        .configuration_sha256
                        .bytes()
                        .all(|b| b.is_ascii_hexdigit())
                {
                    return Err("Invalid configuration SHA-256".into());
                }
                form::check(&description.schema, &description.settings)?;
                self.draft = description.settings.clone();
                self.description = Some(description);
                if !self.uncertain_start {
                    self.start_error = None;
                }
                self.status = "Startup settings loaded".into();
            }
            Request::Rebuild { fence, .. } => {
                let job: Job = serde_json::from_value(value).map_err(|e| e.to_string())?;
                if job.id.is_empty() || job.id.len() > 512 || job.state != JobState::Queued {
                    return Err("Invalid rebuild receipt".into());
                }
                self.job_fence = Some(fence.clone());
                self.job = Some(job);
                self.next_poll = 0.0;
                self.start_error = None;
                self.status = "Rebuild queued · owner management receipt".into();
            }
            Request::Job(id) => {
                let job: Job = serde_json::from_value(value).map_err(|e| e.to_string())?;
                if job.id != *id {
                    return Err("Job response identity changed".into());
                }
                self.status = format!("Management job: {:?}", job.state);
                self.job = Some(job);
            }
        }
        Ok(())
    }

    fn refresh_receipt(&mut self) {
        if self.pending.is_none()
            && self.queued.is_none()
            && let Some(job) = &self.job
            && !job.state.active()
        {
            self.queued = Some(Request::Job(job.id.clone()));
        }
    }

    fn reload(&mut self) {
        if !self.unsupported
            && self.pending.is_none()
            && self.job.as_ref().is_none_or(|job| !job.state.active())
            && let Some(fence) = &self.fence
        {
            self.queued = Some(Request::Describe(fence.clone()));
            self.description = None;
            self.draft = Value::Null;
        }
    }

    fn apply(&mut self) {
        if self.pending.is_some()
            || self.queued.is_some()
            || self.uncertain_start
            || self
                .job
                .as_ref()
                .is_some_and(|job| job.state.active() || job.state == JobState::Unknown)
        {
            return;
        }
        if let (Some(fence), Some(description)) = (&self.fence, &self.description)
            && self.draft != description.settings
        {
            self.queued = Some(Request::Rebuild {
                fence: fence.clone(),
                configuration_sha256: description.configuration_sha256.clone(),
                settings: self.draft.clone(),
            });
        }
    }

    pub(crate) fn matches_settings(&self, ui: &egui::Ui) -> bool {
        crate::settings_search::query(ui).is_some_and(|query| {
            !query.is_empty()
                && self
                    .description
                    .as_ref()
                    .is_some_and(|description| form::matches_field("", &description.schema, query))
        })
    }

    pub fn show(&mut self, ui: &mut egui::Ui) {
        if self.fence.is_some() && !self.attempted {
            self.description_requested = true;
        }
        ui.scope(|ui| {
                if self.fence.is_none() {
                    ui.weak("Fresh verified RTC session required to edit startup settings.");
                }
                if !self.status.is_empty() {
                    ui.label(&self.status);
                }
                let busy = self.pending.is_some()
                    || self.queued.is_some()
                    || self.job.as_ref().is_some_and(|job| job.state.active());
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(
                            !busy && self.fence.is_some() && !self.unsupported,
                            egui::Button::new("Reload"),
                        )
                        .on_hover_text("Reload startup settings and discard the draft")
                        .clicked()
                    {
                        self.reload();
                    }
                    let dirty = self
                        .description
                        .as_ref()
                        .is_some_and(|description| description.settings != self.draft);
                    let can_apply = !busy
                        && dirty
                        && !self.uncertain_start
                        && self
                            .job
                            .as_ref()
                            .is_none_or(|job| job.state != JobState::Unknown);
                    if ui
                        .add_enabled(can_apply, egui::Button::new("Apply and restart"))
                        .on_hover_text("Restart with these settings. Controller and simulator state reset; unsaved live changes are not retained.")
                        .clicked()
                    {
                        self.apply();
                    }
                });
                if let Some(description) = &self.description {
                    ui.add_enabled_ui(!busy && !self.uncertain_start, |ui| {
                        form::show(ui, &description.schema, &mut self.draft, false);
                    });
                }
                if self.uncertain_start {
                    ui.separator();
                    ui.strong("Management receipt")
                        .on_hover_text("Native session observations remain in Display and RTC Session.");
                    ui.label("Unknown rebuild outcome · no automatic retry");
                    if let Some(error) = &self.start_error { ui.label(error); }
                    if let Some(fence) = &self.job_fence { ui.weak(format!("Requested session: {} · connection generation {}", fence.session_id, fence.generation)); }
                }
                let mut refresh_receipt = false;
                if let Some(job) = &self.job {
                    ui.separator();
                    ui.strong("Management receipt")
                        .on_hover_text("Native session observations remain in Display and RTC Session.");
                    ui.label(format!("Job {} · {:?}", job.id, job.state));
                    if !job.state.active() {
                        refresh_receipt = ui.add_enabled(!busy, egui::Button::new("Refresh receipt"))
                            .on_hover_text("Read the durable job outcome without restarting or retrying the rebuild")
                            .clicked();
                    }
                    if let Some(fence) = &self.job_fence { ui.weak(format!("Requested session: {} · connection generation {}", fence.session_id, fence.generation)); }
                    for text in [&job.stage, &job.error].into_iter().flatten() {
                        ui.label(text);
                    }
                    if let Some(id) = &job.session_id {
                        ui.label(format!("Reported replacement session: {id}"));
                    }
                    if job.state == JobState::Complete
                        && let (Some(locator), Some(fence)) = (&job.locator, &self.job_fence)
                        && ui
                            .add_enabled(
                                self.reconnect_allowed,
                                egui::Button::new("Reconnect to rebuilt session"),
                            )
                            .clicked()
                    {
                        self.reconnect = Some((fence.clone(), locator.clone()));
                    }
                }
                if refresh_receipt { self.refresh_receipt(); }
            });
    }
}

#[cfg(test)]
mod tests;
