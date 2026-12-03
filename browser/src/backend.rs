//! Browser orchestration of owned management data and shared update sequencing.
use super::{
    PipeWireAoApp,
    file_io::{BrowserFileEvent, BrowserFiles},
    management::ManagementClient,
};
use eframe::egui;
use pipewireao_gui::{
    artifact::{CatalogSelection, ParameterBinding},
    configuration::ConfigurationSnapshot,
    file_transfer::FileId,
    management::{Action, ErrorKind, Event, PreparedToken, Response},
    rtc::{RtcAdapter, RtcAdapterRequest, RtcCommand, RtcEvent, UpdateBatch, UpdateProgress},
    simulator_settings::{ResponseError, SessionFence},
    view_panel::RtcPanelAction,
};
use std::collections::VecDeque;

#[derive(Clone)]
struct Prepared {
    selection: CatalogSelection,
    token: PreparedToken,
    fence: SessionFence,
}
#[derive(Clone)]
pub(super) enum Update {
    Scalar(RtcCommand),
    Artifact(PreparedToken, CatalogSelection),
}
enum Purpose {
    Bind(SessionFence),
    Reconnect,
    Catalog,
    Prepare(CatalogSelection, SessionFence),
    Import {
        binding: ParameterBinding,
        file: FileId,
        fence: Option<SessionFence>,
    },
    Simulator(String),
}
struct Work {
    action: Action,
    purpose: Purpose,
}

#[derive(Default)]
pub(super) struct ManagementState {
    client: Option<ManagementClient>,
    files: BrowserFiles,
    configuration: ConfigurationSnapshot,
    queue: VecDeque<Work>,
    pending: Option<(u64, Purpose)>,
    prepared: Vec<Prepared>,
    import: Option<(FileId, ParameterBinding)>,
    fence: Option<SessionFence>,
    simulator_available: bool,
    attempted: bool,
    context: Option<(SessionFence, String)>,
    bound: Option<SessionFence>,
    selection: Option<pipewireao_gui::session_bridge::Selected>,
    pub(super) batch: Option<UpdateBatch<Update>>,
    pub(super) disconnected_batch_status: Option<String>,
}

fn fence(app: &PipeWireAoApp) -> Option<SessionFence> {
    let snapshot = app.rtc_model.snapshot();
    (snapshot.connected && snapshot.fresh_status && app.verified_graph_session_matches())
        .then(|| {
            snapshot.session_id.map(|session_id| SessionFence {
                generation: snapshot.generation,
                session_id,
            })
        })
        .flatten()
}
fn simulator_failure(app: &mut PipeWireAoApp, purpose: Purpose, error: ResponseError) {
    if let Purpose::Simulator(view) = purpose
        && let Some(settings) = app
            .views
            .iter_mut()
            .find(|item| item.id() == view)
            .and_then(|view| view.simulator_settings_mut())
    {
        settings.receive(Err(error));
    }
}

impl ManagementState {
    pub(super) fn waiting_for_reply(&self) -> bool {
        self.client.as_ref().is_some_and(ManagementClient::busy)
    }

    #[cfg(feature = "review")]
    pub(super) fn evidence(&self) -> serde_json::Value {
        serde_json::json!({
            "available": self.configuration.available,
            "busy": self.configuration.busy,
            "status": self.configuration.status,
            "bound": self.bound.is_some(),
            "file_busy": self.files.busy(),
            "catalog": self.configuration.catalog.items.iter().map(|item| serde_json::json!({"id":item.id,"label":item.label()})).collect::<Vec<_>>(),
            "prepared": self.prepared.iter().map(|entry| serde_json::json!({"id":entry.selection.id,"parameter":entry.selection.binding.parameter})).collect::<Vec<_>>(),
            "batch": self.batch.as_ref().map(|batch| serde_json::json!({"acknowledged":batch.acknowledged(),"total":batch.total()})),
            "disconnected_batch_status": self.disconnected_batch_status,
        })
    }

