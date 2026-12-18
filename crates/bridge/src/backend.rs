//! Typed native backend shared by protocol modules. No transport or POD session API.
use crate::observation::SharedObservations;
use std::{
    collections::HashMap,
    path::Path,
    sync::{Arc, Mutex, Weak},
};
/// Native service options, independent of any listener, authentication, or transport.
///
/// Defaults select read-only observation on `pipewire-ao-0`, without an operator
/// configuration. Use [`Self::load_views`] to load an operator configuration and
/// its referenced palette catalogs together before enabling configured workflows.
#[derive(Clone)]
pub struct Config {
    /// Default PipeWire remote name; must be nonempty.
    /// Selected session attachments can use their own admitted remote.
    pub remote: String,
    /// Validated operator configuration as YAML bytes, matching `view_document`.
    pub(crate) view_config: Option<Vec<u8>>,
    /// Validated palette catalog bytes referenced by the operator configuration.
    pub(crate) view_colormaps: Vec<Vec<u8>>,
    /// Parsed operator configuration used for native identity and control checks.
    pub(crate) view_document: Option<pipewireao_gui::operator_view::OperatorViewDocument>,
    /// Expose RTC and RTC-dependent management operations after per-client verification.
    pub allow_rtc_controls: bool,
    /// Pre-observe the configured scalar and vector chart sources.
    pub retain_chart_history: bool,
    /// Maximum configured recorder span in source seconds.
    pub history_seconds: f64,
    /// Permit explicit direct engineering opt-in on the verified graph connection.
    pub allow_engineering_controls: bool,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            remote: "pipewire-ao-0".into(),
            view_config: None,
            view_colormaps: Vec::new(),
            view_document: None,
            allow_rtc_controls: false,
            retain_chart_history: false,
            history_seconds: 10.0,
            allow_engineering_controls: false,
        }
    }
}
impl Config {
    /// Load and validate an operator configuration and its referenced palette catalogs.
    ///
    /// The YAML bytes, parsed document, and catalogs are replaced together only
    /// after all inputs pass the existing configuration limits and validation.
    /// A file or validation error preserves the previous configuration. This
    /// performs no native connection or control operation.
    pub fn load_views(&mut self, path: &Path) -> Result<(), String> {
        let loaded = crate::configuration::Configuration::load(path)?;
        self.view_config = Some(loaded.text);
        self.view_colormaps = loaded.colormaps;
        self.view_document = Some(loaded.document);
        Ok(())
    }

    /// Validate the remote and supply an empty workspace for standalone inspection.
    pub fn validate(&mut self) -> Result<(), String> {
        if !(0.001..=86400.).contains(&self.history_seconds) {
            return Err("history seconds must be between 0.001 and 86400".into());
        }
        if self.remote.is_empty() {
            return Err("remote name is empty".into());
        }
        if self.view_document.is_none() {
            let empty = crate::configuration::Configuration::empty()?;
            self.view_config = Some(empty.text);
            self.view_colormaps = empty.colormaps;
            self.view_document = Some(empty.document);
        }
        Ok(())
    }
}

