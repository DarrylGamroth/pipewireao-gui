mod session_settings;
mod transaction;

use pipewireao_gui::profiling::{Inspection, ProfileMode, ProfileView, TraceKind, startup_profile};
use session_settings::SessionSettings;

pub use transaction::{
    ArtifactImportView, ArtifactPicker, Transaction, TransactionInput, TransactionRow, value_text,
};
use transaction::{StagedArtifact, TransactionBatch};

use std::{
    collections::{BTreeMap, BTreeSet},
    fs::OpenOptions,
    io::Write as _,
    sync::Arc,
    time::Instant,
};

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use pipewireao_gui::{
    client::{
        AdapterConfiguration, AdapterEvent, AdapterRequest, ClientAdapter, ClientModel, PropertyKey,
    },
    event_log::EventLog,
    operator_view::{CorrectionLoopBinding, SessionBinding},
    property_editor::{RtcPropertyDrafts, rtc_graph_controls},
    rtc::{
        CorrectionLoops, LoopAction, LoopIntent, RtcCommand, RtcLastOutcome, RtcModel, RtcRefresh,
        RtcRequest, RtcResult, RtcScalar, RtcSelectedSession, RtcSessionEntry, RtcSessionRecord,
        RtcSessionVerification, RtcState, SessionControl, background_read,
        clear_session_verification, record_session_verification,
    },
    view_panel::RtcPanelAction,
    workspace::reduce_observation_event,
};
use pipewireao_gui_native::{
    artifact_loader::stage_parameter_command,
    native_adapter::NativeAdapter,
    rtc_adapter::{RtcAdapter, RtcDiscovery},
    rtc_session::{NativeRtcSession, SubmitError, graph_session_matches, recovery_clock_ns},
};

use crate::{
    diagnostics::{LogScroll, RequestHistory},
    mirrors::Mirrors,
    navigation::list_row,
    text_input::TextInput,
    workspace::{Panel, focus_tile, focused_panel},
};

pub struct Target {
    pub graph: String,
    pub property: String,
}

pub enum Edit {
    ExportLog(TextInput),
    Input(TextInput),
    Property(TransactionInput),
    TransactionGraph(Box<crate::settings::Picker<String>>),
    TransactionTarget(usize),
    Artifact(Box<ArtifactPicker>),
    Confirm(Submission),
    Checking {
        request: RtcRequest,
        submission: Submission,
    },
}

pub struct Submission {
    pub graph: String,
    pub drafts: RtcPropertyDrafts,
    pub artifacts: Vec<StagedArtifact>,
    from_transaction: bool,
}