    pub(super) fn fits_available(&self) -> Result<(), &'static str> {
        if self.client.is_none() {
            Err("Connect to the bridge to open a FITS file.")
        } else if self.files.busy() {
            Err("A FITS file is already loading.")
        } else {
            Ok(())
        }
    }

    fn enqueue(&mut self, action: Action, purpose: Purpose) -> Result<(), String> {
        if self.client.is_none() {
            return Err("Management is disconnected".into());
        }
        if self.queue.len() >= 64 {
            return Err("Management request queue is full".into());
        }
        // Reads can coalesce; mutation/preparation requests are never retried.
        if matches!(purpose, Purpose::Catalog) {
            self.queue
                .retain(|work| !matches!(work.purpose, Purpose::Catalog));
            self.configuration.catalog_requested = true;
        }
        self.queue.push_back(Work { action, purpose });
        Ok(())
    }

    fn drain_receipts(&mut self, app: &mut PipeWireAoApp) -> Option<String> {
        let (responses, failure) = self.client.as_mut()?.poll();
        for response in responses {
            self.receive(app, response);
        }
        failure
    }

    pub(super) fn disconnect(&mut self, app: &mut PipeWireAoApp) {
        let failure = self.drain_receipts(app);
        self.client = None;
        self.attempted = false;
        self.files.disconnect(&mut app.fits_inspection);
        app.rtc_graph_controls_panel.set_import_target(None);
        app.rtc_graph_controls_panel.reset_import_choices(false);
        for work in self.queue.drain(..) {
            simulator_failure(
                app,
                work.purpose,
                ResponseError::Rejected("Management connection closed before send".into()),
            );
        }
        if let Some((_, purpose)) = self.pending.take() {
            simulator_failure(
                app,
                purpose,
                ResponseError::Unavailable(failure.unwrap_or_else(|| {
                    "Management connection closed; pending outcome unknown".into()
                })),
            );
        }
        self.prepared.clear();
        self.import = None;
        self.fence = None;
        self.context = None;
        self.bound = None;
        self.selection = None;
        self.configuration = ConfigurationSnapshot::default();
    }

    fn prepare(&mut self, app: &PipeWireAoApp, selection: CatalogSelection) -> Result<(), String> {
        let current = fence(app).ok_or("Verify the selected RTC before preparing an artifact")?;
        self.enqueue(
            Action::Prepare {
                selection: selection.clone(),
                fence: current.clone(),
            },
            Purpose::Prepare(selection, current),
        )
    }

    pub(super) fn action(
        &mut self,
        app: &mut PipeWireAoApp,
        action: RtcPanelAction,
    ) -> Result<(), String> {
        match action {
            RtcPanelAction::RefreshCatalog(after) => {
                self.enqueue(Action::Catalog { after }, Purpose::Catalog)
            }
            RtcPanelAction::LoadCatalogArtifact(id, binding) => {
                self.prepare(app, CatalogSelection { id, binding })
            }
            RtcPanelAction::ChooseArtifact(binding) => {
                app.session_binding
                    .as_ref()
                    .ok_or("Catalog operations require an explicit operator session scope")?;
                self.files.choose_artifact(binding.clone())?;
                if let Some((old, _)) = self.import.take() {
                    self.files.close(old)?;
                }
                app.rtc_graph_controls_panel
                    .set_import_target(Some(binding));
                app.rtc_graph_controls_panel.reset_import_choices(true);
                Ok(())
            }
            RtcPanelAction::ReadArtifact(dataset) => {
                let (file, binding) = self.import.take().ok_or("Select a file first")?;
                let current = fence(app);
                app.rtc_graph_controls_panel.reset_import_choices(true);
                // The registration owns this upload until the management reply.
                let queued = self.enqueue(
                    Action::Import {
                        file,
                        dataset,
                        binding: binding.clone(),
                    },
                    Purpose::Import {
                        binding,
                        file,
                        fence: current,
                    },
                );
                if queued.is_err() {
                    self.files.close(file)?;
                }
                queued
            }
            RtcPanelAction::ClearArtifact => {
                if let Some((file, _)) = self.import.take() {
                    self.files.close(file)?;
                }
                app.rtc_graph_controls_panel.set_import_target(None);
                app.rtc_graph_controls_panel.reset_import_choices(false);
                Ok(())
            }
            _ => Err("Not a management action".into()),
        }
    }

    fn receive(&mut self, app: &mut PipeWireAoApp, response: Response) {
        if let Event::Ready {
            catalog_available,
            simulator_available,
        } = response.event
        {
            self.files.connect(response.generation);
            self.configuration.available = catalog_available;
            self.configuration.status = if catalog_available {
                "Connected"
            } else {
                "Configuration store unavailable"
            }
            .into();
            self.simulator_available = simulator_available;
            return;
        }
        if self.files.on_response(&response, &mut app.fits_inspection) {
            return;
        }
        let Some((id, purpose)) = self.pending.take() else {
            return;
        };
        if id != response.id {
            app.rtc_diagnostic = Some("Management response correlation changed".into());
            return;
        }
        if let Purpose::Import { file, .. } = &purpose
            && let Err(error) = self.files.close(*file)
        {
            app.rtc_diagnostic = Some(error);
        }
        if let Event::Error { kind, detail } = response.event {
            self.configuration.status = format!("{kind:?}: {detail}");
            if matches!(purpose, Purpose::Import { .. } | Purpose::Prepare(..)) {
                app.rtc_graph_controls_panel.reset_import_choices(false);
            }
            match purpose {
                Purpose::Bind(_) => {
                    self.context = None;
                    self.bound = None;
                    app.rtc_diagnostic = Some(detail);
                }
                Purpose::Simulator(view) => {
                    if let Some(settings) = app
                        .views
                        .iter_mut()
                        .find(|item| item.id() == view)
                        .and_then(|view| view.simulator_settings_mut())
                    {
                        settings.receive(Err(if kind == ErrorKind::Rejected {
                            ResponseError::Rejected(detail)
                        } else {
                            ResponseError::Unavailable(detail)
                        }));
                    }
                }
                _ => app
                    .rtc_graph_controls_panel
                    .set_error(self.configuration.status.clone()),
            }
            return;
        }
        match (purpose, response.event) {
            (Purpose::Bind(expected), Event::RtcBound { fence: returned })
                if expected == returned =>
            {
                if fence(app).as_ref() == Some(&returned) {
                    self.bound = Some(returned);
                }
            }
            (Purpose::Reconnect, Event::SessionSelected { selection }) => {
                self.selection = Some(selection)
            }
            (Purpose::Catalog, Event::Catalog { page }) => {
                self.configuration.catalog = page;
                self.configuration.status = "Connected".into();
            }
            (
                Purpose::Prepare(selection, current),
                Event::Prepared {
                    token,
                    selection: returned,
                    preview,
                },
            ) => {
                if fence(app).as_ref() != Some(&current) || selection != returned {
                    return;
                }
                if app
                    .rtc_graph_controls_panel
                    .artifact_prepared(&selection, preview)
                {
                    self.prepared.retain(|entry| entry.selection != selection);
                    if self.prepared.len() < 64 {
                        self.prepared.push(Prepared {
                            selection,
                            token,
                            fence: current,
                        });
                    }
                }
                app.rtc_graph_controls_panel.reset_import_choices(false);
            }
            (
                Purpose::Import {
                    binding,
                    fence: current,
                    ..
                },
                Event::Registered { artifact },
            ) => {
                app.rtc_graph_controls_panel.reset_import_choices(false);
                if current.is_some()
                    && fence(app) == current
                    && let Some(selection) = app
                        .rtc_graph_controls_panel
                        .registered_artifact(&artifact, &binding)
                    && let Err(error) = self.prepare(app, selection)
                {
                    app.rtc_graph_controls_panel.set_error(error);
                }
                let _ = self.enqueue(Action::Catalog { after: None }, Purpose::Catalog);
            }
            (Purpose::Simulator(view), Event::SimulatorDescription { description }) => {
                if let Some(settings) = app
                    .views
                    .iter_mut()
                    .find(|item| item.id() == view)
                    .and_then(|view| view.simulator_settings_mut())
                {
                    settings.receive(
                        serde_json::to_value(description)
                            .map_err(|error| ResponseError::Unavailable(error.to_string())),
                    );
                }
            }
            (Purpose::Simulator(view), Event::SimulatorJob { job }) => {
                if let Some(settings) = app
                    .views
                    .iter_mut()
                    .find(|item| item.id() == view)
                    .and_then(|view| view.simulator_settings_mut())
                {
                    settings.receive(
                        serde_json::to_value(job)
                            .map_err(|error| ResponseError::Unavailable(error.to_string())),
                    );
                }
            }
            _ => app.rtc_diagnostic = Some("Unexpected management response".into()),
        }
    }

    pub(super) fn poll(&mut self, app: &mut PipeWireAoApp, context: &egui::Context, now: f64) {
        if self.client.is_none()
            && !self.attempted
            && app.rtc_full_profile
            && app.configuration_ready
            && app.adapter.is_some()
        {
            self.attempted = true;
            let origin = web_sys::window()
                .and_then(|window| window.location().origin().ok())
                .unwrap_or_default();
            let repaint = context.clone();
            match ManagementClient::connect_selected(
                &origin,
                &app.token,
                app.attachment.as_deref(),
                move || repaint.request_repaint(),
            ) {
                Ok(client) => self.client = Some(client),
                Err(error) => {
                    app.rtc_diagnostic = Some(error);
                    return;
                }
            }
        }
        if let Some(error) = self.drain_receipts(app) {
            self.client = None;
            for work in self.queue.drain(..) {
                simulator_failure(
                    app,
                    work.purpose,
                    ResponseError::Rejected(format!("Not sent: {error}")),
                );
            }
            if let Some((_, purpose)) = self.pending.take() {
                simulator_failure(app, purpose, ResponseError::Unavailable(error.clone()));
            }
            self.context = None;
            self.bound = None;
            self.prepared.clear();
            self.files.disconnect(&mut app.fits_inspection);
            self.import = None;
            app.rtc_graph_controls_panel.set_import_target(None);
            app.rtc_graph_controls_panel.reset_import_choices(false);
            app.rtc_graph_controls_panel.set_error(error.clone());
            self.configuration.available = false;
            self.configuration.status = error.clone();
            app.rtc_diagnostic = Some(error);
        }
        let current = fence(app);
        if current != self.fence {
            self.prepared.clear();
            self.bound = None;
            self.fence = current.clone();
            for work in std::mem::take(&mut self.queue) {
                let current_work = match &work.action {
                    Action::Prepare { fence, .. } | Action::BindRtc { fence, .. } => {
                        current.as_ref() == Some(fence)
                    }
                    Action::Simulator {
                        request: pipewireao_gui::simulator_settings::Request::Describe(fence),
                    }
                    | Action::Simulator {
                        request: pipewireao_gui::simulator_settings::Request::Rebuild { fence, .. },
                    } => current.as_ref() == Some(fence),
                    _ => true,
                };
                if current_work {
                    self.queue.push_back(work);
                } else {
                    simulator_failure(
                        app,
                        work.purpose,
                        ResponseError::Rejected("RTC identity changed before send".into()),
                    );
                }
            }
        }
        if self.client.is_some()
            && let Some(context) = app
                .rtc_adapter
                .as_mut()
                .and_then(pipewireao_gui::browser_rtc::BrowserRtc::take_management_context)
        {
            self.context = Some(context);
            self.bound = None;
        }
        if let Some((native, capability)) = self.context.as_ref()
            && current.as_ref() == Some(native)
            && self.bound.as_ref() != Some(native)
            && !matches!(self.pending, Some((_, Purpose::Bind(_))))
            && !self
                .queue
                .iter()
                .any(|work| matches!(work.purpose, Purpose::Bind(_)))
        {
            self.queue.push_front(Work {
                action: Action::BindRtc {
                    fence: native.clone(),
                    capability: capability.clone(),
                },
                purpose: Purpose::Bind(native.clone()),
            });
        }
        for action in std::mem::take(&mut app.inspection_actions) {
            if action == pipewireao_gui::fits_inspection::InspectionAction::OpenFile
                && let Err(error) = self.fits_available()
            {
                app.fits_inspection.set_error(error.into());
                continue;
            }
            self.files
                .process_inspection_actions([action], &mut app.fits_inspection);
        }
        if let Some(client) = self.client.as_mut() {
            let busy = client.busy();
            self.files
                .advance(&mut app.fits_inspection, context, busy, |action| {
                    client.submit(action)
                });
        }
        while let Some(event) = self.files.take_event() {
            match event {
                BrowserFileEvent::Ready {
                    file_id,
                    display_name: _,
                    datasets,
                    binding,
                } => {
                    if app
                        .rtc_graph_controls_panel
                        .set_import_datasets(&binding, datasets)
                    {
                        self.import = Some((file_id, binding));
                    } else if let Err(error) = self.files.close(file_id) {
                        app.rtc_diagnostic = Some(error);
                    }
                }
                BrowserFileEvent::Error(error) => {
                    app.rtc_graph_controls_panel.reset_import_choices(false);
                    app.rtc_graph_controls_panel.set_error(error);
                }
                BrowserFileEvent::Cancelled => {
                    app.rtc_graph_controls_panel.reset_import_choices(false)
                }
            }
        }
        for view in &mut app.views {
            if let Some(settings) = view.simulator_settings_mut()
                && let Some((fence, handle)) = settings.take_reconnect()
            {
                if let Err(error) =
                    self.enqueue(Action::Reconnect { handle, fence }, Purpose::Reconnect)
                {
                    app.rtc_diagnostic = Some(error);
                }
                break;
            }
        }
        let snapshot = app.rtc_model.snapshot();
        let verified =
            current.is_some() && self.bound == current && app.verified_graph_session_matches();
        for view in &mut app.views {
            if let Some(settings) = view.simulator_settings_mut() {
                settings.update(&snapshot, verified);
            }
        }
        if self.client.is_none() {
            // Settle deliberate work without starting a new automatic receipt read
            // or replacing the last validated receipt with a transport failure.
            for view in &mut app.views {
                if let Some(settings) = view.simulator_settings_mut() {
                    settings.reject_unsent_request("Not sent: management connection is closed");
                }
            }
        } else if self.pending.is_none()
            && self.queue.is_empty()
            && !self.files.busy()
            && self.client.as_ref().is_some_and(|client| !client.busy())
        {
            for view in &mut app.views {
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
                if self.simulator_available {
                    let _ = self.enqueue(Action::Simulator { request }, Purpose::Simulator(id));
                } else {
                    settings.receive(Err(ResponseError::Unavailable(
                        "Simulator management is unavailable".into(),
                    )));
                }
                break;
            }
        }
        let waiting_for_binding = self.queue.front().is_some_and(|work| match &work.action {
            Action::Prepare { fence, .. }
            | Action::Simulator {
                request: pipewireao_gui::simulator_settings::Request::Describe(fence),
            }
            | Action::Simulator {
                request: pipewireao_gui::simulator_settings::Request::Rebuild { fence, .. },
            } => self.bound.as_ref() != Some(fence),
            _ => false,
        });
        if !waiting_for_binding
            && self.client.as_ref().is_some_and(|client| !client.busy())
            && !self.files.busy()
            && let Some(work) = self.queue.pop_front()
        {
            match self.client.as_mut().unwrap().submit(work.action) {
                Ok(id) => self.pending = Some((id, work.purpose)),
                Err(error) => {
                    if let Purpose::Import { file, .. } = &work.purpose {
                        let _ = self.files.close(*file);
                        app.rtc_graph_controls_panel.reset_import_choices(false);
                    }
                    simulator_failure(
                        app,
                        work.purpose,
                        ResponseError::Rejected(format!("Not sent: {error}")),
                    );
                    self.configuration.status = error.clone();
                    app.rtc_graph_controls_panel.set_error(error);
                }
            }
        }
        self.configuration.busy = self.pending.is_some() || !self.queue.is_empty();
        app.rtc_graph_controls_panel
            .set_configuration(self.configuration.clone());
        app.rtc_graph_controls_panel
            .set_artifact_controls(app.rtc_full_profile);
    }

    pub(super) fn start_batch(
        &mut self,
        app: &mut PipeWireAoApp,
        properties: Option<RtcCommand>,
        artifacts: Vec<CatalogSelection>,
    ) -> Result<(), String> {
        if self.batch.is_some() {
            return Err("Wait for the active transaction".into());
        }
        let current = fence(app).ok_or("Verify the RTC before submitting")?;
        let mut updates = Vec::new();
        let mut graph = None;
        if let Some(command) = properties {
            let RtcCommand::PropertiesSet {
                graph: ref name, ..
            } = command
            else {
                return Err("Expected scalar properties".into());
            };
            graph = Some(name.clone());
            updates.push(Update::Scalar(command));
        }
        for selection in artifacts {
            if graph
                .as_ref()
                .is_some_and(|graph| graph != &selection.binding.graph)
            {
                return Err("A transaction must select one graph".into());
            }
            graph = Some(selection.binding.graph.clone());
            let prepared = self
                .prepared
                .iter()
                .find(|entry| entry.selection == selection && entry.fence == current)
                .ok_or("Prepare every artifact for the current session before submitting")?;
            updates.push(Update::Artifact(prepared.token, selection));
        }
        self.batch = Some(UpdateBatch::new(&app.rtc_model.snapshot(), updates)?);
        self.disconnected_batch_status = None;
        app.rtc_graph_controls_panel.transaction_submitted();
        app.rtc_graph_controls_panel
            .set_batch_state(true, Some("Submitting ordered updates".into()));
        Ok(())
    }

    pub(super) fn advance_batch(&mut self, app: &mut PipeWireAoApp) {
        let Some(mut batch) = self.batch.take() else {
            return;
        };
        match batch.observe(&app.rtc_model.snapshot()) {
            UpdateProgress::Waiting => self.batch = Some(batch),
            UpdateProgress::Complete => app.rtc_graph_controls_panel.set_batch_state(
                false,
                Some(format!("{} updates acknowledged", batch.acknowledged())),
            ),
            UpdateProgress::Stopped(reason) => app
                .rtc_graph_controls_panel
                .set_batch_state(false, Some(batch.stopped_status(&reason))),
            UpdateProgress::Ready => {
                let Some(update) = batch.next_update().cloned() else {
                    return;
                };
                let sent = match update {
                    Update::Scalar(command) => app.submit_rtc_command(command),
                    Update::Artifact(token, selection) => {
                        self.prepared.retain(|entry| entry.token != token);
                        let binding = selection.binding;
                        let command = RtcCommand::Parameter {
                            graph: binding.graph,
                            parameter: binding.parameter,
                            element_type: "F32_LE".into(),
                            dimensions: binding.shape,
                            schema: binding.schema,
                            path: String::new(),
                        };
                        match app.rtc_model.request(command) {
                            Ok(request) => {
                                let result = app
                                    .rtc_adapter
                                    .as_mut()
                                    .ok_or_else(|| "RTC controls disconnected".to_owned())
                                    .and_then(|adapter| {
                                        adapter.submit(
                                            RtcAdapterRequest::Command(request.clone()),
                                            Some(token),
                                        )
                                    });
                                if let Err(detail) = result {
                                    app.apply_rtc_event(RtcEvent::NotSent {
                                        generation: request.generation,
                                        id: request.id,
                                        detail,
                                    });
                                    false
                                } else {
                                    true
                                }
                            }
                            Err(error) => {
                                app.rtc_diagnostic = Some(error);
                                false
                            }
                        }
                    }
                };
                if sent && let Some(request) = app.rtc_model.snapshot().pending {
                    if let Err(error) = batch.mark_submitted(&request) {
                        app.rtc_graph_controls_panel.set_error(error);
                    } else {
                        self.batch = Some(batch);
                        return;
                    }
                }
                app.rtc_graph_controls_panel
                    .set_batch_state(false, Some(batch.stopped_status("Update was not sent")));
            }
        }
    }
}