/// Shared native resources for typed per-client sessions.
///
/// Start one backend and retain it across protocol consumers. Observation, RTC,
/// management, and session selection methods return connection-owned handlers;
/// each keeps its native identity, capability, and operator enablement checks.
/// Observation delivers owned snapshots and never exposes native buffer leases.
/// Authentication, listeners, and transport concurrency limits belong to hosts.
#[derive(Clone)]
pub struct Backend {
    pub(crate) config: Config,
    pub(crate) instrument: Option<Arc<crate::instrument::InstrumentObserver>>,
    pub(crate) rtc: Option<Arc<crate::rtc::Control>>,
    pub(crate) full_rtc: Option<Arc<crate::rtc::Control>>,
    prepared: Arc<crate::management::PreparedRegistry>,
    rtc_workers: Arc<crate::rtc_adapter::WorkerBudget>,
    sessions: Option<Arc<crate::sessions::SessionBroker>>,
    targets: Arc<Mutex<HashMap<String, Weak<Backend>>>>,
    selected_target: Option<Arc<crate::sessions::SessionTarget>>,
    attachment: Option<String>,
    pub(crate) observations: Arc<SharedObservations>,
    recorder: Option<Arc<crate::observation::Recorder>>,
}
impl Backend {
    fn unstarted(config: Config) -> Self {
        let observations = Arc::new(SharedObservations::new(config.remote.clone()));
        Self {
            config,
            instrument: None,
            rtc: None,
            full_rtc: None,
            prepared: Arc::new(crate::management::PreparedRegistry::new()),
            rtc_workers: crate::rtc_adapter::WorkerBudget::new(crate::rtc::MAX_RTC_CLIENTS),
            sessions: None,
            targets: Arc::default(),
            selected_target: None,
            attachment: None,
            observations,
            recorder: None,
        }
    }
    /// Validate options and start the configured native observers and controllers.
    ///
    /// Returns shared backend ownership without opening a listener. Startup can
    /// fail for invalid options or native resource initialization.
    /// Successful startup does not prove that a native session
    /// is ready; current identity and session checks still apply to each request.
    pub fn start(mut options: Config) -> Result<Arc<Self>, String> {
        options.validate()?;
        options.remote = crate::instrument::absolute_remote(&options.remote)?
            .into_os_string()
            .into_string()
            .map_err(|_| "Bridge remote is not UTF-8")?;
        let mut service = Self::unstarted(options);
        service.instrument = Some(Arc::new(crate::instrument::InstrumentObserver::start(
            service.config.remote.clone(),
            service
                .config
                .view_document
                .as_ref()
                .and_then(|document| document.session())
                .map(|session| session.label.clone()),
        )?));
        if service.config.allow_rtc_controls
            && service
                .config
                .view_document
                .as_ref()
                .and_then(|doc| doc.session())
                .is_some()
        {
            service.rtc = Some(crate::rtc::Control::new(
                service.config.remote.clone(),
                service
                    .config
                    .view_document
                    .clone()
                    .ok_or("RTC view configuration is missing")?,
                Arc::clone(&service.rtc_workers),
            )?);
        }
        if service.config.allow_rtc_controls
            && service
                .config
                .view_document
                .as_ref()
                .and_then(|doc| doc.session())
                .is_some()
        {
            service.full_rtc = Some(crate::rtc::Control::with_registry(
                service.config.remote.clone(),
                service
                    .config
                    .view_document
                    .clone()
                    .ok_or("RTC view configuration is missing")?,
                Arc::clone(&service.prepared),
                Arc::clone(&service.rtc_workers),
            )?);
        }
        service.sessions = Some(crate::sessions::SessionBroker::new(
            service.config.remote.clone(),
            crate::configuration::Configuration {
                text: service
                    .config
                    .view_config
                    .clone()
                    .ok_or("Operator configuration is missing")?,
                colormaps: service.config.view_colormaps.clone(),
                document: service
                    .config
                    .view_document
                    .clone()
                    .ok_or("Operator configuration is missing")?,
            },
        )?);
        if service.config.retain_chart_history
            && let Some(doc) = &service.config.view_document
        {
            service.recorder = crate::observation::Recorder::start(
                service.observations.clone(),
                doc,
                service.config.history_seconds,
            )?;
        }
        Ok(Arc::new(service))
    }
    /// Resolve an attachment admitted by this backend's session selection handler.
    ///
    /// Returns resources bound to that selection's remote and native record,
    /// reusing an existing live selection when available. Invalid attachments and exhausted selection
    /// resources return errors. This does not grant operator opt-in or permit
    /// rebinding a connection with an unknown mutation outcome.
    pub fn select(&self, attachment: &str) -> Result<Arc<Self>, String> {
        let target = self
            .sessions
            .as_ref()
            .ok_or("Session selection unavailable")?
            .resolve(attachment)?;
        let mut targets = self
            .targets
            .lock()
            .map_err(|_| "Session resources unavailable")?;
        targets.retain(|_, entry| entry.strong_count() != 0);
        if let Some(existing) = targets.get(attachment).and_then(Weak::upgrade) {
            return Ok(existing);
        }
        if targets.len() >= 64 {
            return Err("Session resource limit reached".into());
        }
        let mut selected = self.clone();
        selected.config.remote = target.remote().to_owned();
        selected.config.view_document = Some(target.document().clone());
        selected.config.view_config = Some(target.configuration().text.clone());
        selected.config.view_colormaps = target.configuration().colormaps.clone();
        selected.attachment = Some(attachment.into());
        selected.observations = Arc::new(
            self.observations
                .for_target(target.remote(), target.record()),
        );
        selected.rtc = None;
        selected.full_rtc = None;
        selected.instrument = None;
        if let Some(record) = target.record() {
            let label = selected
                .config
                .view_document
                .as_ref()
                .and_then(|doc| doc.session())
                .map(|session| session.label.clone());
            if label.as_deref() == Some(record.label.as_str()) {
                selected.instrument = Some(Arc::new(
                    crate::instrument::InstrumentObserver::start_selected(
                        selected.config.remote.clone(),
                        label,
                        record.clone(),
                    )?,
                ));
                if selected.config.allow_rtc_controls {
                    selected.full_rtc = Some(crate::rtc::Control::with_registry_selected(
                        selected.config.remote.clone(),
                        target.document().clone(),
                        Arc::clone(&selected.prepared),
                        record.clone(),
                        Arc::clone(&selected.rtc_workers),
                    )?);
                }
            }
        }
        selected.selected_target = Some(target);
        let selected = Arc::new(selected);
        targets.insert(attachment.into(), Arc::downgrade(&selected));
        Ok(selected)
    }
}

#[path = "backend/controls.rs"]
mod controls;
/// Retained native control and selection handlers with owned typed responses.
pub use controls::{ManagementSession, RtcSession, SessionConnection};
/// Native discovery, bounded sample observation, and direct engineering access.
#[path = "backend/observation.rs"]
pub mod observation;
/// Typed native observations and the configured capability profile.
pub use observation::{
    ObservationSession, Parameters, Profile, RegistrySnapshot, SampleDelivery, SampleSubscription,
    SubscriptionRequest,
};