enum SessionAction {
    Control { page: Page, control: SessionControl },
    Loop { row: usize, intent: LoopIntent },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Focus {
    Workspace,
    Panel(Panel),
    Settings,
}

struct ReleaseConfirmation {
    generation: u64,
    session_id: String,
    row: usize,
    intent: LoopIntent,
}

struct Write {
    request: RtcRequest,
    graph: String,
    expected: BTreeMap<String, RtcScalar>,
    loop_title: Option<String>,
    reading_back: bool,
    batch_total: Option<usize>,
}

#[derive(Clone, Copy, Default, PartialEq)]
pub enum Page {
    #[default]
    Sessions,
    Simulator(usize),
    Transaction,
    Mirrors,
    Measurements,
    Wfs,
    Graph,
    Profiling(ProfileView),
    EventLog,
    SatelliteSpots,
    RequestHistory,
    Empty,
}

// Keep the configuration and its layout together while the bound RTC is absent.
// The disconnected workspace has its own built-ins and cannot overwrite that layout.
struct SessionViews {
    mirrors: Mirrors,
    simulators: Vec<pipewireao_gui::view_panel::ViewPanel>,
    measurements: crate::measurements::Measurements,
    wfs: crate::wfs::Wfs,
    workspace: crate::workspace::Workspace,
}

pub struct App {
    detached_views: Option<Box<SessionViews>>,
    pub entries: Vec<RtcSessionEntry>,
    pub selected: Option<RtcSelectedSession>,
    pub rtc: RtcModel,
    pub graph: ClientModel,
    pub log: EventLog,
    pub log_scroll: LogScroll,
    pub history: RequestHistory,
    pub mirrors: Mirrors,
    pub simulators: Vec<pipewireao_gui::view_panel::ViewPanel>,
    pub simulator_scroll: u16,
    pub measurements: crate::measurements::Measurements,
    pub wfs: crate::wfs::Wfs,
    pub session_row: usize,
    pub connection_open: bool,
    pub node_row: usize,
    pub filter_graphs: pipewireao_gui::filter_graph::GraphExpansion,
    pub graph_scroll: usize,
    pub profile_settings: Option<crate::profiling::ProfileSettings>,
    pub profile_panels:
        std::collections::BTreeMap<ProfileView, (Inspection, crate::profiling::Waterfall)>,
    profile_on_connect: bool,
    pub graph_properties: bool,
    pub graph_diagnostics: bool,
    pub loop_row: usize,
    pub page: Page,
    pub workspace: crate::workspace::Workspace,
    settings_focus: bool,
    session_settings: Option<SessionSettings>,
    pub shortcut_help: Option<usize>,
    pub satellite_spots: Option<crate::satellite_spots::View>,
    pub status: String,
    pub target: Option<Target>,
    pub edit: Option<Edit>,
    pub transaction: Transaction,
    binding: Option<SessionBinding>,
    resolved_parameters: Option<Box<[pipewireao_gui::artifact::ParameterBinding]>>,
    transaction_batch: Option<TransactionBatch>,
    discovery: Option<RtcDiscovery>,
    session: NativeRtcSession,
    last_session: Option<RtcSessionRecord>,
    pending_session_action: Option<(u64, Option<String>, SessionAction)>,
    release_confirmation: Option<ReleaseConfirmation>,
    pub verifying_session: Option<RtcSessionRecord>,
    observation: Option<NativeAdapter>,
    observed_remote: Option<String>,
    write: Option<Write>,
    loops: CorrectionLoops,
    loop_graphs: Vec<String>,
    refresh: RtcRefresh,
    started: Instant,
}

impl App {
    pub fn new(binding: Option<SessionBinding>, target: Option<Target>) -> Self {
        let loop_graphs = binding
            .iter()
            .flat_map(|binding| &binding.correction_loops)
            .map(|binding| binding.graph.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        Self {
            detached_views: None,
            entries: Vec::new(),
            selected: None,
            rtc: RtcModel::new(),
            graph: ClientModel::default(),
            log: EventLog::default(),
            log_scroll: LogScroll::default(),
            history: RequestHistory::default(),
            mirrors: Mirrors::default(),
            simulators: Vec::new(),
            simulator_scroll: 0,
            measurements: crate::measurements::Measurements::default(),
            wfs: crate::wfs::Wfs::default(),
            session_row: 0,
            connection_open: false,
            node_row: 0,
            filter_graphs: Default::default(),
            graph_scroll: 0,
            profile_settings: None,
            profile_panels: Default::default(),
            profile_on_connect: false,
            graph_properties: false,
            graph_diagnostics: false,
            loop_row: 0,
            page: Page::default(),
            workspace: crate::workspace::Workspace::default(),
            settings_focus: false,
            session_settings: None,
            shortcut_help: None,
            satellite_spots: None,
            status: String::new(),
            target,
            edit: None,
            transaction: Transaction::default(),
            binding,
            resolved_parameters: None,
            transaction_batch: None,
            discovery: None,
            session: NativeRtcSession::default(),
            last_session: None,
            pending_session_action: None,
            release_confirmation: None,
            verifying_session: None,
            observation: None,
            observed_remote: None,
            write: None,
            loops: CorrectionLoops::default(),
            loop_graphs,
            refresh: RtcRefresh::default(),
            started: Instant::now(),
        }
    }

    pub fn detach_views(&mut self) {
        if self.binding.is_none() || self.detached_views.is_some() {
            return;
        }
        use std::mem::take;
        self.detached_views = Some(Box::new(SessionViews {
            mirrors: take(&mut self.mirrors),
            simulators: take(&mut self.simulators),
            measurements: take(&mut self.measurements),
            wfs: take(&mut self.wfs),
            workspace: self.workspace.replace_layout(Default::default()),
        }));
        if !matches!(self.page, Page::EventLog | Page::RequestHistory) {
            self.show_page(Page::Sessions);
        }
    }

    fn attach_views(&mut self) {
        if let Some(binding) = &self.binding
            && self
                .selected
                .as_ref()
                .is_some_and(|s| s.record.label == binding.label)
            && let Some(views) = self.detached_views.take()
        {
            self.mirrors = views.mirrors;
            self.simulators = views.simulators;
            self.measurements = views.measurements;
            self.wfs = views.wfs;
            self.workspace.replace_layout(views.workspace);
            crate::workspace::reconcile_arrangement(self);
            if self.target.is_some() {
                self.show_page(Page::Sessions);
            }
        }
    }

    pub fn configure_simulators(&mut self) {
        use pipewireao_gui::view_panel::ViewPanel;
        self.simulators = self
            .mirrors
            .document()
            .into_iter()
            .flat_map(ViewPanel::from_document)
            .filter(ViewPanel::is_simulator)
            .collect();
        self.simulator_scroll = 0;
    }

    pub fn busy(&self) -> bool {
        self.session_work_pending() || self.rtc.snapshot_ref().pending.is_some()
    }

    fn session_work_pending(&self) -> bool {
        self.transaction_batch.is_some()
            || self.discovery.is_some()
            || self.session.selecting()
            || self.pending_session_action.is_some()
    }

    pub fn profile_controls(
        &mut self,
    ) -> (
        &mut Inspection,
        &mut crate::profiling::Waterfall,
        &pipewireao_gui::client::ClientSnapshot,
    ) {
        let Page::Profiling(view) = self.page else {
            unreachable!("profiling controls require a profiling panel")
        };
        self.profile_for(view)
    }

    pub(crate) fn profile_for(
        &mut self,
        view: ProfileView,
    ) -> (
        &mut Inspection,
        &mut crate::profiling::Waterfall,
        &pipewireao_gui::client::ClientSnapshot,
    ) {
        let graph = self.graph.snapshot();
        let saved = (!self.profile_panels.contains_key(&view))
            .then(|| self.workspace.arrangement.profile(view))
            .flatten();
        let (inspection, waterfall) = self
            .profile_panels
            .entry(view)
            .or_insert_with(|| (Inspection::for_panel(view), Default::default()));
        if view == ProfileView::Overview {
            let empty = Default::default();
            inspection.heat.set_colormaps(
                self.mirrors
                    .document()
                    .map_or(&empty, |doc| doc.colormaps().as_ref()),
            );
        }
        if let Some(prefs) = saved {
            waterfall.window = inspection.restore_display(prefs);
        }
        (inspection, waterfall, graph)
    }

    pub(crate) fn inspect_frame(&mut self, cell: crate::profiling::HeatCell) {
        let (inspection, _, snapshot) = self.profile_controls();
        let selection = inspection.data(snapshot).and_then(|(p, _, monitor)| {
            let charts = inspection.heat_charts(
                monitor,
                p,
                inspection
                    .source
                    .min(monitor.sources.len().saturating_sub(1)),
            );
            monitor.select_chart(
                charts.get(cell.chart)?,
                cell.from,
                cell.to,
                cell.low..=cell.high,
                inspection.heat_bin(cell.chart),
            )
        });
        let Some(selection) = selection else {
            self.status =
                "No recorded frame in this cell. Enable detailed tracing before acquisition."
                    .into();
            return;
        };
        let (inspection, waterfall, snapshot) = self.profile_controls();
        inspection.pin_frame(snapshot, selection);
        waterfall.fit();
        waterfall.heat_focus = cell.chart;
    }

    fn open_profile_chart(&mut self, view: ProfileView) {
        let snapshot = self.graph.snapshot();
        let mode = snapshot.profile.as_ref().map(|p| p.mode);
        if mode.is_none()
            && snapshot.connection_status != pipewireao_gui::client::ConnectionStatus::Connected
        {
            self.status = "Connect to PipeWire to start profiling.".into();
            return;
        }
        crate::workspace::apply(
            self,
            pipewireao_gui::workspace_navigation::Action::Reveal(Panel::Profiling(view)),
        );
        if !mode.is_some_and(|m| view.available(m)) {
            self.set_collection(Some(view.collection(mode)));
        }
    }

    pub(crate) fn set_collection(&mut self, mode: Option<ProfileMode>) {
        self.profile_on_connect = false;
        let requests = self
            .graph
            .reduce_intent(pipewireao_gui::client::ClientIntent::Profile(mode));
        if let Some(adapter) = self.observation.as_mut() {
            submit_observations(&mut self.graph, adapter, requests);
        }
        if mode.is_none() {
            self.profile_panels.clear();
            self.profile_settings = None;
        } else if let Page::Profiling(view) = self.page
            && !mode.is_some_and(|m| view.available(m))
        {
            self.profile_settings = None;
        }
    }

    fn profiling_page(&self) -> bool {
        matches!(self.page, Page::Profiling(_))
    }

    pub fn show_page(&mut self, page: Page) {
        self.cancel_release_confirmation();
        self.workspace.clear_retained_tiles();
        if page == Page::Measurements {
            self.workspace.retain_charts(&self.measurements);
        }
        if self.page != page {
            self.profile_settings = None;
            self.settings_focus = false;
            self.simulator_scroll = 0;
        }
        if page != Page::Sessions {
            self.session_settings = None;
        }
        if page != Page::Mirrors {
            self.mirrors.close_settings();
        }
        if page == Page::Transaction && self.page != page {
            self.transaction.reload = true;
        }
        self.page = page;
    }

    pub fn toggle_maximize(&mut self) {
        if self.workspace.maximized || focused_panel(self).is_some() {
            self.workspace.maximized = !self.workspace.maximized;
            self.focus_content();
        }
    }

    fn view_target(&self) -> Option<Panel> {
        if self.edit.is_some() || self.editing_settings() || self.workspace.searching() {
            return None;
        }
        self.workspace.view_target(focused_panel(self))
    }

    pub fn can_add_view(&self) -> bool {
        match self.view_target() {
            Some(Panel::Chart(i)) => self.measurements.can_add_view(i),
            Some(Panel::Mirror(i)) => self.mirrors.can_add_view(i),
            Some(Panel::Wfs(i)) => self.wfs.can_add_view(i),
            _ => false,
        }
    }

    fn removable(&self, panel: Panel) -> bool {
        match panel {
            Panel::Chart(i) => self.measurements.removable(i),
            Panel::Mirror(i) => self.mirrors.is_copy(i),
            Panel::Wfs(i) => self.wfs.is_copy(i),
            _ => false,
        }
    }

    pub fn linked_view_settings(&self) -> pipewireao_gui::workspace::arrange::LinkedViews {
        let mut linked = self.mirrors.saved_views();
        for view in self.measurements.views() {
            linked.insert(view.id().to_owned(), view.saved_charts());
        }
        linked
    }

    fn save_views(&mut self, removed: Option<pipewireao_gui::workspace::arrange::RemovedView>) {
        let linked = self.linked_view_settings();
        self.workspace
            .arrangement
            .save_views(self.wfs.saved_views(), linked, removed);
    }

    pub fn toggle_panel_display(&mut self) {
        match self.page {
            Page::Mirrors => self.mirrors.toggle_correction_roles(),
            Page::Wfs => self.wfs.toggle_view(),
            _ => return,
        }
        self.save_views(None);
    }

    pub fn begin_add(&mut self) {
        let snapshot = self.graph.snapshot();
        let target = self.view_target();
        let presets = match target {
            Some(Panel::Chart(i)) => pipewireao_gui::view_panel::ChartSource::linked(
                snapshot,
                self.measurements.chart(i),
            ),
            Some(Panel::Mirror(i)) => self.mirrors.chart_presets(i, snapshot),
            Some(Panel::Wfs(i)) => self.wfs.chart_presets(i, snapshot),
            _ => vec![],
        };
        let copy = target.filter(|_| self.can_add_view()).and_then(|panel| {
            crate::workspace::layout_catalog(self)
                .into_iter()
                .find(|(_, p, _)| *p == panel)
                .map(|(_, _, title)| title)
        });
        let choices = pipewireao_gui::workspace_navigation::add_choices(copy, presets);
        let list = crate::settings::Picker::new(
            "Add".into(),
            choices.map(|(value, label)| (value, label, false)),
        );
        self.measurements.picker = Some(crate::measurements::AddPicker { list, parent: None });
    }

    pub fn add_view(&mut self) {
        if !self.can_add_view() {
            return;
        }
        let panel = match self.view_target() {
            Some(Panel::Mirror(i)) => self.mirrors.add_view(i).map(Panel::Mirror),
            Some(Panel::Chart(i)) => self.measurements.add_view(i).map(Panel::Chart),
            Some(Panel::Wfs(i)) => self.wfs.add_view(i).map(Panel::Wfs),
            _ => None,
        };
        if let Some(panel) = panel {
            self.save_views(None);
            crate::workspace::apply(
                self,
                pipewireao_gui::workspace_navigation::Action::Reveal(panel),
            );
        }
    }

    pub fn remove_view(&mut self) {
        if let Some(panel) = self.view_target() {
            self.remove_panel_view(panel);
        }
    }

    pub fn remove_panel_view(&mut self, panel: Panel) {
        if !self.removable(panel) {
            return;
        }
        // Use the usual hide transition to hand focus to another visible panel.
        crate::workspace::apply(
            self,
            pipewireao_gui::workspace_navigation::Action::SetVisibility(panel, false),
        );
        let removed = match panel {
            Panel::Mirror(i) => self.mirrors.remove_view(i),
            Panel::Chart(i) => self.measurements.remove_view(i),
            Panel::Wfs(i) => self.wfs.remove_view(i),
            _ => None,
        };
        if let Some(removed) = removed {
            self.workspace.removed_view(panel);
            self.save_views(Some(removed));
        }
    }

    pub fn toggle_measurement(&mut self) {
        let index = self.measurements.selected;
        if self.workspace.arrangement.current.is_some() {
            let visible = !self.measurements.selected_is_open();
            crate::workspace::apply(
                self,
                pipewireao_gui::workspace_navigation::Action::SetVisibility(
                    Panel::Chart(index),
                    visible,
                ),
            );
            return;
        }
        if self.measurements.selected_is_open() {
            self.workspace.forget_panel(Panel::Chart(index));
        }
        self.measurements.toggle_selected();
    }

    fn error(&mut self, error: String) {
        self.log.error("GUI", &error);
        self.status = error;
    }

    pub fn observe_remote(&mut self, remote: String) -> Result<(), String> {
        if self.binding.is_some()
            || self.target.is_some()
            || self.selected.is_some()
            || remote.trim().is_empty()
        {
            return Err(
                "An explicit observation remote requires a standalone view configuration".into(),
            );
        }
        self.observation = Some(NativeAdapter::start(Arc::new(|| {}), remote.clone())?);
        self.observed_remote = Some(remote);
        if self.wfs.has_sensors() && self.workspace.arrangement.current.is_none() {
            self.show_page(Page::Wfs);
        }
        Ok(())
    }

    pub fn open_profiler(&mut self) {
        crate::workspace::apply(
            self,
            pipewireao_gui::workspace_navigation::Action::Reveal(Panel::Profiling(
                ProfileView::Overview,
            )),
        );
        self.profile_on_connect = true;
    }

    pub fn standalone_remote(&self) -> Option<&str> {
        self.observed_remote
            .as_deref()
            .filter(|_| self.selected.is_none() && self.binding.is_none())
    }

    pub fn refresh(&mut self) {
        if self.discovery.is_none() {
            match RtcDiscovery::start() {
                Ok(worker) => {
                    self.discovery = Some(worker);
                    self.status = "Discovering RTC sessions…".into();
                }
                Err(error) => self.error(error),
            }
        }
    }

    pub fn select(&mut self) {
        if let Some(record) = self
            .entries
            .get(self.session_row)
            .and_then(|row| row.record.clone())
        {
            self.verify_session(record);
        }
    }

    pub fn can_reconnect(&self) -> bool {
        self.last_session.is_some()
            && !self.busy()
            && self.write.is_none()
            && self.edit.is_none()
            && (self.selected.is_none()
                || self.graph.snapshot().connection_status
                    == pipewireao_gui::client::ConnectionStatus::Disconnected)
    }

    pub fn reconnect(&mut self) {
        if self.can_reconnect()
            && let Some(record) = self.last_session.clone()
        {
            self.verify_session(record);
        }
    }

    fn verify_session(&mut self, record: RtcSessionRecord) {
        if self.session.selecting()
            || self.pending_session_action.is_some()
            || self.write.is_some()
            || self.transaction_batch.is_some()
            || self.edit.is_some()
        {
            return;
        }
        match RtcAdapter::select(
            record.clone(),
            self.rtc.snapshot_ref().generation.wrapping_add(1),
        ) {
            Ok(candidate) => {
                self.session.stage_selection(candidate);
                self.verifying_session = Some(record);
                self.status = "Verifying RTC session…".into();
            }
            Err(detail) => self.verification_failed(RtcSessionEntry {
                record: Some(record),
                verification: RtcSessionVerification::Inaccessible,
                detail,
            }),
        }
    }

    fn verification_failed(&mut self, mut entry: RtcSessionEntry) {
        let candidate = self.verifying_session.take();
        if entry.record.is_none() {
            entry.record = candidate;
        }
        if entry.detail.is_empty() {
            entry.detail = "RTC session verification failed".into();
        }
        self.status.clone_from(&entry.detail);
        self.log.error("RTC", &entry.detail);
        record_session_verification(&mut self.entries, entry);
    }

    pub fn begin_log_export(&mut self) {
        if self.log.entries().len() != 0 && self.edit.is_none() {
            self.edit = Some(Edit::ExportLog(TextInput::default()));
        }
    }

    fn export_log(&mut self, path: &str) -> std::io::Result<()> {
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)?
            .write_all(self.log.text().as_bytes())?;
        self.status = format!("Event log exported to {path}");
        Ok(())
    }