impl PipeWireAoApp {
    pub(super) fn poll_management(&mut self, context: &egui::Context, now: f64) {
        let mut state = std::mem::take(&mut self.management_state);
        state.poll(self, context, now);
        let selection = state.selection.take();
        self.management_state = state;
        if let Some(selection) = selection {
            self.switch_attachment(selection, context);
        }
    }
    pub(super) fn management_action(&mut self, action: RtcPanelAction) {
        let mut state = std::mem::take(&mut self.management_state);
        if let Err(error) = state.action(self, action) {
            self.rtc_graph_controls_panel.reset_import_choices(false);
            self.rtc_graph_controls_panel.set_error(error);
        }
        self.management_state = state;
    }
    pub(super) fn start_update_batch(
        &mut self,
        properties: Option<RtcCommand>,
        artifacts: Vec<CatalogSelection>,
    ) {
        let mut state = std::mem::take(&mut self.management_state);
        if let Err(error) = state.start_batch(self, properties, artifacts) {
            self.rtc_graph_controls_panel.set_error(error);
        }
        self.management_state = state;
    }
    pub(super) fn advance_update_batch(&mut self) {
        let mut state = std::mem::take(&mut self.management_state);
        state.advance_batch(self);
        self.management_state = state;
    }
    pub(super) fn disconnect_management(&mut self) {
        let mut state = std::mem::take(&mut self.management_state);
        state.disconnect(self);
        self.management_state = state;
    }
}