    pub fn disconnect(&mut self) {
        self.profile_panels.clear();
        self.profile_settings = None;
        self.cancel_release_confirmation();
        self.workspace.clear_retained_tiles();
        self.verifying_session = None;
        self.session
            .detach(&mut self.rtc, &mut self.log, self.selected.as_ref());
        self.rtc.disconnect();
        self.log.observe_rtc(self.rtc.snapshot_ref(), None);
        if self
            .mirrors
            .views
            .iter()
            .any(|view| view.dm_control_awaiting_observation())
        {
            for view in &mut self.mirrors.views {
                view.update_dm_control(self.rtc.snapshot_ref());
            }
            if let Some(error) = self
                .mirrors
                .views
                .iter()
                .filter_map(|view| view.dm_control_state()?.error())
                .next()
            {
                self.status = error.to_owned();
            }
        }
        if let Some(selected) = self.selected.take() {
            clear_session_verification(&mut self.entries, &selected.record);
        }
        self.session_settings = None;
        self.transaction = Transaction::default();
        self.resolved_parameters = None;
        if !matches!(self.page, Page::EventLog | Page::RequestHistory) {
            self.page = Page::Sessions;
        }
        self.refresh = RtcRefresh::default();
        self.pending_session_action = None;
        self.loops.update_session(self.rtc.snapshot_ref());
        self.observation = None;
        self.observed_remote = None;
        self.profile_on_connect = false;
        self.graph = ClientModel::default();
        self.mirrors.reset();
        self.configure_simulators();
        self.measurements.disconnect();
        self.wfs.configure(self.mirrors.document());
        self.log.observe_pipewire(self.graph.snapshot());
        if !matches!(self.edit, Some(Edit::ExportLog(_))) && self.edit.take().is_some() {
            self.status = "Edit cancelled.".into();
        }
        self.finish_write();
        if let Some(batch) = self.transaction_batch.take() {
            self.status = batch.disconnected_status(self.rtc.snapshot_ref());
        }
        self.detach_views();
    }

    fn submit(&mut self, command: RtcCommand) -> Result<RtcRequest, String> {
        self.submit_request(command, false)
    }

    fn submit_request(
        &mut self,
        command: RtcCommand,
        observation: bool,
    ) -> Result<RtcRequest, String> {
        self.submit_with_artifact(command, None, observation)
    }

    fn submit_with_artifact(
        &mut self,
        command: RtcCommand,
        file: Option<Arc<pipewireao_gui_native::artifact_loader::StagedFile>>,
        observation: bool,
    ) -> Result<RtcRequest, String> {
        self.session
            .submit(
                &mut self.rtc,
                &mut self.log,
                self.selected.as_ref(),
                command,
                file,
                observation,
            )
            .map_err(|error| match error {
                SubmitError::Admission(detail) | SubmitError::NotSent(detail) => detail,
            })
    }

    #[cfg(test)]
    pub fn poll(&mut self) -> bool {
        self.poll_visible(&[])
    }

    pub fn poll_visible(&mut self, panels: &[Panel]) -> bool {
        let mut changed = false;
        if let Some(result) = self.discovery.as_ref().and_then(RtcDiscovery::poll) {
            self.discovery = None;
            match result {
                Ok(entries) => {
                    self.entries = entries;
                    if let Some(selected) = &self.selected
                        && let Some(entry) = self
                            .entries
                            .iter_mut()
                            .find(|entry| entry.record.as_ref() == Some(&selected.record))
                    {
                        *entry = RtcSessionEntry::verified(selected);
                    }
                    self.session_row = self.session_row.min(self.entries.len().saturating_sub(1));
                    self.status.clear();
                }
                Err(error) => self.error(error),
            }
            changed = true;
        }
        if let Some(result) = self.session.poll_selection() {
            match result {
                Ok((adapter, selected)) => {
                    self.disconnect();
                    self.rtc.connect();
                    self.transaction.reload = true;
                    self.session.active = Some(adapter);
                    self.last_session = Some(selected.record.clone());
                    record_session_verification(
                        &mut self.entries,
                        RtcSessionEntry::verified(&selected),
                    );
                    self.selected = Some(selected);
                    self.attach_views();
                    self.log
                        .observe_rtc(self.rtc.snapshot_ref(), self.selected.as_ref());
                    self.status.clear();
                    if let Err(error) = self.submit(RtcCommand::Status) {
                        self.error(error);
                    }
                }
                Err(entry) => self.verification_failed(entry),
            }
            changed = true;
        }
        let events = self.session.poll(self.rtc.snapshot_ref().generation);
        changed |= !events.is_empty();
        let mut verified = false;
        for event in events {
            self.log
                .apply_rtc(&mut self.rtc, event, self.selected.as_ref());
            changed |= self.update_loops();
            verified |= matches!(
                self.rtc.snapshot_ref().last.as_ref(),
                Some(RtcLastOutcome::Accepted {
                    result: RtcResult::Status { .. },
                    ..
                })
            );
        }
        let session_matches = self.selected_owner_matches()
            && self.selected.as_ref().is_some_and(|selected| {
                self.binding
                    .as_ref()
                    .is_none_or(|binding| binding.label == selected.record.label)
            });
        if let Some(selected) = &self.selected
            && self.rtc.snapshot_ref().fresh_status
            && self.observed_remote.is_none()
        {
            let remote = selected.record.remote.clone();
            self.observed_remote = Some(remote.clone());
            match NativeAdapter::start(Arc::new(|| {}), remote) {
                Ok(adapter) => self.observation = Some(adapter),
                Err(error) => self.error(error),
            }
            changed = true;
        }
        if verified
            && self.rtc.snapshot_ref().graph_refresh_allowed()
            && let Some(target) = &self.target
            && let Err(error) = self.submit(RtcCommand::Properties {
                graph: target.graph.clone(),
            })
        {
            self.error(error);
        }
        if session_matches
            && self.rtc.snapshot_ref().fresh_status
            && let Some(resolved) = self.mirrors.resolve_instrument(|| {
                self.session
                    .active
                    .as_ref()
                    .and_then(RtcAdapter::instrument_definition)
                    .unwrap_or_else(|| Err("Instrument definition unavailable".into()))
            })
        {
            self.resolved_parameters = Some(resolved.parameters().into());
            self.wfs.configure(Some(&resolved));
            changed = true;
        }
        if let Some(adapter) = self.observation.as_mut() {
            let (mut mirrors, mut wfs, mut charts) = (Vec::new(), Vec::new(), Vec::new());
            if session_matches {
                for &panel in panels {
                    match panel {
                        Panel::Mirror(index) => mirrors.push(index),
                        Panel::Wfs(index) => wfs.push(index),
                        Panel::Chart(index) => charts.push(index),
                        _ => {}
                    }
                }
                charts = self.measurements.observed_plots(charts);
            } else if self.selected.is_none() && self.binding.is_none() {
                // Explicit standalone remote. No RTC verification or controls.
                wfs.extend(panels.iter().filter_map(|p| match p {
                    Panel::Wfs(i) => Some(*i),
                    _ => None,
                }));
            }
            changed |= poll_sources(
                adapter,
                &mut self.graph,
                &mut self.mirrors,
                &mut self.measurements,
                &mut self.simulators,
                &charts,
                Instant::now(),
            );
            let requests = self.graph.reconcile_observations();
            submit_observations(&mut self.graph, adapter, requests);
            let mut intents = self.mirrors.observe(self.graph.snapshot(), mirrors);
            // The first graph snapshot establishes the connection generation.
            // Earlier intents would be invalidated when it arrives.
            if let Some(intent) = startup_profile(&mut self.profile_on_connect, &self.graph) {
                intents.push(intent);
            }
            intents.extend(self.measurements.observe(self.graph.snapshot(), charts));
            intents.extend(self.wfs.observe(self.graph.snapshot(), wfs));
            for (index, view) in self.simulators.iter_mut().enumerate() {
                if session_matches && panels.contains(&Panel::Simulator(index)) {
                    view.request_primary_observations(&mut intents);
                } else {
                    view.pause_observations(&mut intents);
                }
            }
            for intent in intents {
                let requests = self.graph.reduce_intent(intent);
                submit_observations(&mut self.graph, adapter, requests);
            }
            for (inspection, waterfall) in self.profile_panels.values_mut() {
                let paused = inspection.paused();
                inspection.reconcile(self.graph.snapshot());
                if paused != inspection.paused() {
                    waterfall.fit();
                }
            }
            self.log.observe_pipewire(self.graph.snapshot());
            if let Some(target) = &self.target {
                // Selected inspector metadata supplies the exact advertised scalar constraints.
                let mut nodes = self
                    .graph
                    .snapshot()
                    .nodes
                    .iter()
                    .filter(|node| node.name == target.graph);
                let inspector = nodes
                    .next()
                    .and_then(|node| node.identity)
                    .filter(|_| nodes.next().is_none());
                if let Err(error) = adapter.configure(AdapterConfiguration {
                    selected_inspector: inspector,
                    ..Default::default()
                }) && self.status != error
                {
                    self.error(error);
                    changed = true;
                }
            }
        }
        if !self.rtc.snapshot_ref().connected && self.selected.is_some() {
            self.disconnect();
            return true;
        }
        let matches = self.graph_matches();
        self.filter_graphs
            .sync(self.graph.snapshot(), self.rtc.snapshot_ref(), matches);
        changed |= self.measurements.expire_spectra(Instant::now());
        changed |= self.wfs.tick_sources();
        for view in &mut self.mirrors.views {
            changed |= view.tick_sources();
        }
        changed |= self.finish_check() | self.finish_write();
        changed |= self.advance_transaction_batch();
        changed |= self.poll_session_settings();
        if self.page == Page::Transaction || panels.contains(&Panel::Transaction) {
            changed |= self.poll_transaction();
        }
        let now = self.started.elapsed().as_secs_f64();
        for view in &mut self.mirrors.views {
            view.update_dm_control_at(self.rtc.snapshot_ref(), now);
            if matches {
                view.sync_dm_settings(self.graph.snapshot());
            }
        }
        changed |= self.submit_mirror_edit(now);
        changed |= self.update_loops();
        changed |= self.dispatch_pending_session_action();
        let rtc = self.rtc.snapshot_ref();
        let refresh_status = !rtc.fresh_status && self.selected_owner_matches();
        let session_visible = matches!(self.page, Page::Sessions | Page::Simulator(_))
            || panels
                .iter()
                .any(|panel| matches!(panel, Panel::Session | Panel::Simulator(_)));
        let refresh_loops = (refresh_status || session_visible && self.graph_matches())
            && !self.busy()
            && self.edit.is_none()
            && self.write.is_none();
        if let Some(command) = self.refresh.next_command(
            self.rtc.snapshot_ref(),
            &self.loop_graphs,
            now,
            refresh_loops,
        ) {
            if let Err(error) = self.submit_request(command, true) {
                self.error(error);
            }
            changed = true;
        }
        changed
            | self.mirrors.update_clipping(now)
            | self.wfs.meters_settling()
            | self.mirrors.meters_settling()
    }

    fn submit_mirror_edit(&mut self, now: f64) -> bool {
        if self.transaction_batch.is_some() {
            return false;
        }
        let Some(index) = self
            .mirrors
            .shape_control_view()
            .filter(|_| self.page == Page::Mirrors)
        else {
            return false;
        };
        let session_matches = self.graph_matches();
        let snapshot = self.rtc.snapshot_ref();
        let view = &mut self.mirrors.views[index];
        let Some(RtcPanelAction::ApplyDmOffset {
            binding,
            values,
            generation,
            session_id,
            source,
            ..
        }) = view.take_dm_control_action(snapshot, session_matches, now)
        else {
            return false;
        };
        let declared = self
            .binding
            .as_ref()
            .is_some_and(|session| session.graphs.contains(&binding.graph))
            && view.dm_control_source() == Some(source)
            && view
                .dm_shape_control_binding()
                .is_some_and(|control| control.parameter == binding)
            && snapshot.generation == generation
            && snapshot.session_id.as_deref() == Some(session_id.as_str());
        let result = if declared {
            stage_parameter_command(binding, &values)
        } else {
            Err("The shape-control target changed. Inspect the current offset".into())
        };
        let result = result.and_then(|(command, mut file)| {
            pipewireao_gui_native::artifact_loader::StagedFile::attach_settings(
                &mut file,
                view.dm_control_state().and_then(|c| c.issued_settings()),
            );
            self.session
                .submit(
                    &mut self.rtc,
                    &mut self.log,
                    self.selected.as_ref(),
                    command,
                    Some(file),
                    false,
                )
                .map_err(|error| match error {
                    SubmitError::Admission(detail) | SubmitError::NotSent(detail) => detail,
                })
        });
        match result {
            Ok(request) => view.set_dm_control_request(request),
            Err(error) => {
                self.log.error("RTC", &error);
                view.set_dm_control_error(error);
            }
        }
        true
    }

    fn declared_graphs(&self) -> &[String] {
        self.binding.as_ref().map_or(&[], |binding| &binding.graphs)
    }

    pub fn has_panel_settings(&self) -> bool {
        match self.page {
            Page::Sessions | Page::Profiling(_) => true,
            Page::Mirrors => self.mirrors.has_panels(),
            Page::Measurements => self.measurements.has_plots(),
            Page::Wfs => self.wfs.has_sensors(),
            _ => false,
        }
    }

    pub fn settings_open(&self) -> bool {
        match self.page {
            Page::Sessions => self.session_settings.is_some(),
            Page::Mirrors => self.mirrors.settings.is_some(),
            Page::Measurements => self.measurements.settings.is_some(),
            Page::Profiling(_) => self.has_panel_settings() && self.profile_settings.is_some(),
            Page::Wfs => self.wfs.settings_open(),
            _ => false,
        }
    }

    pub fn editing_settings(&self) -> bool {
        self.settings_input().is_some()
    }

    pub fn settings_input(&self) -> Option<crate::settings::InputMode> {
        if !self.settings_focused() {
            return None;
        }
        match self.page {
            Page::Sessions => self
                .session_settings
                .as_ref()
                .and_then(SessionSettings::input_mode),
            Page::Mirrors => self
                .mirrors
                .settings
                .as_ref()
                .and_then(|settings| settings.input_mode()),
            Page::Measurements => self
                .measurements
                .settings
                .as_ref()
                .and_then(|settings| settings.input_mode()),
            Page::Profiling(_) => self.profile_settings.as_ref().and_then(|s| s.input_mode()),
            Page::Wfs => self.wfs.settings_input(),
            _ => None,
        }
    }

    pub fn settings_focused(&self) -> bool {
        self.settings_focus && !self.workspace.focused && self.settings_open()
    }

    pub fn focus_content(&mut self) {
        self.workspace.leave();
        self.settings_focus = false;
    }

    pub fn focus_settings(&mut self) {
        self.workspace.leave();
        self.settings_focus = self.settings_open();
    }

    fn cycle_focus(&mut self, panels: &[Panel], backwards: bool) {
        let mut order = Vec::new();
        if self.workspace.shown() {
            order.push(Focus::Workspace);
        }
        let active = focused_panel(self);
        for &panel in panels {
            order.push(Focus::Panel(panel));
            if active == Some(panel) && self.settings_open() {
                order.push(Focus::Settings);
            }
        }
        if active.is_none() && self.settings_open() {
            order.push(Focus::Settings);
        }
        if order.is_empty() {
            return;
        }
        let current = if self.workspace.focused {
            Some(Focus::Workspace)
        } else if self.settings_focused() {
            Some(Focus::Settings)
        } else {
            focused_panel(self).map(Focus::Panel)
        };
        let next = match current.and_then(|focus| order.iter().position(|&entry| entry == focus)) {
            Some(index) if backwards => (index + order.len() - 1) % order.len(),
            Some(index) => (index + 1) % order.len(),
            None if backwards => order.len() - 1,
            None => 0,
        };
        match order[next] {
            Focus::Workspace => self.workspace.focused = true,
            Focus::Panel(panel) => focus_tile(self, panel, panels.iter().copied()),
            Focus::Settings => self.focus_settings(),
        }
    }

    pub fn close_panel_settings(&mut self) {
        if self.settings_open() {
            self.toggle_panel_sidebar();
            self.settings_focus = false;
        }
    }

    pub fn toggle_settings(&mut self) {
        if !self.settings_open() || self.settings_focused() {
            self.toggle_panel_sidebar();
        }
        self.focus_settings();
    }

    fn toggle_panel_sidebar(&mut self) {
        match self.page {
            Page::Sessions => {
                self.session_settings = if self.session_settings.is_some() {
                    None
                } else {
                    Some(SessionSettings::default())
                };
            }
            Page::Mirrors => self.mirrors.toggle_settings(),
            Page::Measurements => self.measurements.toggle_settings(),
            Page::Profiling(_) => {
                if self.profile_settings.take().is_none() {
                    let mut settings = crate::profiling::ProfileSettings::default();
                    settings.open(["Workspace profiling"]);
                    settings.open(["Display"]);
                    settings.open(["Heatmap traces"]);
                    settings.open(["Export"]);
                    self.profile_settings = Some(settings);
                }
            }
            Page::Wfs => self.wfs.toggle_settings(),
            _ => {}
        }
    }

    fn mirror_settings_key(&mut self, key: KeyCode) -> bool {
        if self.mirrors.settings_view().is_none() {
            return false;
        }
        let settings = self.mirrors.settings.as_ref().expect("Settings are open");
        if settings.input_mode().is_none() && matches!(key, KeyCode::Esc | KeyCode::Char('s')) {
            self.mirrors.close_settings();
            return true;
        }
        if !settings.handles(key) {
            return false;
        }
        let session_matches = self.graph_matches();
        let (settings, view, display) = self.mirrors.settings_parts().expect("Settings are open");
        settings.key(key, view, self.rtc.snapshot_ref(), session_matches, display);
        true
    }

    pub fn expanded_graph(&self) -> Option<(&str, std::borrow::Cow<'_, [String]>)> {
        let node = self.graph.snapshot().nodes.get(self.node_row)?;
        let info = self.filter_graphs.view(node).filter(|i| i.expanded)?;
        if !self.graph_properties {
            return Some((&info.title, std::borrow::Cow::Borrowed(&info.rows)));
        }
        let mut rows = Vec::new();
        for stage in info.stages() {
            let settings = info.settings(node, stage, self.rtc.snapshot_ref());
            rows.push(stage.to_owned());
            append_graph_settings(&mut rows, settings, self.graph_diagnostics);
        }
        Some((&info.title, std::borrow::Cow::Owned(rows)))
    }

    pub fn toggle_graph(&mut self) {
        self.graph_scroll = 0;
        if let Some(id) = self
            .graph
            .snapshot()
            .nodes
            .get(self.node_row)
            .and_then(|node| node.identity)
        {
            self.filter_graphs.toggle(id);
        }
    }

    pub fn graph_matches(&self) -> bool {
        graph_session_matches(
            self.binding.as_ref(),
            self.selected.as_ref(),
            self.rtc.snapshot_ref(),
            self.observed_remote.as_deref(),
            self.graph.snapshot(),
        )
    }

    fn update_loops(&mut self) -> bool {
        let matches = self.graph_matches();
        let snapshot = self.rtc.snapshot_ref();
        self.loops.update_session(snapshot);
        self.loops.configure(
            self.binding
                .as_ref()
                .map_or(&[], |binding| binding.correction_loops.as_slice()),
            matches,
            self.write.is_some(),
        );
        if matches {
            self.loops.update_recovery(snapshot, recovery_clock_ns());
        }
        self.release_confirmation
            .as_ref()
            .is_some_and(|selection| !self.release_confirmation_current(selection))
            && self.cancel_release_confirmation()
    }

    pub fn correction_loops(&self) -> &[CorrectionLoopBinding] {
        if self.detached_views.is_some() {
            &[]
        } else {
            self.loops.bindings()
        }
    }

    pub fn loop_closed(&self, row: usize) -> Option<bool> {
        let binding = self.correction_loops().get(row)?;
        self.loops.closed(binding, self.rtc.snapshot_ref())
    }

    pub fn pending_loop_change(&self) -> Option<(&str, &str, bool)> {
        if let Some((_, _, SessionAction::Loop { row, intent })) = &self.pending_session_action {
            let binding = self.correction_loops().get(*row)?;
            let closed = match intent {
                LoopIntent::Set(closed) => *closed,
                LoopIntent::GuardedClose(_) => true,
                _ => return None,
            };
            return Some((&binding.graph, &binding.property, closed));
        }
        let write = self.write.as_ref()?;
        write.loop_title.as_ref()?;
        let (property, RtcScalar::Bool(closed)) = write.expected.first_key_value()? else {
            return None;
        };
        Some((&write.graph, property, *closed))
    }

    fn selected_owner_matches(&self) -> bool {
        let rtc = self.rtc.snapshot_ref();
        rtc.connected
            && self.selected.as_ref().is_some_and(|selected| {
                rtc.session_id.as_deref() == Some(selected.record.session_id.as_str())
            })
    }

    fn session_controls_available(&self, page: Page) -> bool {
        let rtc = self.rtc.snapshot_ref();
        (page == Page::Sessions || (matches!(page, Page::Simulator(_)) && self.graph_matches()))
            && rtc.connected
            && self.session.active.is_some()
            && !self.session_work_pending()
            && (rtc.pending.is_none() || background_read(rtc))
            && self.edit.is_none()
            && self.write.is_none()
    }

    pub fn session_control_available(&self, control: SessionControl) -> bool {
        self.session_control_available_on(self.page, control)
    }

    pub fn session_control_available_on(&self, page: Page, control: SessionControl) -> bool {
        let rtc = self.rtc.snapshot_ref();
        self.session_controls_available(page)
            && (control == SessionControl::Refresh
                || (self.selected_owner_matches()
                    && rtc.fresh_status
                    && control.available_in(rtc.state)))
    }

    pub fn session_control(&mut self, control: SessionControl) {
        self.request_session_action(SessionAction::Control {
            page: self.page,
            control,
        });
    }

    pub fn loop_controls_available(&self) -> bool {
        self.page == Page::Sessions && self.session_loop_buttons_enabled()
    }

    // A click focuses the Session tile before dispatch. Register the button
    // on every visible Session tile, but keep keyboard actions scoped to it.
    pub fn session_loop_buttons_enabled(&self) -> bool {
        self.session_controls_available(Page::Sessions)
            && self.rtc.snapshot_ref().state == Some(RtcState::Running)
            && self.graph_matches()
    }

    pub fn loop_actions(&self, row: usize) -> impl Iterator<Item = LoopAction> {
        self.correction_loops()
            .get(row)
            .into_iter()
            .flat_map(|binding| self.loops.actions(binding, self.rtc.snapshot_ref()))
    }

    pub fn loop_detail(&self, row: usize) -> Option<(&str, &str)> {
        self.loops
            .recovery_label(&self.correction_loops().get(row)?.id, recovery_clock_ns()?)
    }

    pub fn act_on_loop(&mut self, row: usize, intent: &LoopIntent) {
        self.request_session_action(SessionAction::Loop {
            row,
            intent: intent.clone(),
        });
    }

    fn session_action_available(&self, action: &SessionAction) -> bool {
        match action {
            SessionAction::Control { page, control } => {
                self.page == *page && self.session_control_available(*control)
            }
            SessionAction::Loop { row, intent } => self.loop_action_available(*row, intent),
        }
    }

    fn loop_action_available(&self, row: usize, intent: &LoopIntent) -> bool {
        self.loop_controls_available()
            && self
                .loop_actions(row)
                .any(|action| action.intent.as_ref() == Ok(intent))
    }

    fn request_session_action(&mut self, action: SessionAction) {
        if !self.session_action_available(&action) {
            return;
        }
        let rtc = self.rtc.snapshot_ref();
        if background_read(rtc) {
            self.pending_session_action = Some((rtc.generation, rtc.session_id.clone(), action));
        } else {
            self.dispatch_session_action(action);
        }
    }

    fn dispatch_pending_session_action(&mut self) -> bool {
        let rtc = self.rtc.snapshot_ref();
        if rtc.pending.is_some() {
            return false;
        }
        let Some((generation, session_id, action)) = self.pending_session_action.take() else {
            return false;
        };
        if generation == rtc.generation
            && session_id == rtc.session_id
            && self.session_action_available(&action)
        {
            self.dispatch_session_action(action);
        } else {
            self.error("Session controls changed. Select the action again.".into());
        }
        true
    }

    fn dispatch_session_action(&mut self, action: SessionAction) {
        match action {
            SessionAction::Control { control, .. } => {
                self.status.clear();
                if let Err(error) = self.submit(control.command()) {
                    self.error(error);
                }
            }
            SessionAction::Loop { row, intent } => self.submit_loop_action(row, &intent),
        }
    }

    fn submit_loop_action(&mut self, row: usize, intent: &LoopIntent) {
        let binding = &self.correction_loops()[row];
        let (id, title) = (binding.id.clone(), binding.title.clone());
        self.loop_row = row;
        let mut loops = self.loops.clone();
        let result = loops
            .resolve_loop_intent(&id, intent, self.rtc.snapshot_ref(), recovery_clock_ns())
            .and_then(|command| {
                if matches!(intent, LoopIntent::Reconcile { .. }) {
                    self.submit(command)?;
                    self.status.clear();
                    Ok(())
                } else {
                    let title = matches!(intent, LoopIntent::Set(_) | LoopIntent::GuardedClose(_))
                        .then_some(title);
                    self.submit_write(command, title)
                }
            });
        match result {
            Ok(()) => self.loops = loops,
            Err(error) => self.error(error),
        }
    }

    pub fn session_shortcut(control: SessionControl) -> &'static str {
        match control {
            SessionControl::Start => "S",
            SessionControl::Stop => "T",
            SessionControl::Reset => "R",
            SessionControl::Refresh => "f",
        }
    }

    pub fn loop_shortcut(intent: &LoopIntent) -> &'static str {
        match intent {
            LoopIntent::Set(false) => "o",
            LoopIntent::Set(true) | LoopIntent::GuardedClose(_) => "l",
            LoopIntent::Reconcile { .. } => "v",
            LoopIntent::Release { .. } => "u",
            LoopIntent::Restore { .. } => "x",
        }
    }

    fn loop_key(&mut self, key: char) {
        let intent = self
            .loop_actions(self.loop_row)
            .filter_map(|action| action.intent.ok())
            .find(|intent| Self::loop_shortcut(intent).starts_with(key));
        let Some(intent) = intent else {
            return;
        };
        if matches!(intent, LoopIntent::Release { .. }) {
            let rtc = self.rtc.snapshot_ref();
            if let Some(session_id) = rtc.session_id.clone()
                && self.loop_action_available(self.loop_row, &intent)
            {
                self.release_confirmation = Some(ReleaseConfirmation {
                    generation: rtc.generation,
                    session_id,
                    row: self.loop_row,
                    intent,
                });
            }
        } else {
            self.act_on_loop(self.loop_row, &intent);
        }
    }

    pub fn confirming_release(&self) -> bool {
        self.release_confirmation.is_some()
    }

    pub fn cancel_release_confirmation(&mut self) -> bool {
        self.release_confirmation.take().is_some()
    }

    fn release_confirmation_current(&self, selection: &ReleaseConfirmation) -> bool {
        let rtc = self.rtc.snapshot_ref();
        !self.workspace.focused
            && selection.generation == rtc.generation
            && rtc.session_id.as_deref() == Some(selection.session_id.as_str())
            && selection.row == self.loop_row
            && self.loop_action_available(selection.row, &selection.intent)
    }

    fn matches(&self) -> bool {
        let instrument_matches = self
            .binding
            .as_ref()
            .and_then(|binding| binding.instrument.as_deref())
            .is_none_or(|id| {
                self.session
                    .active
                    .as_ref()
                    .and_then(RtcAdapter::instrument_definition)
                    .is_some_and(|definition| {
                        definition.is_ok_and(|definition| definition.id() == id)
                    })
            });
        instrument_matches && self.graph_matches()
    }

    fn stage(&self, text: &str) -> Result<Submission, String> {
        let target = self.target.as_ref().ok_or("No edit target configured")?;
        let controls = rtc_graph_controls(self.graph.snapshot(), &target.graph)
            .ok_or("Waiting for advertised graph properties")?;
        let mut drafts = RtcPropertyDrafts::default();
        drafts.reconcile(
            &target.graph,
            controls,
            self.rtc.snapshot_ref(),
            self.matches(),
        );
        drafts.stage_text(
            &PropertyKey::Name(target.property.clone()),
            text,
            controls,
            self.rtc.snapshot_ref(),
        )?;
        Ok(Submission {
            graph: target.graph.clone(),
            drafts,
            artifacts: Vec::new(),
            from_transaction: false,
        })
    }

    fn restore_drafts(&mut self, submission: Submission) {
        if submission.from_transaction
            && self.transaction_graph() == Some(submission.graph.as_str())
        {
            self.transaction.drafts = submission.drafts;
            self.transaction.artifacts = submission.artifacts;
        }
    }

    fn confirm(&mut self, submission: Submission) {
        if !submission.drafts.has_drafts() && !submission.artifacts.is_empty() {
            self.begin_transaction_batch(submission);
            return;
        }
        let checked = self.write_command(&submission).and_then(|_| {
            self.submit(RtcCommand::Properties {
                graph: submission.graph.clone(),
            })
        });
        match checked {
            Ok(request) => {
                self.edit = Some(Edit::Checking {
                    request,
                    submission,
                });
                self.status = "Checking the current values…".into();
            }
            Err(error) => {
                self.restore_drafts(submission);
                self.error(error);
            }
        }
    }

    fn write_command(&self, submission: &Submission) -> Result<RtcCommand, String> {
        let controls = rtc_graph_controls(self.graph.snapshot(), &submission.graph)
            .ok_or("The graph's property metadata disappeared")?;
        submission
            .drafts
            .command(controls, self.rtc.snapshot_ref(), self.matches())
    }

    fn finish_check(&mut self) -> bool {
        let Some(Edit::Checking { request, .. }) = &self.edit else {
            return false;
        };
        if self.rtc.snapshot_ref().pending.as_ref() == Some(request) {
            return false;
        }
        let Some(Edit::Checking {
            request,
            submission,
        }) = self.edit.take()
        else {
            unreachable!("edit was awaiting a read");
        };
        if !matches!(
            self.rtc.snapshot_ref().request_outcome(&request),
            Some(RtcLastOutcome::Accepted {
                result: RtcResult::Properties { .. },
                ..
            }),
        ) {
            self.restore_drafts(submission);
            self.error("Could not verify current values. No update was submitted.".into());
            return true;
        }
        if !submission.artifacts.is_empty() {
            self.begin_transaction_batch(submission);
            return true;
        }
        let result = self
            .write_command(&submission)
            .and_then(|command| self.submit_write(command, None));
        if let Err(error) = result {
            self.restore_drafts(submission);
            self.error(error);
        } else if submission.from_transaction {
            self.transaction_submitted();
        }
        true
    }

    fn submit_write(
        &mut self,
        command: RtcCommand,
        loop_title: Option<String>,
    ) -> Result<(), String> {
        let RtcCommand::PropertiesSet { graph, values, .. } = &command else {
            unreachable!("scalar writes use PropertiesSet");
        };
        let graph = graph.clone();
        let expected = values.clone();
        let request = self.submit(command)?;
        self.status = if loop_title.is_some() {
            String::new()
        } else {
            "Write submitted. Waiting for RTC reply…".into()
        };
        self.write = Some(Write {
            request,
            graph,
            expected,
            loop_title,
            reading_back: false,
            batch_total: None,
        });
        Ok(())
    }

    fn read_back_transaction(
        &mut self,
        graph: String,
        expected: BTreeMap<String, RtcScalar>,
        total: usize,
    ) {
        if self.matches()
            && let Ok(request) = self.submit(RtcCommand::Properties {
                graph: graph.clone(),
            })
        {
            self.write = Some(Write {
                request,
                graph,
                expected,
                loop_title: None,
                reading_back: true,
                batch_total: Some(total),
            });
            self.status =
                format!("All {total} operations acknowledged. Reading back scalar values…");
        } else {
            self.status =
                format!("All {total} operations acknowledged. Scalar readback unavailable.");
        }
    }

    fn finish_write(&mut self) -> bool {
        let Some(mut write) = self.write.take() else {
            return false;
        };
        let rtc = self.rtc.snapshot_ref();
        if rtc.pending.as_ref() == Some(&write.request) {
            self.write = Some(write);
            return false;
        }
        let batch_total = write.batch_total;
        let status = match rtc.request_outcome(&write.request) {
            Some(RtcLastOutcome::Accepted {
                result: RtcResult::Properties { graph, values },
                ..
            }) if write.reading_back => {
                if graph != &write.graph {
                    "Write acknowledged. Readback unavailable".into()
                } else if let Some((property, expected)) = write
                    .expected
                    .first_key_value()
                    .filter(|_| write.expected.len() == 1)
                {
                    match (values.get(property), write.loop_title.as_deref()) {
                        (Some(value), Some(_)) if value == expected => String::new(),
                        (Some(RtcScalar::Bool(closed)), Some(title)) => {
                            let state = if *closed { "closed" } else { "open" };
                            format!("{title} loop is still {state}")
                        }
                        (Some(value), None) if value == expected => {
                            format!("{property} set to {}", value.value_text())
                        }
                        (Some(value), None) => format!(
                            "{property} is {}. Requested {}",
                            value.value_text(),
                            expected.value_text()
                        ),
                        _ => "Write acknowledged. Readback unavailable".into(),
                    }
                } else if write.expected.keys().any(|key| !values.contains_key(key)) {
                    "Write acknowledged. Readback incomplete".into()
                } else if write
                    .expected
                    .iter()
                    .all(|(key, expected)| values.get(key) == Some(expected))
                {
                    format!("{} properties updated", write.expected.len())
                } else {
                    "Observed values differ from the submitted transaction".into()
                }
            }
            Some(RtcLastOutcome::Accepted { .. }) if !write.reading_back => {
                if self.graph_matches() {
                    match self.submit(RtcCommand::Properties {
                        graph: write.graph.clone(),
                    }) {
                        Ok(request) => {
                            write.request = request;
                            write.reading_back = true;
                            let status = if write.loop_title.is_some() {
                                String::new()
                            } else {
                                "Write acknowledged. Reading back…".into()
                            };
                            self.write = Some(write);
                            status
                        }
                        Err(error) => format!("Write acknowledged. Readback unavailable — {error}"),
                    }
                } else {
                    "Write acknowledged. Readback unavailable".into()
                }
            }
            _ if write.reading_back => "Write acknowledged. Readback unavailable".into(),
            Some(RtcLastOutcome::Rejected {
                accepted,
                rejection,
                ..
            }) => rejection.write_failure(*accepted),
            _ => "Write outcome unknown. Reconnect and read the value.".into(),
        };
        self.status = match batch_total {
            Some(total) => format!("All {total} operations acknowledged. {status}"),
            None => status,
        };
        true
    }

    #[cfg(test)]
    pub fn key_event(&mut self, key: KeyEvent) -> bool {
        self.key_with_panels(key, &[])
    }

    pub fn key(&mut self, key: KeyCode) -> bool {
        self.key_with_panels(key.into(), &[])
    }

    pub fn key_with_panels(&mut self, event: KeyEvent, panels: &[Panel]) -> bool {
        if event.kind == KeyEventKind::Release {
            return false;
        }
        if !(event.modifiers - KeyModifiers::SHIFT).is_empty() {
            if !matches!(event.code, KeyCode::Enter | KeyCode::Char('u')) {
                self.cancel_release_confirmation();
            }
            return false;
        }
        let key = match event.code {
            KeyCode::Tab if event.modifiers.contains(KeyModifiers::SHIFT) => KeyCode::BackTab,
            key => key,
        };
        let press = event.kind == KeyEventKind::Press;
        let plain_press = press && event.modifiers.is_empty();
        if self.connection_open {
            match key {
                KeyCode::Esc | KeyCode::F(4) if plain_press => self.connection_open = false,
                KeyCode::Enter
                    if plain_press
                        && self
                            .entries
                            .get(self.session_row)
                            .is_some_and(|e| e.record.is_some()) =>
                {
                    self.connection_open = false;
                    self.select();
                }
                KeyCode::Char('r') if plain_press => self.refresh(),
                KeyCode::Char('C') if press && self.can_reconnect() => {
                    self.connection_open = false;
                    self.reconnect();
                }
                KeyCode::Char('d') if plain_press && self.selected.is_some() => self.disconnect(),
                KeyCode::Char('q') if plain_press => return true,
                _ => {
                    if let Some(row) = list_row(self.session_row, self.entries.len(), key) {
                        self.session_row = row;
                    }
                }
            }
            return false;
        }
        if key == KeyCode::F(1) && plain_press {
            self.cancel_release_confirmation();
            self.shortcut_help = self.shortcut_help.is_none().then_some(0);
            return false;
        }
        if let Some(row) = &mut self.shortcut_help {
            match key {
                KeyCode::Esc => self.shortcut_help = None,
                KeyCode::Up => *row = row.saturating_sub(1),
                KeyCode::Down => *row = row.saturating_add(1),
                KeyCode::Home => *row = 0,
                KeyCode::End => *row = usize::MAX,
                _ => {}
            }
            return false;
        }
        if let Some(mut picker) = self.measurements.picker.take() {
            use pipewireao_gui::workspace_navigation::{AddChoice, AddEntry};
            match key {
                KeyCode::Esc => {
                    if let Some(parent) = picker.parent.take() {
                        picker.list = parent;
                        self.measurements.picker = Some(picker);
                    }
                }
                KeyCode::Enter if plain_press && !picker.list.empty() => {
                    if let Some(AddEntry::Browse(kind)) = picker.list.selected() {
                        self.measurements.picker = Some(crate::measurements::AddPicker::sources(
                            *kind,
                            self.graph.snapshot(),
                            picker.list,
                        ));
                        return false;
                    }
                    let Some(AddEntry::Direct(choice)) = picker.list.finish() else {
                        return false;
                    };
                    match choice {
                        AddChoice::AnotherView => self.add_view(),
                        AddChoice::Chart(kind, source) => {
                            match self.measurements.create_chart(
                                kind,
                                *source,
                                self.graph.snapshot(),
                            ) {
                                Ok(i) => {
                                    self.save_views(None);
                                    for companion in i + 1..self.measurements.panel_count() {
                                        crate::workspace::apply(
                                        self,
                                        pipewireao_gui::workspace_navigation::Action::SetVisibility(
                                            Panel::Chart(companion),
                                            true,
                                        ),
                                    );
                                    }
                                    self.workspace.reveal_created_chart(i);
                                    crate::workspace::apply(
                                        self,
                                        pipewireao_gui::workspace_navigation::Action::Reveal(
                                            Panel::Chart(i),
                                        ),
                                    );
                                    self.toggle_settings();
                                    self.status =
                                        "Chart created. Choose channels in Settings.".into();
                                }
                                Err(error) => self.status = error.into(),
                            }
                        }
                    }
                }
                _ => {
                    picker.list.key(key);
                    self.measurements.picker = Some(picker);
                }
            }
            return false;
        }
        if self.workspace.arrangement.editing() {
            crate::arrange::key(self, key);
            return false;
        }
        if self.page == Page::SatelliteSpots
            && !self.workspace.focused
            && let Some(view) = &mut self.satellite_spots
            && view.handles(event.code)
        {
            if event.kind == KeyEventKind::Press && view.key(event.code) {
                crate::workspace::apply(
                    self,
                    pipewireao_gui::workspace_navigation::Action::SetVisibility(
                        Panel::SatelliteSpots,
                        false,
                    ),
                );
            }
            return false;
        }
        if key == KeyCode::F(8) && plain_press && self.edit.is_none() {
            self.cancel_release_confirmation();
            crate::workspace::apply(
                self,
                pipewireao_gui::workspace_navigation::Action::Reveal(Panel::SatelliteSpots),
            );
            return false;
        }
        if let Some(selection) = self.release_confirmation.take() {
            match key {
                KeyCode::Enter if plain_press => {
                    if self.release_confirmation_current(&selection) {
                        self.act_on_loop(selection.row, &selection.intent);
                    }
                    return false;
                }
                KeyCode::Enter | KeyCode::Char('u') => {
                    if self.release_confirmation_current(&selection) {
                        self.release_confirmation = Some(selection);
                    }
                    return false;
                }
                KeyCode::Esc => return false,
                _ => {}
            }
        }
        match self.edit.take() {
            Some(Edit::ExportLog(mut path)) => {
                match key {
                    KeyCode::Esc => return false,
                    KeyCode::Enter if !path.text().is_empty() => match self.export_log(path.text())
                    {
                        Ok(()) => return false,
                        Err(error) => self.error(format!("Event log export failed: {error}")),
                    },
                    key => {
                        path.key(key, 4096);
                    }
                }
                self.edit = Some(Edit::ExportLog(path));
                return false;
            }
            Some(Edit::Input(mut text)) => {
                match key {
                    KeyCode::Esc => {}
                    KeyCode::Enter => match self.stage(text.text()) {
                        Ok(drafts) => self.edit = Some(Edit::Confirm(drafts)),
                        Err(error) => {
                            self.error(error);
                            self.edit = Some(Edit::Input(text));
                        }
                    },
                    key => {
                        text.key(key, 256);
                        self.edit = Some(Edit::Input(text));
                    }
                }
                return false;
            }
            Some(Edit::TransactionGraph(mut picker)) => {
                match key {
                    KeyCode::Esc => {}
                    KeyCode::Enter if !picker.empty() => {
                        if let Some(graph) = picker.finish() {
                            self.select_transaction_graph(&graph);
                        }
                    }
                    key => {
                        picker.key(key);
                        self.edit = Some(Edit::TransactionGraph(picker));
                    }
                }
                return false;
            }
            Some(Edit::TransactionTarget(row)) => {
                self.transaction_target_key(row, key);
                return false;
            }
            Some(Edit::Property(input)) => {
                self.transaction_input(input, key);
                return false;
            }
            Some(Edit::Artifact(picker)) => {
                self.artifact_picker_key(picker, key);
                return false;
            }
            Some(Edit::Confirm(submission)) => {
                match key {
                    KeyCode::Char('y') if plain_press => self.confirm(submission),
                    KeyCode::Esc | KeyCode::Char('n') => self.restore_drafts(submission),
                    _ => self.edit = Some(Edit::Confirm(submission)),
                }
                return false;
            }
            Some(check @ Edit::Checking { .. }) => match key {
                KeyCode::Esc => {
                    let Edit::Checking { submission, .. } = check else {
                        unreachable!()
                    };
                    self.restore_drafts(submission);
                    self.status = "Edit cancelled.".into();
                }
                KeyCode::Char('d') => self.disconnect(),
                KeyCode::Char('q') => return true,
                _ => self.edit = Some(check),
            },
            None => {}
        }
        if self.edit.is_none()
            && self.profiling_page()
            && !self.settings_focused()
            && !self.workspace.focused
            && (press || key != KeyCode::Enter)
        {
            let (inspection, waterfall, graph) = self.profile_controls();
            if let Some(selected) = &inspection.selection {
                if waterfall.key(key, &selected.capture, false) {
                    return false;
                }
                if key == KeyCode::Esc {
                    inspection.selection = None;
                    waterfall.fit();
                    return false;
                }
            }
            if inspection.view == ProfileView::Overview && graph.profile.is_some() {
                // An empty hovered bin has a time but no selectable frame.
                // Let the arrows resume navigation from the keyboard cursor.
                if matches!(
                    key,
                    KeyCode::Left | KeyCode::Right | KeyCode::Up | KeyCode::Down
                ) && let Some(cursor) = waterfall.heat.get_mut(waterfall.heat_focus)
                    && cursor.selected().is_none()
                {
                    cursor.hover = None;
                }
                if key == KeyCode::Char('V') && inspection.heat.trace_count() > 1 {
                    if let Some(cursor) = waterfall.heat.get_mut(waterfall.heat_focus) {
                        cursor.hover = None;
                    }
                    waterfall.heat_focus =
                        (waterfall.heat_focus + 1) % inspection.heat.trace_count();
                    return false;
                }
                if key == KeyCode::Esc && inspection.heat_range.take().is_some() {
                    waterfall.heat_anchor = None;
                    return false;
                }
            }
            if inspection.view == ProfileView::Overview
                && inspection.selection.is_none()
                && graph.profile.is_some()
                && let Some(cell) = waterfall
                    .heat
                    .get(waterfall.heat_focus)
                    .and_then(|cursor| cursor.selected())
            {
                match key {
                    KeyCode::Char('R') => {
                        if !inspection.paused() {
                            inspection.toggle(graph);
                        }
                        if waterfall.heat_anchor.take().is_none() || inspection.heat_range.is_none()
                        {
                            waterfall.heat_anchor = Some(cell);
                            inspection.heat_range = Some(pipewireao_gui::profiling::HeatRange {
                                start: cell.from,
                                end: cell.to,
                            });
                        }
                        return false;
                    }
                    KeyCode::Enter if graph.profile.as_ref().is_some_and(|p| p.mode.frames()) => {
                        self.inspect_frame(cell);
                        return false;
                    }
                    KeyCode::Left | KeyCode::Right | KeyCode::Up | KeyCode::Down => {
                        if !inspection.paused() {
                            inspection.toggle(graph);
                        }
                        let cursor = &mut waterfall.heat[waterfall.heat_focus];
                        cursor.navigate(key);
                        if inspection.heat_range.is_some()
                            && let Some(a) = waterfall.heat_anchor
                            && let Some(b) = cursor.selected()
                        {
                            inspection.heat_range = Some(pipewireao_gui::profiling::HeatRange {
                                start: a.from.min(b.from),
                                end: a.to.max(b.to),
                            });
                        }
                        return false;
                    }
                    _ => {}
                }
            }
            if let Some((profile, windows, monitor)) = inspection.data(graph)
                && inspection.view.available(profile.mode)
                && match inspection.view {
                    ProfileView::Trace | ProfileView::Controller => inspection
                        .trace_profile(monitor)
                        .is_some_and(|c| waterfall.key(key, c, false)),
                    ProfileView::Histogram => {
                        waterfall.key(key, windows.select(profile, waterfall.window), true)
                    }
                    _ => false,
                }
            {
                if waterfall.measuring() && !inspection.paused() {
                    inspection.toggle(graph);
                }
                return false;
            }
        }
        if self.edit.is_none()
            && !self.workspace.searching()
            && !self.editing_settings()
            && ((key == KeyCode::Char('z') && plain_press)
                || (key == KeyCode::Esc
                    && self.workspace.maximized
                    && !self.workspace.focused
                    && !self.settings_focused()))
        {
            self.toggle_maximize();
            return false;
        }
        if plain_press
            && matches!(key, KeyCode::F(4 | 5))
            && self.edit.is_none()
            && !self.workspace.searching()
            && !self.editing_settings()
        {
            self.cancel_release_confirmation();
            if key == KeyCode::F(4) {
                self.connection_open = true;
            } else if !self.workspace.maximized {
                self.workspace.cycle_page_limit();
            }
            return false;
        }
        if press
            && matches!(key, KeyCode::Char('<' | '>'))
            && !self.workspace.searching()
            && !self.editing_settings()
        {
            crate::workspace::change_page(self, key == KeyCode::Char('>'));
            return false;
        }
        // Some terminals report Shift separately even for an uppercase character.
        if self.workspace.focused && !self.workspace.searching() && press {
            match key {
                KeyCode::F(3) => {
                    if let Some(Panel::Chart(i)) = self.view_target() {
                        crate::workspace::apply(
                            self,
                            pipewireao_gui::workspace_navigation::Action::Reveal(Panel::Chart(i)),
                        );
                        self.measurements.rename(i);
                        self.focus_settings();
                    }
                    return false;
                }
                KeyCode::Char('N' | '+') => {
                    self.begin_add();
                    return false;
                }
                KeyCode::Char('S') => {
                    crate::arrange::save_workspace(self);
                    return false;
                }
                KeyCode::Char('A') => {
                    crate::arrange::begin(self);
                    return false;
                }
                KeyCode::Delete | KeyCode::Char('-') if plain_press => {
                    self.remove_view();
                    return false;
                }
                _ => {}
            }
        }
        if matches!(key, KeyCode::Tab | KeyCode::BackTab)
            && !self.workspace.searching()
            && !self.editing_settings()
        {
            self.cycle_focus(panels, key == KeyCode::BackTab);
            return false;
        }
        if self.workspace.focused && (key != KeyCode::Char('q') || self.workspace.searching()) {
            if let Some(action) = self.workspace.key(key) {
                crate::workspace::apply(self, action);
            }
            return false;
        }
        if self.page == Page::Sessions
            && self.settings_focused()
            && key == KeyCode::Enter
            && !plain_press
        {
            return false;
        }
        if key == KeyCode::Char('+') && !self.editing_settings() && press {
            self.begin_add();
            return false;
        }
        if self.settings_focused()
            && match self.page {
                Page::Profiling(_) => self.profile_settings_key(key),
                Page::Sessions => self.session_settings_key(key),
                Page::Mirrors => self.mirror_settings_key(key),
                Page::Measurements => self.measurements.settings_key(key, self.graph.snapshot()),
                Page::Wfs => {
                    let handled = self.wfs.settings_key(key);
                    if self.wfs.take_settings_change() {
                        self.save_views(None);
                    }
                    handled
                }
                _ => false,
            }
        {
            if matches!(self.page, Page::Mirrors | Page::Measurements)
                && !self.editing_settings()
                && self
                    .mirrors
                    .views
                    .iter()
                    .chain(self.measurements.views())
                    .any(|view| view.copy_count() > 0)
            {
                self.save_views(None);
            }
            return false;
        }
        if self.page == Page::Transaction && self.transaction_key(key, plain_press) {
            return false;
        }
        match key {
            KeyCode::Char('q') => return true,
            KeyCode::Char('r') => self.refresh(),
            KeyCode::Char('m') => self.show_page(Page::Mirrors),
            KeyCode::Char('t') => self.show_page(Page::Measurements),
            KeyCode::Char('w') if self.wfs.has_sensors() => self.show_page(Page::Wfs),
            KeyCode::Char('g') => self.show_page(Page::Graph),
            KeyCode::Char('c') => self.show_page(Page::Sessions),
            KeyCode::Char('C') if self.page == Page::Sessions => self.reconnect(),
            KeyCode::Char('i') if self.page == Page::Sessions => {
                self.show_page(Page::RequestHistory)
            }
            KeyCode::Esc | KeyCode::Char('i') if self.page == Page::RequestHistory => {
                self.show_page(Page::Sessions);
            }
            KeyCode::Char('e') if self.page == Page::EventLog => self.begin_log_export(),
            key if self.page == Page::EventLog && self.log_scroll.key(key) => {}
            key if self.page == Page::RequestHistory
                && self.history.key(self.rtc.snapshot_ref(), key) => {}
            KeyCode::Char('d') => self.disconnect(),
            KeyCode::Esc if self.settings_open() => {
                self.focus_settings();
                self.toggle_settings();
            }
            KeyCode::Char('s') if self.has_panel_settings() => self.toggle_settings(),
            KeyCode::Char('h') => self.workspace.toggle(),
            KeyCode::F(2) => self.workspace.toggle_focus(),
            KeyCode::Char('a') => self.show_page(Page::Transaction),
            KeyCode::Char(key)
                if press
                    && matches!(self.page, Page::Sessions | Page::Simulator(_))
                    && let Some(control) = SessionControl::ALL
                        .into_iter()
                        .find(|&control| Self::session_shortcut(control).starts_with(key)) =>
            {
                self.session_control(control);
            }
            KeyCode::Char('s')
                if self.page != Page::Sessions && self.selected.is_some() && !self.busy() =>
            {
                if let Err(error) = self.submit(RtcCommand::Status) {
                    self.error(error);
                }
            }
            KeyCode::Char('e') if self.target.is_some() && self.write.is_none() && !self.busy() => {
                if self.matches() {
                    self.status.clear();
                    self.edit = Some(Edit::Input(TextInput::default()));
                } else {
                    self.error(
                        "Attach to the configured RTC and wait for its status and graph.".into(),
                    );
                }
            }
            KeyCode::Left | KeyCode::Right | KeyCode::Char('[' | ']')
                if self.page == Page::Mirrors =>
            {
                self.mirrors
                    .switch_panel(matches!(key, KeyCode::Right | KeyCode::Char(']')));
            }
            KeyCode::Up
            | KeyCode::Down
            | KeyCode::PageUp
            | KeyCode::PageDown
            | KeyCode::Home
            | KeyCode::End
                if matches!(self.page, Page::Simulator(_)) =>
            {
                self.simulator_scroll = match key {
                    KeyCode::Up => self.simulator_scroll.saturating_sub(1),
                    KeyCode::Down => self.simulator_scroll.saturating_add(1),
                    KeyCode::PageUp => self.simulator_scroll.saturating_sub(8),
                    KeyCode::PageDown => self.simulator_scroll.saturating_add(8),
                    KeyCode::Home => 0,
                    _ => u16::MAX,
                };
            }
            KeyCode::Left if self.page == Page::Sessions => {
                self.loop_row = self.loop_row.saturating_sub(1);
            }
            KeyCode::Right if self.page == Page::Sessions => {
                self.loop_row =
                    (self.loop_row + 1).min(self.correction_loops().len().saturating_sub(1));
            }
            KeyCode::Char(key @ ('o' | 'l' | 'v' | 'x'))
                if self.page == Page::Sessions && plain_press =>
            {
                self.loop_key(key);
            }
            KeyCode::Char('u') if self.page == Page::Sessions && plain_press => {
                self.loop_key('u');
            }
            KeyCode::Char('v') if matches!(self.page, Page::Mirrors | Page::Wfs) => {
                self.toggle_panel_display()
            }
            KeyCode::Up | KeyCode::Down | KeyCode::Home | KeyCode::End
                if self.page == Page::Mirrors =>
            {
                let panel = self.mirrors.selected();
                if let Some(sample) = self.mirrors.sample(panel)
                    && let Some(index) =
                        list_row(self.mirrors.actuator(panel), sample.values.len(), key)
                {
                    self.mirrors.set_actuator(panel, index);
                }
            }
            KeyCode::Enter
                if self.page == Page::Graph && plain_press && !self.has_panel_settings() =>
            {
                self.toggle_graph()
            }
            KeyCode::Char('T')
                if matches!(self.page, Page::Graph | Page::Profiling(_)) && press =>
            {
                self.open_profile_chart(ProfileView::Trace);
            }
            KeyCode::Char(c @ ('O' | 'C' | 'H' | 'Y' | 'U'))
                if matches!(self.page, Page::Graph | Page::Profiling(_)) && press =>
            {
                self.open_profile_chart(match c {
                    'C' => ProfileView::Scheduling,
                    'H' => ProfileView::Histogram,
                    'Y' => ProfileView::Percentiles,
                    'U' => ProfileView::Controller,
                    _ => ProfileView::Overview,
                });
            }
            KeyCode::Char(c @ ('L' | 'F' | 'W' | 'B' | 'D' | 'A' | 'N' | '[' | ']'))
                if self.profiling_page() && press && self.graph.snapshot().profile.is_some() =>
            {
                let (inspection, waterfall, snapshot) = self.profile_controls();
                let (profile, windows, monitor) = inspection.data(snapshot).unwrap();
                let mode = profile.mode;
                match c {
                    'F' => {
                        if inspection.paused() {
                            waterfall.fit();
                        }
                        inspection.toggle(snapshot)
                    }
                    'D' if matches!(
                        inspection.view,
                        ProfileView::Trace | ProfileView::Controller
                    ) || inspection.selection.is_some() =>
                    {
                        inspection.show_breakdown = !inspection.show_breakdown;
                    }
                    'B' if inspection.view == ProfileView::Overview => {
                        inspection.next_heat_bin(waterfall.heat_focus);
                    }
                    'W' if windows.available() => waterfall.window = waterfall.window.next_window(),
                    'A' if matches!(
                        inspection.view,
                        ProfileView::Scheduling | ProfileView::Histogram
                    ) =>
                    {
                        inspection.show_async = !inspection.show_async;
                        inspection.offset = 0;
                    }
                    'N' if inspection.selection.is_none() => {
                        let count = if matches!(
                            inspection.view,
                            ProfileView::Trace | ProfileView::Controller
                        ) {
                            monitor.traces(inspection.trace).count()
                        } else {
                            monitor.sources.len()
                        };
                        waterfall.fit();
                        inspection.source = (inspection.source + 1) % count.max(1);
                        inspection.offset = 0;
                    }
                    '[' | ']'
                        if inspection.view == ProfileView::Trace
                            || inspection.selection.is_some() =>
                    {
                        if let Some(selected) = &mut inspection.selection {
                            waterfall.fit();
                            selected.select(if c == ']' {
                                selected.index + 1
                            } else {
                                selected.index.saturating_sub(1)
                            });
                            return false;
                        }
                        let kinds = TraceKind::available(mode);
                        let i = kinds
                            .iter()
                            .position(|k| *k == inspection.trace)
                            .unwrap_or_default();
                        inspection.trace =
                            kinds[(i + if c == ']' { 1 } else { kinds.len() - 1 }) % kinds.len()];
                        inspection.source = 0;
                        *waterfall = Default::default();
                    }
                    'L' if mode != ProfileMode::Latency => {
                        inspection.live();
                        *waterfall = Default::default();
                        self.set_collection(Some(ProfileMode::Latency));
                    }
                    _ => {}
                }
            }
            KeyCode::Down
            | KeyCode::Up
            | KeyCode::PageUp
            | KeyCode::PageDown
            | KeyCode::Home
            | KeyCode::End
                if self.profiling_page() && self.graph.snapshot().profile.is_some() =>
            {
                let (inspection, _, snapshot) = self.profile_controls();
                let Some((_, _, monitor)) = inspection.data(snapshot) else {
                    return false;
                };
                let count = match inspection.view {
                    ProfileView::Overview | ProfileView::Scheduling => monitor
                        .schedule
                        .iter()
                        .filter(|s| {
                            inspection.show_async
                                || s.role != pipewireao_gui::profiling::Role::Async
                        })
                        .count(),
                    _ => return false,
                };
                inspection.offset = match key {
                    KeyCode::Up => inspection.offset.saturating_sub(1),
                    KeyCode::PageUp => inspection.offset.saturating_sub(5),
                    KeyCode::Home => 0,
                    KeyCode::End => count,
                    KeyCode::Down => inspection.offset + 1,
                    _ => inspection.offset + 5,
                }
                .min(count.saturating_sub(1));
            }
            KeyCode::Char('P') if self.profiling_page() && press => {
                if std::mem::take(&mut self.profile_on_connect) {
                    return false;
                }
                if self.observation.is_some() {
                    let current = self.graph.snapshot().profile.as_deref();
                    let next = match self.page {
                        Page::Profiling(view)
                            if !current.is_some_and(|p| view.available(p.mode)) =>
                        {
                            Some(view.collection(current.map(|p| p.mode)))
                        }
                        _ => None,
                    };
                    self.set_collection(next);
                }
            }
            KeyCode::Char('p') if self.page == Page::Graph && plain_press => {
                self.graph_properties = !self.graph_properties;
                self.graph_diagnostics = false;
                self.graph_scroll = 0;
            }
            KeyCode::Char('D') if self.page == Page::Graph && self.graph_properties && press => {
                self.graph_diagnostics = !self.graph_diagnostics;
                self.graph_scroll = 0;
            }
            KeyCode::PageDown | KeyCode::PageUp if self.page == Page::Graph => {
                if let Some((_, rows)) = self.expanded_graph() {
                    self.graph_scroll = if key == KeyCode::PageUp {
                        self.graph_scroll.saturating_sub(5)
                    } else {
                        (self.graph_scroll + 5).min(rows.len().saturating_sub(1))
                    };
                }
            }
            KeyCode::Enter if self.page == Page::Measurements => self.toggle_measurement(),
            KeyCode::Left | KeyCode::Right | KeyCode::Up | KeyCode::Down
                if self.page == Page::Measurements =>
            {
                self.measurements
                    .move_selection(matches!(key, KeyCode::Right | KeyCode::Down));
            }
            KeyCode::Char('=' | '-' | '0')
                if self.page == Page::Wfs && self.wfs.showing_detector() =>
            {
                self.wfs.zoom(key)
            }
            KeyCode::Left | KeyCode::Right if self.page == Page::Wfs => {
                self.wfs.move_sensor(key == KeyCode::Right);
            }
            KeyCode::Up | KeyCode::Down | KeyCode::Home | KeyCode::End
                if self.page == Page::Wfs =>
            {
                self.wfs.navigate_rows(key);
            }
            KeyCode::Home | KeyCode::End if self.page == Page::Measurements => {
                let index = list_row(
                    self.measurements.selected,
                    self.measurements.panel_count(),
                    key,
                )
                .unwrap_or_default();
                self.measurements.select(index);
            }
            KeyCode::Up | KeyCode::Down | KeyCode::Home | KeyCode::End
                if self.page == Page::Graph =>
            {
                self.graph_scroll = 0;
                let (row, count) = (&mut self.node_row, self.graph.snapshot().nodes.len());
                *row = list_row(*row, count, key).unwrap_or(*row);
            }
            _ => {}
        }
        false
    }
}

fn poll_sources(
    adapter: &mut impl ClientAdapter,
    graph: &mut ClientModel,
    mirrors: &mut Mirrors,
    measurements: &mut crate::measurements::Measurements,
    simulators: &mut [pipewireao_gui::view_panel::ViewPanel],
    charts: &[usize],
    now: Instant,
) -> bool {
    let events = adapter.poll();
    let mut changed = !events.is_empty();
    for event in events {
        let source_changed = matches!(
            &event,
            AdapterEvent::Graph { .. } | AdapterEvent::Disconnected { .. }
        );
        let requests = reduce_observation_event(graph, event, None, false, &mut mirrors.views);
        submit_observations(graph, adapter, requests);
        measurements.ingest(graph.snapshot(), charts);
        if source_changed {
            // Observe removal even if a replacement arrives in the same poll.
            for view in &mut *simulators {
                view.update_sources_at(graph.snapshot(), now);
            }
        }
    }

    for view in &mut *simulators {
        if changed {
            view.update_sources_at(graph.snapshot(), now);
        }
        changed |= view.expire_simulator_progress(now);
    }
    changed
}

fn submit_observations(
    model: &mut ClientModel,
    adapter: &mut impl ClientAdapter,
    requests: Vec<AdapterRequest>,
) {
    for request in requests {
        match adapter.submit(request.clone()) {
            Ok(()) => model.adapter_submission_succeeded(&request),
            Err(error) => {
                model.adapter_submission_failed(&request, error);
            }
        }
    }
}

fn append_graph_settings(
    rows: &mut Vec<String>,
    settings: pipewireao_gui::filter_graph::StageSettings,
    diagnostics: bool,
) {
    if !settings.properties.is_empty() {
        rows.push("  Properties".into());
        for (name, value) in settings.properties {
            let startup = value
                .startup
                .map(|v| format!("  (startup {v})"))
                .unwrap_or_default();
            rows.push(format!("    {name}  {}{startup}", value.current));
        }
    }
    for (title, entries, visible) in [
        ("Configuration", settings.configuration, true),
        ("Diagnostics", settings.diagnostics, diagnostics),
    ] {
        if !visible || entries.is_empty() {
            continue;
        }
        rows.push(format!("  {title}"));
        rows.extend(entries.into_iter().map(|(k, v)| format!("    {k}  {v}")));
    }
}

#[cfg(test)]
mod tests;
