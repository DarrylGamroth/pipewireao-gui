//! Browser GUI with read-only attachment and deliberate RTC edits.
#![allow(dead_code)] // Shared navigation and Settings shell include desktop helpers.

use std::{
    collections::{BTreeMap, VecDeque},
    time::Duration,
};

use eframe::egui;
use pipewireao_gui::{
    browser_adapter::BrowserAdapter,
    browser_rtc::BrowserRtc,
    client::{
        AdapterConfiguration, AdapterEvent, AdapterRequest, ClientAdapter, ConnectionGeneration,
    },
    rtc::{
        RtcAdapter, RtcAdapterEvent, RtcAdapterRequest, RtcCapabilities, RtcCommand, RtcEvent,
        RtcLastOutcome, RtcSelectedSession,
    },
};
use pipewireao_gui::{
    client::{ClientIntent, ClientModel},
    graph_panel::GraphPanel,
    operator_view::{
        ConfigLimits, GroupSpec, OperatorViewDocument, SessionBinding,
        parse_and_validate_with_colormaps,
    },
    rtc::{RtcModel, RtcRefresh},
    view_panel::{
        RtcGraphControlsPanel, RtcPanel, SettingsLayout, ShelfArea, ShelfLayout, ShelfOptions,
        ShelfOrientation, ShelfSide, ViewPanel,
    },
    workspace_navigation::Navigation,
};
use wasm_bindgen::prelude::*;

mod accessibility;
mod backend;
mod export;
mod file_io;
mod management;
#[path = "../../src/main/navigation.rs"]
mod navigation;
#[path = "../../src/main/panel_settings.rs"]
mod panel_settings;
mod persistence;
#[path = "../../src/main/port_observation.rs"]
mod port_observation;
mod resources;
mod session_ui;
mod sessions;
mod transport;
mod view_config;
mod visibility;
#[path = "../../src/main/workspace_save.rs"]
mod workspace_save;
use pipewireao_gui::workspace::{self, panel_lifecycle, panel_routing, tiles};
use resources::{ResourceLoad, Resources};
use workspace::PanelTab;

#[derive(Default)]
struct BridgeCapabilities {
    full_observation: bool,
    shape_settings: bool,
    rtc_controls: bool,
    engineering_controls: bool,
}

struct PipeWireAoApp {
    accessibility: Option<accessibility::Accessibility>,
    management_state: backend::ManagementState,
    session_client: Option<sessions::SessionClient>,
    sessions_attempted: bool,
    connection_dialog: bool,
    connection_failed: bool,
    bridge_lost: bool,
    choosing_replacement: bool,
    selection_request: Option<u64>,
    pending_attachment: Option<session_ui::PendingAttachment>,
    selected_attachment: Option<pipewireao_gui::session_bridge::Selected>,
    attachment: Option<String>,
    session_releases: VecDeque<String>,
    view_config: view_config::BrowserViewConfig,
    pending_view_config: Option<view_config::LoadedViewConfig>,
    configuration_label: Option<String>,
    pending_workspace: Option<persistence::PendingWorkspace>,
    persistence_context: egui::Context,
    client_model: ClientModel,
    rtc_model: RtcModel,
    rtc_adapter: Option<BrowserRtc>,
    rtc_selected: Option<RtcSelectedSession>,
    rtc_enabled: bool,
    rtc_proof_valid: bool,
    rtc_diagnostic: Option<String>,
    rtc_queries: VecDeque<RtcCommand>,
    rtc_auto_attach: bool,
    rtc_full_profile: bool,
    rtc_controls_available: bool,
    shape_settings: bool,
    rtc_after_enable: Option<pipewireao_gui::view_panel::RtcPanelAction>,
    rtc_after_status: Option<pipewireao_gui::view_panel::RtcPanelAction>,
    rtc_scalar_binding: Option<(pipewireao_gui::client::NodeIdentity, u64)>,
    rtc_refresh: RtcRefresh,
    rtc_dm_issued: Option<(String, Vec<f32>)>,
    session_binding: Option<SessionBinding>,
    views: Vec<ViewPanel>,
    view_groups: Vec<GroupSpec>,
    view_group_ids: BTreeMap<String, String>,
    tiles_workspace: Option<tiles::TileWorkspace>,
    navigation: Navigation<PanelTab>,
    workspace_layout: ShelfLayout,
    arrange_ui: workspace::arrange_ui::ArrangeUi,
    settings_layout: SettingsLayout,
    settings_popup: Option<workspace::SettingsPopup>,
    event_log: pipewireao_gui::event_log::EventLog,
    fits_inspection: pipewireao_gui::fits_inspection::FitsInspectionPanel,
    inspection_actions: Vec<pipewireao_gui::fits_inspection::InspectionAction>,
    graph_panel: GraphPanel,
    rtc_panel: RtcPanel,
    rtc_graph_controls_panel: RtcGraphControlsPanel,
    panel_preview: bool,
    show_source_control_tooltips: bool,
    direct_engineering_access: bool,
    engineering_requested: bool,
    adapter: Option<BrowserAdapter>,
    token: String,
    display_period: Duration,
    generation: u64,
    diagnostic: Option<String>,
    workspace_notice: Option<String>,
    pending_config: Option<ResourceLoad<(Option<OperatorViewDocument>, BridgeCapabilities)>>,
    view_document: Option<OperatorViewDocument>,
    instrument: Option<pipewireao_gui::instrument_snapshot::InstrumentSnapshot>,
    instrument_graph: Option<(u64, pipewireao_gui::client::GraphSnapshot)>,
    instrument_check: Option<(u64, u64)>,
    instrument_state: Option<Result<(u64, String), String>>,
    pending_instrument:
        Option<ResourceLoad<pipewireao_gui::instrument_snapshot::InstrumentSnapshot>>,
    next_instrument_fetch: f64,
    configuration_ready: bool,
    // Persistence follows the last admitted configuration across disconnection.
    workspace_initialized: bool,
    page_visible: bool,
    background_tick_scheduled: bool,
    visibility_listener: Option<visibility::VisibilityListener>,
}

impl PipeWireAoApp {
    fn new() -> Self {
        let mut app = Self {
            accessibility: None,
            management_state: backend::ManagementState::default(),
            session_client: None,
            sessions_attempted: false,
            connection_dialog: false,
            connection_failed: false,
            bridge_lost: false,
            choosing_replacement: false,
            selection_request: None,
            pending_attachment: None,
            selected_attachment: None,
            attachment: None,
            session_releases: VecDeque::new(),
            view_config: Default::default(),
            pending_view_config: None,
            configuration_label: None,
            pending_workspace: None,
            persistence_context: egui::Context::default(),
            client_model: ClientModel::default(),
            rtc_model: RtcModel::default(),
            rtc_adapter: None,
            rtc_selected: None,
            rtc_enabled: false,
            rtc_proof_valid: false,
            rtc_diagnostic: None,
            rtc_queries: VecDeque::new(),
            rtc_auto_attach: false,
            rtc_full_profile: false,
            rtc_controls_available: false,
            shape_settings: false,
            rtc_after_enable: None,
            rtc_after_status: None,
            rtc_scalar_binding: None,
            rtc_refresh: RtcRefresh::default(),
            rtc_dm_issued: None,
            session_binding: None,
            views: Vec::new(),
            view_groups: Vec::new(),
            view_group_ids: BTreeMap::new(),
            tiles_workspace: None,
            navigation: Navigation::default(),
            workspace_layout: ShelfLayout::new(220.0),
            arrange_ui: Default::default(),
            settings_layout: SettingsLayout::default(),
            settings_popup: None,
            event_log: Default::default(),
            fits_inspection: pipewireao_gui::fits_inspection::FitsInspectionPanel::default(),
            inspection_actions: Vec::new(),
            graph_panel: GraphPanel::default(),
            rtc_panel: RtcPanel::default(),
            rtc_graph_controls_panel: RtcGraphControlsPanel::default(),
            panel_preview: false,
            show_source_control_tooltips: true,
            direct_engineering_access: false,
            engineering_requested: false,
            adapter: None,
            token: String::new(),
            display_period: pipewireao_gui::client::DEFAULT_OBSERVATION_UPDATE_RATE,
            generation: 0,
            diagnostic: None,
            workspace_notice: None,
            pending_config: None,
            view_document: None,
            instrument: None,
            instrument_graph: None,
            instrument_check: None,
            instrument_state: None,
            pending_instrument: None,
            next_instrument_fetch: 0.0,
            configuration_ready: false,
            workspace_initialized: false,
            page_visible: visibility::page_visible(),
            background_tick_scheduled: false,
            visibility_listener: None,
        };
        app.rtc_panel
            .set_lifecycle_controls(RtcCapabilities::BRIDGE.lifecycle);
        app.rtc_graph_controls_panel
            .set_artifact_controls(RtcCapabilities::BRIDGE.configuration_management);
        app.tiles_workspace = Some(workspace::default_workspace(&app.views));
        app
    }

    fn configure(&mut self, document: Option<OperatorViewDocument>) {
        self.rtc_graph_controls_panel.set_parameter_bindings(
            document
                .as_ref()
                .map_or(&[], |document| document.parameters()),
        );
        // Reconnection keeps the layout for the last admitted configuration,
        // including a workspace with only the built-in panels.
        if self.view_document == document {
            return;
        }

        self.arrange_ui.set_presets(
            document
                .as_ref()
                .map_or(&[], OperatorViewDocument::layout_presets),
        );
        if self
            .view_document
            .as_ref()
            .zip(document.as_ref())
            .is_some_and(|(current, incoming)| {
                current.same_configuration_ignoring_layout_presets(incoming)
            })
        {
            self.view_document = document;
            return;
        }

        self.workspace_notice = None;
        self.instrument_state = None;
        self.instrument_check = None;
        self.session_binding = document
            .as_ref()
            .and_then(|document| document.session().cloned());
        self.view_groups = document
            .as_ref()
            .map_or_else(Vec::new, |document| document.groups().to_vec());
        self.view_group_ids = document
            .iter()
            .flat_map(|document| document.views())
            .filter_map(|view| {
                view.group()
                    .map(|group| (view.id().to_owned(), group.to_owned()))
            })
            .collect();
        self.views = document
            .as_ref()
            .map_or_else(Vec::new, ViewPanel::from_document);
        if document.is_none() {
            self.graph_panel.set_colormaps(&Default::default());
        }
        self.fits_inspection.set_colormaps(
            document
                .as_ref()
                .map_or_else(Default::default, |document| document.colormaps().clone()),
        );
        self.view_document = document;
        let previous = self.tiles_workspace.as_ref();
        let log_visible = previous.is_some_and(|tiles| tiles.visible(&PanelTab::EventLog));
        let log_selected =
            previous.and_then(|tiles| tiles.selected_target()) == Some(PanelTab::EventLog);
        let mut tiles = workspace::default_workspace(&self.views);
        if log_selected {
            tiles.reveal(&PanelTab::EventLog);
        } else if log_visible {
            tiles.set_visible(PanelTab::EventLog, true);
        }
        self.navigation = Navigation::default();
        if let Some(target) = tiles.selected_target() {
            self.navigation.select(target);
        }
        self.tiles_workspace = Some(tiles);
    }

    fn connect(&mut self, context: &egui::Context) {
        let reconnecting = self.bridge_lost;
        self.disconnect();
        self.bridge_lost = reconnecting;
        self.generation += 1;
        self.client_model = ClientModel::default();
        self.retire_stale_port_inspectors();
        self.graph_panel = GraphPanel::default();
        for view in &mut self.views {
            view.update_sources(self.client_model.snapshot());
        }
        let origin = match web_sys::window().and_then(|window| window.location().origin().ok()) {
            Some(origin) => origin,
            None => {
                self.connection_failed = true;
                self.diagnostic = Some("Browser origin unavailable".into());
                return;
            }
        };
        let repaint = context.clone();
        match BrowserAdapter::connect(
            &origin,
            &self.token,
            ConnectionGeneration(self.generation),
            self.display_period,
            move || repaint.request_repaint(),
        ) {
            Ok(adapter) => {
                self.adapter = Some(adapter);
                self.rtc_auto_attach = true;
                self.diagnostic = None;
                self.start_configuration_load(context);
            }
            Err(error) => {
                self.connection_failed = true;
                self.diagnostic = Some(error);
            }
        }
    }

    fn start_configuration_load(&mut self, context: &egui::Context) {
        let token = self.token.clone();
        let attachment = self.attachment.clone();
        match ResourceLoad::start(
            "Browser configuration load",
            context,
            |resources| async move { load_config(&resources, &token, attachment.as_deref()).await },
        ) {
            Ok(load) => self.pending_config = Some(load),
            Err(error) => self.diagnostic = Some(error),
        }
    }

    fn configure_profile(
        &mut self,
        capabilities: BridgeCapabilities,
        context: &egui::Context,
    ) -> Result<(), String> {
        let full = capabilities.full_observation;
        self.rtc_full_profile = full;
        self.rtc_controls_available = capabilities.rtc_controls;
        self.shape_settings = capabilities.shape_settings;
        if full
            && self.attachment.is_some()
            && let Some(adapter) = self.adapter.as_mut()
        {
            adapter.set_engineering_available(capabilities.engineering_controls);
            return adapter.set_update_rate(self.display_period);
        }
        // Configuration and saved presentation are admitted before construction.
        // This also applies the saved cadence to the restricted profile, whose
        // existing sockets do not accept a live rate change.
        if let Some(mut adapter) = self.adapter.take() {
            adapter.disconnect();
        }
        self.client_model = ClientModel::default();
        self.retire_stale_port_inspectors();
        self.instrument_graph = None;
        let origin = web_sys::window()
            .and_then(|window| window.location().origin().ok())
            .ok_or("Browser origin unavailable")?;
        let repaint = context.clone();
        let mut adapter = BrowserAdapter::connect_selected(
            &origin,
            &self.token,
            ConnectionGeneration(self.generation),
            self.display_period,
            full,
            self.attachment.as_deref(),
            move || repaint.request_repaint(),
        )?;
        adapter.set_engineering_available(capabilities.engineering_controls);
        self.adapter = Some(adapter);
        Ok(())
    }

    fn save_workspace(&mut self, storage: &mut dyn eframe::Storage) -> Result<(), String> {
        if !self.workspace_initialized || self.tiles_workspace.is_none() {
            return Err("Connect to load your workspace before saving it.".into());
        }
        persistence::save(self, &self.persistence_context.clone(), storage)
    }

    fn restore_workspace(&mut self) {
        let log_selected = self
            .tiles_workspace
            .as_ref()
            .and_then(|tiles| tiles.selected_target())
            == Some(PanelTab::EventLog);
        if let Some(pending) = self.pending_workspace.take() {
            self.pending_workspace = persistence::apply(self, pending);
            if log_selected {
                self.reveal_panel(PanelTab::EventLog);
                self.navigation.select(PanelTab::EventLog);
            }
        }
    }

    fn disconnect(&mut self) {
        self.disconnect_connections();
        self.session_client = None;
        self.sessions_attempted = false;
        self.attachment = None;
        self.session_releases.clear();
        self.connection_failed = false;
        self.bridge_lost = false;
        self.choosing_replacement = false;
        self.selection_request = None;
        self.pending_attachment = None;
        self.selected_attachment = None;
        self.view_config.cancel();
        self.pending_view_config = None;
    }

    fn disconnect_connections(&mut self) {
        self.disconnect_management();
        self.engineering_requested = false;
        self.direct_engineering_access = false;
        self.disconnect_rtc();
        self.retire_resource_loads();
        if let Some(mut adapter) = self.adapter.take() {
            adapter.disconnect();
            for event in adapter.poll() {
                if !matches!(event, AdapterEvent::Disconnected { .. }) {
                    self.client_model.reduce_event(event);
                }
            }
        }
        // A deliberate disconnect must retire chart history just like a lost bridge.
        workspace::reduce_observation_event(
            &mut self.client_model,
            AdapterEvent::Disconnected {
                generation: ConnectionGeneration(self.generation),
                diagnostic: None,
            },
            self.tiles_workspace.as_ref(),
            self.page_visible,
            &mut self.views,
        );
        self.event_log
            .observe_pipewire(self.client_model.snapshot());
        self.retire_stale_port_inspectors();
        self.reconcile_instrument_views();
        for view in &mut self.views {
            view.update_sources(self.client_model.snapshot());
        }
    }

    fn retire_resource_loads(&mut self) {
        self.configuration_ready = false;
        self.pending_config = None;
        self.pending_instrument = None;
        self.next_instrument_fetch = 0.0;
        self.instrument = None;
        self.instrument_graph = None;
        self.instrument_check = None;
    }

    fn submit_requests(&mut self, requests: Vec<AdapterRequest>) {
        let errors = pipewireao_gui::client::submit_requests(
            &mut self.client_model,
            self.adapter
                .as_mut()
                .map(|adapter| adapter as &mut dyn ClientAdapter),
            self.direct_engineering_access,
            requests,
        );
        if let Some(error) = errors.into_iter().last() {
            self.diagnostic = Some(error);
        }
    }

    fn poll(&mut self, context: &egui::Context) {
        // RawInput time only advances during painting; polling also runs from
        // hidden-page timers. Use the same monotonic browser clock in both paths.
        let now = eframe::web::now_sec();
        let mut events = self.poll_pending_attachment(context, now);
        if let Some(adapter) = self.adapter.as_mut() {
            events.extend(adapter.poll());
        }
        let topology_changed = events.iter().any(port_observation::changes_port_topology);
        for mut event in events {
            match &mut event {
                AdapterEvent::Graph {
                    generation,
                    revision,
                    snapshot,
                } if generation.0 == self.generation => {
                    self.instrument_graph = Some((*revision, snapshot.clone()));
                }
                AdapterEvent::Disconnected {
                    generation,
                    diagnostic,
                } if generation.0 == self.generation => {
                    self.connection_failed = true;
                    let snapshot = self.client_model.snapshot();
                    if self.bridge_lost
                        || (snapshot.connection_generation == Some(*generation)
                            && snapshot.connection_status
                                == pipewireao_gui::client::ConnectionStatus::Connected)
                    {
                        self.bridge_lost = true;
                        self.event_log.error(
                            "Bridge",
                            diagnostic.as_deref().unwrap_or("Bridge connection closed"),
                        );
                        *diagnostic = None;
                        self.diagnostic = None;
                        self.cancel_pending_connection();
                        self.view_config.cancel();
                    } else if snapshot.connection_generation != Some(*generation) {
                        // An early close can precede the graph's first generation.
                        self.diagnostic = diagnostic.clone();
                    }
                    self.adapter = None;
                    self.retire_resource_loads();
                    self.disconnect_management();
                    self.engineering_requested = false;
                    self.direct_engineering_access = false;
                    self.disconnect_rtc();
                }
                _ => {}
            }
            let requests = workspace::reduce_observation_event(
                &mut self.client_model,
                event,
                self.tiles_workspace.as_ref(),
                self.page_visible,
                &mut self.views,
            );
            self.event_log
                .observe_pipewire(self.client_model.snapshot());
            self.submit_requests(requests);
        }
        if topology_changed {
            self.retire_stale_port_inspectors();
        }
        self.engineering_requested = self.engineering_requested
            && self
                .adapter
                .as_ref()
                .is_some_and(BrowserAdapter::engineering_access_requested);
        self.direct_engineering_access = self.engineering_requested
            && self
                .adapter
                .as_ref()
                .is_some_and(BrowserAdapter::engineering_enabled);
        if let Some(result) = self
            .pending_config
            .as_ref()
            .and_then(ResourceLoad::take_result)
        {
            self.pending_config = None;
            match result {
                Ok((document, capabilities)) => {
                    let graph_only = document.is_none();
                    if graph_only {
                        self.rtc_auto_attach = false;
                    }
                    self.configure(document);
                    self.configuration_ready = true;
                    self.workspace_initialized = true;
                    self.restore_workspace();
                    if let Err(error) = self.configure_profile(capabilities, context) {
                        self.diagnostic = Some(error);
                        return;
                    }
                    if graph_only {
                        self.diagnostic = Some(
                            "No operator views configured; PipeWire graph inspection is available."
                                .into(),
                        );
                    }
                }
                Err(error) => {
                    self.rtc_auto_attach = false;
                    self.connection_failed = true;
                    self.diagnostic = Some(error);
                }
            }
        }
        self.poll_instrument(context, now);
        self.reconcile_instrument_views();
        self.graph_panel.update(self.client_model.snapshot());
        if self.configuration_ready {
            if !self.connection_failed
                && self.client_model.snapshot().connection_status
                    == pipewireao_gui::client::ConnectionStatus::Connected
            {
                self.bridge_lost = false;
            }
            for view in &mut self.views {
                view.update_sources(self.client_model.snapshot());
            }
            workspace::update_chart_histories(
                self.tiles_workspace.as_ref(),
                self.page_visible,
                &mut self.views,
                self.client_model.snapshot(),
            );
            let requests = self.client_model.reconcile_observations();
            self.submit_requests(requests);
        }
        self.poll_sessions(context);
        self.poll_management(context, now);
        self.poll_rtc(context, now);
        self.update_event_log();
    }

    fn update_event_log(&mut self) {
        self.event_log
            .observe_pipewire(self.client_model.snapshot());
        self.event_log
            .observe_rtc(self.rtc_model.snapshot_ref(), self.rtc_selected.as_ref());
        self.event_log.observe_messages(
            self.workspace_notice.as_deref(),
            [self.diagnostic.as_deref(), self.rtc_diagnostic.as_deref()],
        );
    }

    fn schedule_poll(&self, context: &egui::Context) {
        // Socket and file callbacks wake the GUI. Keep polling only for work
        // that can advance or expire without a message from the bridge.
        if let Some(delay) = self
            .adapter
            .as_ref()
            .and_then(BrowserAdapter::next_poll_delay)
        {
            context.request_repaint_after(delay);
        }
        if self.pending_attachment.is_some()
            || self
                .session_client
                .as_ref()
                .is_some_and(sessions::SessionClient::busy)
            || self.management_state.waiting_for_reply()
            || self.rtc_adapter.as_ref().is_some_and(BrowserRtc::busy)
        {
            context.request_repaint_after(self.display_period);
        } else if self.rtc_adapter.is_some() {
            context.request_repaint_after(Duration::from_millis(250));
        }
    }

    fn apply_rtc_event(&mut self, event: RtcEvent) {
        self.event_log
            .apply_rtc(&mut self.rtc_model, event, self.rtc_selected.as_ref());
    }

    fn process_intents(&mut self, intents: Vec<ClientIntent>) {
        if let Some(enabled) = self.graph_panel.take_engineering_access_request() {
            self.engineering_requested = enabled;
            if let Some(adapter) = self.adapter.as_mut()
                && let Err(error) = adapter.set_engineering_access(enabled)
            {
                self.engineering_requested = false;
                self.diagnostic = Some(error);
            }
            if !self.engineering_requested {
                self.client_model
                    .reduce_event(AdapterEvent::EngineeringAccessRevoked {
                        generation: ConnectionGeneration(self.generation),
                    });
            }
            // Enable acknowledgement is consumed by poll; a request alone never arms edits.
            self.direct_engineering_access = self.engineering_requested
                && self
                    .adapter
                    .as_ref()
                    .is_some_and(BrowserAdapter::engineering_enabled);
        }
        let configuration_ready = self.configuration_ready;
        let requests = intents
            .into_iter()
            .filter(|intent| {
                configuration_ready
                    || !matches!(
                        intent,
                        ClientIntent::RequestObservation { .. }
                            | ClientIntent::RequestPortObservation { .. }
                    )
            })
            .flat_map(|intent| self.client_model.reduce_intent(intent))
            .collect();
        self.submit_requests(requests);
    }

    fn native_shape_session_matches(&self) -> bool {
        // Verification of an issued offset must not interrupt the active drag.
        // ShapeControl retains only the latest follow-up and waits for both
        // the exact reply and matching readback before issuing it.
        let verifying = self
            .rtc_after_enable
            .as_ref()
            .or(self.rtc_after_status.as_ref());
        self.verified_graph_session_matches()
            && matches!(
                verifying,
                None | Some(pipewireao_gui::view_panel::RtcPanelAction::ApplyDmOffset { .. })
            )
            && self.rtc_selected.as_ref().is_some_and(|selected| {
                self.instrument.as_ref().is_some_and(|instrument| {
                    instrument.session.as_ref().is_some_and(|session| {
                        session.label == selected.record.label
                            && session.session_id == selected.record.session_id
                            && session.owner_pid == selected.record.owner_pid
                            && session.incarnation == selected.record.incarnation
                            && session.remote == selected.record.remote
                            && session.node_name == selected.record.node_name
                            && session.global_id == selected.global_id
                            && session.object_serial == selected.object_serial
                    }) && self.instrument_graph.as_ref().is_some_and(|(_, graph)| {
                        instrument
                            .definition(
                                graph,
                                ConnectionGeneration(self.generation),
                                &selected.record.label,
                            )
                            .is_ok()
                    })
                })
            })
    }

    fn graph_session_matches(&self) -> bool {
        self.verified_graph_session_matches()
    }

    fn verified_graph_session_matches(&self) -> bool {
        self.rtc_model.snapshot().fresh_status && self.graph_identity_matches()
    }

    fn graph_identity_matches(&self) -> bool {
        let rtc = self.rtc_model.snapshot();
        rtc.connected
            && self.client_model.snapshot().connection_status
                == pipewireao_gui::client::ConnectionStatus::Connected
            && self.rtc_selected.as_ref().is_some_and(|selected| {
                self.session_binding.as_ref().is_some_and(|binding| {
                    rtc.session_id.as_deref() == Some(selected.record.session_id.as_str())
                        && self.instrument_graph.as_ref().is_some_and(|(_, graph)| {
                            selected
                                .record
                                .graph_endpoint(
                                    graph,
                                    ConnectionGeneration(self.generation),
                                    &binding.label,
                                    selected.global_id,
                                    selected.object_serial,
                                    selected.query_token,
                                )
                                .is_ok()
                        })
                })
            })
    }

    fn attach_rtc(&mut self, context: &egui::Context) {
        self.disconnect_rtc();
        if !self.rtc_controls_available {
            self.rtc_diagnostic = Some("RTC controls are disabled on this bridge".into());
            return;
        }
        let Some(origin) = web_sys::window().and_then(|window| window.location().origin().ok())
        else {
            self.rtc_diagnostic = Some("Browser origin unavailable".into());
            return;
        };
        let repaint = context.clone();
        match BrowserRtc::connect_selected(
            &origin,
            &self.token,
            if self.rtc_full_profile {
                pipewireao_gui::rtc_bridge::Profile::Full
            } else {
                pipewireao_gui::rtc_bridge::Profile::Restricted
            },
            self.attachment.as_deref(),
            move || repaint.request_repaint(),
        ) {
            Ok(adapter) => {
                self.rtc_adapter = Some(adapter);
                self.rtc_diagnostic = None;
            }
            Err(error) => self.rtc_diagnostic = Some(error),
        }
    }

    fn auto_attach_rtc(&mut self, context: &egui::Context) {
        if self.rtc_auto_attach
            && self.rtc_controls_available
            && self.configuration_ready
            && self.session_binding.is_some()
            && self.client_model.snapshot().connection_status
                == pipewireao_gui::client::ConnectionStatus::Connected
        {
            // Connect authorizes one attachment. The bridge verifies its retained
            // native client; Selected must then match the current graph before
            // any editor becomes available. HTTP metadata never grants control.
            self.attach_rtc(context);
        }
    }

    fn disconnect_rtc(&mut self) {
        // Take the adapter before draining so an outcome cannot advance preflight
        // or submit follow-up requests on the retiring attachment.
        if let Some(mut adapter) = self.rtc_adapter.take()
            && let Ok(events) = adapter.poll()
        {
            for event in events {
                match event {
                    RtcAdapterEvent::Rtc(event) => self.apply_rtc_event(event),
                    RtcAdapterEvent::Rejected(detail) => self.apply_bridge_rejection(&detail),
                    _ => {}
                }
            }
        }
        self.reset_rtc_connection();
    }

    fn apply_bridge_rejection(&mut self, detail: &str) {
        let snapshot = self.rtc_model.snapshot();
        if let Some(request) = snapshot.pending {
            self.apply_rtc_event(RtcEvent::Reply {
                generation: request.generation,
                reply: pipewireao_gui::rtc::RtcReply {
                    accepted: Some(false),
                    id: request.id,
                    session_id: request.session_id,
                    state: snapshot.state,
                    response: Err(pipewireao_gui::rtc::RtcRejection {
                        field: "bridge.before_send".into(),
                        message: detail.to_owned(),
                    }),
                },
            });
        }
    }

    fn reset_rtc_connection(&mut self) {
        self.rtc_auto_attach = false;
        self.cancel_rtc_preflight("RTC connection closed; the edit was not sent");
        self.rtc_adapter = None;
        let selected = self.rtc_selected.take();
        self.rtc_enabled = false;
        self.rtc_proof_valid = false;
        self.rtc_queries.clear();
        self.rtc_refresh = RtcRefresh::default();
        self.rtc_model.disconnect();
        self.event_log
            .observe_rtc(self.rtc_model.snapshot_ref(), None);
        self.rtc_panel.reset_access();
        if let Some(adapter) = &mut self.adapter {
            let _ = adapter.configure(AdapterConfiguration::default());
        }
        self.rtc_graph_controls_panel = RtcGraphControlsPanel::default();
        if let Some(batch) = self.management_state.batch.take() {
            let status = batch.disconnected_status(self.rtc_model.snapshot_ref());
            self.management_state.disconnected_batch_status = Some(match selected {
                Some(selected) => format!(
                    "Session {} ({}). {status}",
                    selected.record.label, selected.record.session_id
                ),
                None => status,
            });
        }
        self.rtc_graph_controls_panel.set_batch_state(
            false,
            self.management_state.disconnected_batch_status.clone(),
        );
        self.rtc_graph_controls_panel
            .set_artifact_controls(RtcCapabilities::BRIDGE.configuration_management);
        self.rtc_graph_controls_panel.set_parameter_bindings(
            self.view_document
                .as_ref()
                .map_or(&[], |document| document.parameters()),
        );
        for view in &mut self.views {
            view.cancel_queued_dm_control_edit();
            view.update_dm_control(self.rtc_model.snapshot_ref());
        }
    }

    fn submit_rtc_command(&mut self, command: RtcCommand) -> bool {
        self.submit_rtc_request(command, false)
    }

    fn submit_rtc_observation(&mut self, command: RtcCommand) -> bool {
        self.submit_rtc_request(command, true)
    }

    fn submit_rtc_request(&mut self, command: RtcCommand, observation: bool) -> bool {
        let request = if observation {
            self.rtc_model.request_observation(command)
        } else {
            self.rtc_model.request(command)
        };
        let request = match request {
            Ok(request) => request,
            Err(error) => {
                self.rtc_diagnostic = Some(error);
                return false;
            }
        };
        let result = self
            .rtc_adapter
            .as_mut()
            .ok_or_else(|| "RTC controls are disconnected".to_owned())
            .and_then(|adapter| adapter.submit(RtcAdapterRequest::Command(request.clone()), None));
        if let Err(detail) = result {
            self.apply_rtc_event(RtcEvent::NotSent {
                generation: request.generation,
                id: request.id,
                detail: detail.clone(),
            });
            self.rtc_diagnostic = Some(detail);
            return false;
        }
        true
    }

    fn queue_rtc_properties(&mut self) {
        if let Some(binding) = &self.session_binding {
            for graph in &binding.graphs {
                let command = RtcCommand::Properties {
                    graph: graph.clone(),
                };
                if !self.rtc_queries.contains(&command) {
                    self.rtc_queries.push_back(command);
                }
            }
        }
    }

    fn poll_rtc(&mut self, context: &egui::Context, now: f64) {
        self.auto_attach_rtc(context);
        let result = self.rtc_adapter.as_mut().map(BrowserRtc::poll);
        let loop_controls = self
            .rtc_adapter
            .as_mut()
            .and_then(BrowserRtc::take_loop_controls);
        match result {
            Some(Err(detail)) => {
                self.reset_rtc_connection();
                self.rtc_diagnostic = Some(detail);
            }
            Some(Ok(responses)) => {
                let closing = matches!(
                    responses.last(),
                    Some(RtcAdapterEvent::Rtc(RtcEvent::ConnectionLost { .. }))
                );
                for response in responses {
                    match response {
                        RtcAdapterEvent::Selected {
                            generation,
                            session,
                        } => {
                            self.rtc_model.connect_generation(generation);
                            self.rtc_selected = Some(session);
                            self.event_log.observe_rtc(
                                self.rtc_model.snapshot_ref(),
                                self.rtc_selected.as_ref(),
                            );
                            self.rtc_enabled = false;
                            self.rtc_diagnostic = None;
                            self.rtc_queries.push_back(RtcCommand::Status);
                        }
                        RtcAdapterEvent::SelectionFailed { entry, .. } => {
                            self.reset_rtc_connection();
                            self.event_log.error("RTC", &entry.detail);
                            self.rtc_diagnostic = Some(entry.detail);
                        }
                        RtcAdapterEvent::Enabled(enabled) => {
                            self.rtc_enabled = enabled;
                            if enabled {
                                if !closing && let Some(action) = self.rtc_after_enable.take() {
                                    self.begin_rtc_preflight(action);
                                }
                            } else {
                                self.cancel_rtc_preflight(
                                    "RTC updates were not enabled; the edit was not sent",
                                );
                                for view in &mut self.views {
                                    view.cancel_queued_dm_control_edit();
                                }
                            }
                        }
                        RtcAdapterEvent::Rejected(detail) => {
                            self.rtc_enabled = false;
                            self.apply_bridge_rejection(&detail);
                            self.cancel_rtc_preflight(&detail);
                            self.rtc_diagnostic = Some(detail);
                        }
                        RtcAdapterEvent::Rtc(RtcEvent::ConnectionLost { generation, detail }) => {
                            let diagnostic = if self.rtc_after_enable.is_some()
                                || self.rtc_after_status.is_some()
                            {
                                format!("{detail}. The edit was not sent.")
                            } else {
                                detail.clone()
                            };
                            self.apply_rtc_event(RtcEvent::ConnectionLost {
                                generation,
                                detail: detail.clone(),
                            });
                            self.cancel_rtc_preflight(&diagnostic);
                            self.reset_rtc_connection();
                            self.rtc_diagnostic = Some(diagnostic);
                        }
                        RtcAdapterEvent::Rtc(event) => {
                            if matches!(&event, RtcEvent::Reply { reply, .. } if reply.response.is_err())
                            {
                                self.rtc_enabled = false;
                            }
                            let previous = self.rtc_model.snapshot().last;
                            self.apply_rtc_event(event);
                            let snapshot = self.rtc_model.snapshot();
                            for command in RtcRefresh::after_update(previous.as_ref(), &snapshot) {
                                if !self.rtc_queries.contains(&command) {
                                    self.rtc_queries.push_back(command);
                                }
                            }
                            if snapshot.last != previous
                                && let Some(RtcLastOutcome::Accepted {
                                    request, result, ..
                                }) = &snapshot.last
                            {
                                match &request.command {
                                    RtcCommand::Status if !closing => {
                                        if let Some(action) = self.rtc_after_status.take() {
                                            self.dispatch_rtc_update(action);
                                        } else if snapshot.graph_refresh_allowed() {
                                            self.queue_rtc_properties();
                                        }
                                    }
                                    command if pipewireao_gui::rtc_bridge::lifecycle(command) => {
                                        self.rtc_queries.clear();
                                        self.rtc_queries.push_back(RtcCommand::Status);
                                        self.rtc_queries.push_back(RtcCommand::Groups);
                                    }
                                    _ => {}
                                }
                                let _ = result;
                            } else if snapshot.last != previous {
                                self.cancel_rtc_preflight(
                                    "RTC status verification failed; the edit was not sent",
                                );
                            }
                        }
                    }
                }
            }
            None => {}
        }
        let proof_valid = self.graph_identity_matches();
        if self.rtc_proof_valid && !proof_valid {
            self.reset_rtc_connection();
            self.rtc_diagnostic = Some(
                "RTC identity or graph verification was lost; Connect again to inspect the session"
                    .into(),
            );
        }
        self.rtc_proof_valid = proof_valid && self.rtc_selected.is_some();
        let declared_graphs = if self.verified_graph_session_matches() {
            self.session_binding
                .as_ref()
                .map_or(&[][..], |binding| binding.graphs.as_slice())
        } else {
            &[]
        };
        let configuration = AdapterConfiguration {
            selected_inspector: self.graph_panel.selected_node(),
            rtc_control_graphs: declared_graphs.to_vec(),
            rtc_controls_enabled: self.verified_graph_session_matches(),
        };
        if let Some(adapter) = &mut self.adapter
            && let Err(error) = adapter.configure(configuration)
        {
            // Invalid metadata interests cannot retain a formerly writable projection.
            let _ = adapter.configure(AdapterConfiguration::default());
            self.rtc_diagnostic = Some(error);
        }
        let snapshot = self.rtc_model.snapshot();
        self.rtc_panel
            .set_lifecycle_controls(self.rtc_full_profile && self.rtc_controls_available);
        self.rtc_panel.update(&snapshot);
        self.rtc_panel.update_correction_loops(
            self.session_binding
                .as_ref()
                .map_or(&[], |binding| binding.correction_loops.as_slice()),
            self.verified_graph_session_matches(),
            self.rtc_after_enable.is_some() || self.rtc_after_status.is_some(),
        );
        if self.rtc_full_profile
            && self.rtc_selected.is_some()
            && let Some(controls) = loop_controls
        {
            self.rtc_panel.set_remote_loop_controls(Some(controls));
        }
        self.rtc_graph_controls_panel.update_advertised_controls(
            self.client_model.snapshot(),
            &snapshot,
            self.session_binding
                .as_ref()
                .map_or(&[], |binding| binding.graphs.as_slice()),
            self.verified_graph_session_matches(),
        );
        self.rtc_graph_controls_panel.set_submission_busy(
            self.rtc_after_enable.is_some() || self.rtc_after_status.is_some(),
        );
        let snapshot = self.rtc_model.snapshot();
        if !snapshot.connected && self.rtc_selected.is_some() {
            self.reset_rtc_connection();
        }
        self.advance_update_batch();
        if self.management_state.batch.is_none()
            && self.rtc_after_enable.is_none()
            && self.rtc_after_status.is_none()
            && self
                .rtc_adapter
                .as_ref()
                .is_some_and(|adapter| !adapter.busy())
            && let Some(action) = self.rtc_panel.take_action(&snapshot)
        {
            self.process_rtc_actions(vec![action]);
        }
        let snapshot = self.rtc_model.snapshot();
        if self.management_state.batch.is_none()
            && self.rtc_after_enable.is_none()
            && self.rtc_after_status.is_none()
            && self
                .rtc_adapter
                .as_ref()
                .is_some_and(|adapter| !adapter.busy())
            && let Some(command) = self
                .rtc_panel
                .take_refresh(&snapshot)
                .or_else(|| self.rtc_graph_controls_panel.take_reload_values(&snapshot))
        {
            self.submit_rtc_command(command);
        }
        let snapshot = self.rtc_model.snapshot();
        if snapshot.connected
            && self.management_state.batch.is_none()
            && !self.rtc_graph_controls_panel.has_completed_scalar_edit()
            && snapshot.pending.is_none()
            && self
                .rtc_adapter
                .as_ref()
                .is_some_and(|adapter| !adapter.busy())
            && let Some(command) = self.rtc_queries.pop_front()
        {
            self.submit_rtc_observation(command);
        }
        let snapshot = self.rtc_model.snapshot();
        if let Some(command) = self.rtc_refresh.next_command(
            &snapshot,
            self.session_binding
                .as_ref()
                .map_or(&[], |binding| binding.graphs.as_slice()),
            now,
            self.rtc_queries.is_empty()
                && self.management_state.batch.is_none()
                && !self.rtc_graph_controls_panel.has_completed_scalar_edit()
                && self.rtc_after_enable.is_none()
                && self.rtc_after_status.is_none()
                && self
                    .rtc_adapter
                    .as_ref()
                    .is_some_and(|adapter| !adapter.busy())
                && !egui::Popup::is_any_open(context)
                && !context.input(|input| input.pointer.any_down() || input.pointer.any_released())
                && !context.text_edit_focused()
                && !context.egui_is_using_pointer(),
        ) {
            self.submit_rtc_observation(command);
        }
    }

    fn process_rtc_actions(&mut self, actions: Vec<pipewireao_gui::view_panel::RtcPanelAction>) {
        use pipewireao_gui::view_panel::RtcPanelAction;
        for action in actions {
            match action {
                RtcPanelAction::Disconnect => self.disconnect_rtc(),
                action @ (RtcPanelAction::ChooseArtifact(_) | RtcPanelAction::ReadArtifact(_)
                    | RtcPanelAction::RefreshCatalog(_)
                    | RtcPanelAction::LoadCatalogArtifact(_,_) | RtcPanelAction::ClearArtifact)
                    if self.rtc_full_profile => self.management_action(action),
                RtcPanelAction::SubmitUpdates { ref artifacts, .. } if self.rtc_full_profile && !artifacts.is_empty() => self.admit_rtc_update(action),
                RtcPanelAction::Command(_) if self.rtc_after_enable.is_some() => {
                    self.rtc_diagnostic = Some("An RTC edit is awaiting session verification".into());
                }
                action @ RtcPanelAction::RemoteLoop { .. } if self.rtc_full_profile => self.admit_rtc_update(action),
                RtcPanelAction::Command(command) if self.rtc_full_profile && pipewireao_gui::rtc_bridge::lifecycle(&command) => self.admit_rtc_update(RtcPanelAction::Command(command)),
                RtcPanelAction::Command(command) if !command.is_mutation() => { self.submit_rtc_command(command); }
                RtcPanelAction::Command(RtcCommand::PropertiesSet { .. })
                | RtcPanelAction::ApplyDmOffset { .. } => self.admit_rtc_update(action),
                RtcPanelAction::SubmitUpdates { properties: Some(RtcCommand::PropertiesSet { .. }), ref artifacts }
                    if artifacts.is_empty() => self.admit_rtc_update(action),
                _ => self.rtc_diagnostic = Some("This browser capability supports declared scalar controls and DM engineering offsets only".into()),
            }
        }
        self.rtc_graph_controls_panel.set_submission_busy(
            self.rtc_after_enable.is_some() || self.rtc_after_status.is_some(),
        );
    }

    fn admit_rtc_update(&mut self, action: pipewireao_gui::view_panel::RtcPanelAction) {
        if self.management_state.batch.is_some() {
            self.rtc_diagnostic = Some("Wait for the active transaction to finish".into());
            return;
        }

        if !self.verified_graph_session_matches()
            || self.rtc_after_enable.is_some()
            || self.rtc_after_status.is_some()
            || self.rtc_model.snapshot().pending.is_some()
            || self.rtc_adapter.as_ref().is_none_or(BrowserRtc::busy)
        {
            let detail = "RTC edits require a verified, idle session";
            self.reject_rtc_update(action, detail);
            self.rtc_diagnostic = Some(detail.into());
            return;
        }
        if !self.rtc_dm_update_is_current(&action) {
            let detail = "Offset edit expired or lost its verified binding. Inspect the current offset before editing again.";
            self.reject_rtc_update(action, detail);
            self.rtc_diagnostic = Some(detail.into());
            return;
        }
        self.rtc_scalar_binding = self.scalar_binding_for(&action);
        if !self.rtc_scalar_binding_matches(&action) {
            let detail = "Graph control metadata is unavailable; the edit was not sent";
            self.reject_rtc_update(action, detail);
            self.rtc_diagnostic = Some(detail.into());
            return;
        }
        self.rtc_queries.clear();
        if self.rtc_enabled {
            self.begin_rtc_preflight(action);
        } else {
            // Only this deliberate mutation intent opts in. Attachment, reads
            // and draft staging never enable the bridge or submit an edit.
            self.rtc_after_enable = Some(action);
            let result = self
                .rtc_adapter
                .as_mut()
                .ok_or_else(|| "RTC controls are disconnected".to_owned())
                .and_then(|adapter| adapter.submit(RtcAdapterRequest::Enable(true), None));
            if let Err(detail) = result {
                self.cancel_rtc_preflight(&detail);
                self.rtc_diagnostic = Some(detail);
            }
        }
    }

    fn begin_rtc_preflight(&mut self, action: pipewireao_gui::view_panel::RtcPanelAction) {
        if !self.rtc_dm_update_is_current(&action) {
            let detail = "Offset edit expired or lost its verified binding. Inspect the current offset before editing again.";
            self.reject_rtc_update(action, detail);
            self.rtc_diagnostic = Some(detail.into());
            return;
        }
        self.rtc_after_status = Some(action);
        if !self.rtc_enabled
            || !self.graph_session_matches()
            || !self
                .rtc_after_status
                .as_ref()
                .is_some_and(|action| self.rtc_scalar_binding_matches(action))
            || !self.submit_rtc_command(RtcCommand::Status)
        {
            self.cancel_rtc_preflight(
                "RTC status verification could not start; the edit was not sent",
            );
        }
    }

    fn cancel_rtc_preflight(&mut self, detail: &str) {
        self.rtc_scalar_binding = None;
        for action in [self.rtc_after_enable.take(), self.rtc_after_status.take()]
            .into_iter()
            .flatten()
        {
            self.reject_rtc_update(action, detail);
        }
    }

    fn reject_rtc_update(
        &mut self,
        action: pipewireao_gui::view_panel::RtcPanelAction,
        detail: &str,
    ) {
        if let pipewireao_gui::view_panel::RtcPanelAction::ApplyDmOffset { view_id, .. } = action
            && let Some(view) = self.views.iter_mut().find(|view| view.id() == view_id)
        {
            view.set_dm_control_error(detail.into());
        }
    }

    fn dispatch_rtc_update(&mut self, action: pipewireao_gui::view_panel::RtcPanelAction) {
        use pipewireao_gui::view_panel::RtcPanelAction;
        let scalar_binding_matches = self.rtc_scalar_binding_matches(&action);
        self.rtc_scalar_binding = None;
        if !scalar_binding_matches {
            let detail = "Graph control identity or metadata changed; the edit was not sent";
            self.reject_rtc_update(action, detail);
            self.rtc_diagnostic = Some(detail.into());
            return;
        }
        if !self.rtc_enabled || !self.graph_session_matches() {
            self.reject_rtc_update(
                action,
                "RTC session verification changed; the edit was not sent",
            );
            return;
        }
        if matches!(&action, RtcPanelAction::ApplyDmOffset { .. }) {
            let snapshot = self.rtc_model.snapshot();
            for view in &mut self.views {
                view.update_dm_control(&snapshot);
            }
            if !self.rtc_dm_update_is_current(&action) {
                self.reject_rtc_update(action, "Offset edit expired or lost its verified binding. Inspect the current offset before editing again.");
                return;
            }
        }
        match action {
            RtcPanelAction::RemoteLoop { loop_id, choice, generation, session_id } if self.rtc_full_profile => {
                let snapshot = self.rtc_model.snapshot();
                if snapshot.generation != generation || snapshot.session_id.as_deref() != Some(&session_id) { self.rtc_diagnostic = Some("Session changed; select the loop action again".into()); return; }
                match self.rtc_model.request(choice.command) {
                    Ok(request) => {
                        if let Err(detail) = self.rtc_adapter.as_mut().ok_or_else(|| "RTC controls disconnected".to_owned()).and_then(|adapter| adapter.submit_loop(request.clone(), loop_id, choice.intent, choice.graph_serial.ok_or_else(|| "Loop graph identity is unavailable".to_owned())?)) {
                            self.apply_rtc_event(RtcEvent::NotSent { generation, id: request.id, detail: detail.clone() });
                            self.rtc_diagnostic = Some(detail);
                        }
                    }
                    Err(detail) => self.rtc_diagnostic = Some(detail),
                }
            }
            RtcPanelAction::Command(command) if self.rtc_full_profile && pipewireao_gui::rtc_bridge::lifecycle(&command) => { self.submit_rtc_command(command); }
            RtcPanelAction::Command(command @ RtcCommand::PropertiesSet { .. }) => { self.submit_rtc_command(command); }
            RtcPanelAction::SubmitUpdates { properties, artifacts } if self.rtc_full_profile && !artifacts.is_empty() => self.start_update_batch(properties, artifacts),
            RtcPanelAction::SubmitUpdates { properties: Some(command @ RtcCommand::PropertiesSet { .. }), artifacts } if artifacts.is_empty() => {
                if self.submit_rtc_command(command) { self.rtc_graph_controls_panel.transaction_submitted(); }
            }
            RtcPanelAction::ApplyDmOffset { source, view_id, binding, values, generation, .. } => {
                let command = RtcCommand::Parameter { graph: binding.graph, parameter: binding.parameter, element_type: "F32_LE".into(), dimensions: binding.shape, schema: binding.schema, path: String::new() };
                match self.rtc_model.request(command) {
                    Ok(request) => {
                        let issued = values.clone();
                        let settings = if self.shape_settings {
                            self.views.iter().find(|view| view.id() == view_id)
                                .and_then(|view| view.dm_control_state()?.issued_settings())
                        } else {
                            None
                        };
                        let result = self.rtc_adapter.as_mut().ok_or_else(|| "RTC controls disconnected".to_owned())
                            .and_then(|adapter| adapter.submit(RtcAdapterRequest::DmOffset { request: request.clone(), view_id: view_id.clone(), source, values, settings }, None));
                        match result {
                            Ok(()) => {
                                self.rtc_dm_issued = Some((view_id.clone(), issued));
                                if let Some(view) = self.views.iter_mut().find(|view| view.id() == view_id) { view.set_dm_control_request(request); }
                            },
                            Err(detail) => {
                                self.apply_rtc_event(RtcEvent::NotSent { generation, id: request.id, detail: detail.clone() });
                                if let Some(view) = self.views.iter_mut().find(|view| view.id() == view_id) { view.set_dm_control_error(detail); }
                            }
                        }
                    }
                    Err(error) => self.rtc_diagnostic = Some(error),
                }
            }
            _ => self.rtc_diagnostic = Some("Artifact uploads and lifecycle commands are unavailable in this browser capability".into()),
        }
    }

    fn rtc_dm_update_is_current(
        &self,
        action: &pipewireao_gui::view_panel::RtcPanelAction,
    ) -> bool {
        let pipewireao_gui::view_panel::RtcPanelAction::ApplyDmOffset {
            source,
            view_id,
            binding,
            values,
            generation,
            session_id,
        } = action
        else {
            return true;
        };
        let snapshot = self.rtc_model.snapshot();
        self.native_shape_session_matches()
            && snapshot.generation == *generation
            && snapshot.session_id.as_ref() == Some(session_id)
            && self
                .views
                .iter()
                .find(|view| view.id() == view_id)
                .is_some_and(|view| {
                    view.dm_control_source() == Some(*source)
                        && view.dm_control_state().is_some_and(|control| {
                            // Status replies can arrive before the next frame expires the edit.
                            control.can_submit_values(
                                values,
                                &snapshot,
                                true,
                                eframe::web::now_sec(),
                            )
                        })
                        && view
                            .dm_shape_control_binding()
                            .is_some_and(|control| &control.parameter == binding)
                })
    }

    fn scalar_binding_for(
        &self,
        action: &pipewireao_gui::view_panel::RtcPanelAction,
    ) -> Option<(pipewireao_gui::client::NodeIdentity, u64)> {
        use pipewireao_gui::view_panel::RtcPanelAction;
        let (RtcPanelAction::Command(RtcCommand::PropertiesSet { graph, .. })
        | RtcPanelAction::SubmitUpdates {
            properties: Some(RtcCommand::PropertiesSet { graph, .. }),
            ..
        }) = action
        else {
            return None;
        };
        if !self.session_binding.as_ref()?.graphs.contains(graph) {
            return None;
        }
        let snapshot = self.client_model.snapshot();
        let mut nodes = snapshot.nodes.iter().filter(|node| &node.name == graph);
        let source = nodes.next()?.identity?;
        if nodes.next().is_some()
            || source.object_serial.is_none()
            || source.connection_generation != ConnectionGeneration(self.generation)
        {
            return None;
        }
        let controls = snapshot.controls_for(source)?;
        Some((source, controls.prop_info_revision))
    }

    fn rtc_scalar_binding_matches(
        &self,
        action: &pipewireao_gui::view_panel::RtcPanelAction,
    ) -> bool {
        use pipewireao_gui::view_panel::RtcPanelAction;
        match action {
            RtcPanelAction::Command(RtcCommand::PropertiesSet { .. })
            | RtcPanelAction::SubmitUpdates {
                properties: Some(RtcCommand::PropertiesSet { .. }),
                ..
            } => {
                self.rtc_scalar_binding.is_some()
                    && self.rtc_scalar_binding == self.scalar_binding_for(action)
            }
            _ => self.rtc_scalar_binding.is_none(),
        }
    }

    #[cfg(feature = "review")]
    fn rtc_evidence(&self) -> serde_json::Value {
        let snapshot = self.rtc_model.snapshot();
        serde_json::json!({
            "connected": snapshot.connected,
            "generation": snapshot.generation,
            "selected_uuid": self.rtc_selected.as_ref().map(|selected| &selected.record.session_id),
            "fresh_status": snapshot.fresh_status,
            "state": snapshot.state.map(|state|format!("{state:?}")),
            "enabled": self.rtc_enabled,
            "enable_pending": self.rtc_after_enable.is_some(),
            "preflight_pending": self.rtc_after_status.is_some(),
            "graph_session_matches": self.verified_graph_session_matches(),
            "pending": snapshot.pending.as_ref().map(|request| &request.id),
            "pending_observation": snapshot.pending_observation,
            "history": snapshot.history.iter().map(|outcome|format!("{outcome:?}")).collect::<Vec<_>>(),
            "retired_outcomes": snapshot.retired_outcomes,
            "last_outcome": snapshot.last.as_ref().map(|outcome| format!("{outcome:?}")),
            "properties": snapshot.properties.iter().map(|(graph, values)| serde_json::json!({"graph":graph,"values":values.iter().map(|(name,value)|(name,value.value_text())).collect::<BTreeMap<_,_>>()})).collect::<Vec<_>>(),
            "property_generations": snapshot.property_generations.iter().map(|((graph,node),generation)|serde_json::json!({"graph":graph,"node":node,"requested":generation.requested,"active":generation.active})).collect::<Vec<_>>(),
            "parameter_generations": snapshot.parameter_generations.iter().map(|((graph,node),generation)|serde_json::json!({"graph":graph,"node":node,"requested":generation.requested,"active":generation.active})).collect::<Vec<_>>(),
            "dm_controls": self.views.iter().filter_map(|view|view.dm_control_state().map(|control|serde_json::json!({"view":view.id(),"draft":control.draft(),"coefficients":control.coefficients(),"queued":control.has_queued_edit(),"observed":control.observed(),"awaiting_observation":control.awaiting_observation(),"acknowledged":control.observed_acknowledged(),"error":control.error()}))).collect::<Vec<_>>(),
            "dm_issued": self.rtc_dm_issued.as_ref().map(|(view,values)|serde_json::json!({"view":view,"values":values})),
            "diagnostic": self.rtc_diagnostic,
        })
    }

    fn show_dock_area(&mut self, ui: &mut egui::Ui) {
        if let Some(doc) = &self.view_document {
            self.graph_panel.set_colormaps(doc.colormaps());
        }
        let mut intents = Vec::new();
        let mut rtc_actions = Vec::new();
        let session_matches = self.native_shape_session_matches();
        let graph_session_matches = self.verified_graph_session_matches();
        let rtc_snapshot = self.rtc_model.snapshot();
        let displayed = workspace::show_dock(
            ui,
            self.tiles_workspace.as_mut().expect("tiles workspace"),
            &mut self.navigation,
            &mut self.settings_popup,
            panel_routing::PanelRenderer {
                event_log: &self.event_log,
                fits_inspection: &mut self.fits_inspection,
                inspection_actions: &mut self.inspection_actions,
                graph_panel: &mut self.graph_panel,
                views: &mut self.views,
                snapshot: self.client_model.snapshot(),
                intents: &mut intents,
                show_source_control_tooltips: self.show_source_control_tooltips,
                direct_engineering_access: self.direct_engineering_access,
                panel_preview: self.panel_preview,
                rtc_panel: &mut self.rtc_panel,
                rtc_graph_controls_panel: &mut self.rtc_graph_controls_panel,
                rtc_snapshot: &rtc_snapshot,
                session_matches,
                graph_session_matches,
                rtc_graphs: self
                    .session_binding
                    .as_ref()
                    .map_or(&[], |binding| binding.graphs.as_slice()),
                rtc_actions: &mut rtc_actions,
            },
        );
        // Browser observation release precedes RTC dispatch.
        if let Some(tiles) = &self.tiles_workspace {
            workspace::release_undisplayed_observations(
                |tab| tiles.admits(tab),
                &displayed,
                self.client_model.snapshot(),
                &mut self.views,
                &mut intents,
            );
        }
        if self.rtc_full_profile
            && let Some(port) = self.graph_panel.take_port_observation()
        {
            let colormaps = self
                .view_document
                .as_ref()
                .map(|document| document.colormaps().clone())
                .unwrap_or_default();
            self.open_port_observation(port, colormaps);
        }
        self.process_intents(intents);
        self.discard_hidden_shape_edits(&mut rtc_actions);
        self.process_rtc_actions(rtc_actions);
    }
}
impl eframe::App for PipeWireAoApp {
    fn raw_input_hook(&mut self, ctx: &egui::Context, input: &mut egui::RawInput) {
        if let Some(accessibility) = &self.accessibility {
            accessibility.input(ctx, input);
        }
    }

    fn output_hook(&mut self, ctx: &egui::Context, output: &mut egui::FullOutput) {
        if let Some(accessibility) = &mut self.accessibility {
            accessibility.output(ctx, output);
        }
    }

    fn as_any_mut(&mut self) -> Option<&mut dyn std::any::Any> {
        Some(self)
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        if let Err(error) = persistence::save(self, &self.persistence_context.clone(), storage) {
            self.diagnostic = Some(error);
        }
    }
    fn persist_egui_memory(&self) -> bool {
        false
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        self.poll(ui.ctx());
        if !self.page_visible {
            self.release_background_observations();
            return;
        }
        self.graph_panel.set_engineering_access(
            (!self.panel_preview
                && self.adapter.as_ref().is_some_and(|adapter| {
                    let capabilities = adapter.capabilities();
                    capabilities.generic_property_writes || capabilities.source_commands
                }))
            .then_some(self.engineering_requested),
        );
        egui::CentralPanel::default().show(ui, |ui| {
            self.fits_inspection
                .set_open_unavailable(self.management_state.fits_available().err());
            self.show_workstation_menu(ui);
            self.show_connection_dialog(ui.ctx());
            self.update_event_log();
            self.show_connection_status(ui);
            if !self.view_config.required_companions().is_empty() {
                ui.horizontal_wrapped(|ui| {
                    ui.label(format!(
                        "Colormaps: {}",
                        self.view_config.required_companions().join(", ")
                    ));
                    if ui
                        .add_enabled(
                            !self.view_config.busy(),
                            egui::Button::new("Choose colormap files…"),
                        )
                        .clicked()
                        && let Err(error) = self.view_config.choose_companions(ui.ctx())
                    {
                        self.diagnostic = Some(error);
                    }
                    if ui.button("Cancel").clicked() {
                        self.view_config.cancel();
                    }
                });
            }
            ui.separator();
            if !self.workspace_layout.is_open() {
                self.navigation.reconcile(&self.navigation_groups());
            }
            let mut workspace_layout = std::mem::take(&mut self.workspace_layout);
            workspace_layout.show_shelf(
                ui,
                egui::vec2(1100.0, 650.0),
                ShelfOptions {
                    id: ui.scope_id().with("workspace-areas"),
                    content_id: Some(ui.scope_id()),
                    shelf_content_id: Some(
                        ui.scope_id()
                            .with(egui::Id::unique("workspace-navigation"))
                            .with("child"),
                    ),
                    name: "workspace",
                    side: ShelfSide::Leading,
                    orientation: ShelfOrientation::Vertical,
                    extent_range: 160.0..=360.0,
                    minimum_content_extent: 200.0,
                },
                |area, ui| match area {
                    ShelfArea::Shelf => self.show_panel_navigation(ui),
                    ShelfArea::Content => self.show_dock_with_settings(ui),
                },
            );
            self.workspace_layout = workspace_layout;
            self.show_arrange_layout(ui.ctx());
            self.show_panel_settings_popup(ui.ctx());
            if let Some(tiles) = &mut self.tiles_workspace {
                tiles.finish_frame();
            }
            self.rtc_graph_controls_panel
                .finish_frame(ui.ctx().cumulative_frame_nr());
        });
        self.save_if_requested(ui.ctx(), frame.storage_mut());
        export::process(ui.ctx(), self.client_model.snapshot());
        self.schedule_poll(ui.ctx());
        // Read-only paint evidence compiled only for browser acceptance: coordinates are actual rendered glyph
        // bounds. Playwright still uses real pointer/keyboard events on the canvas.
        // No test hook changes panel state or substitutes for rendered output.
        #[cfg(feature = "review")]
        {
            let trace_points = ui.ctx().graphics(|graphics| {
                let mut copy = graphics.clone();
                copy.drain(&[], &Default::default())
                    .into_iter()
                    .map(|entry| rendered_trace_points(&entry.shape))
                    .max()
                    .unwrap_or(0)
            });
            let texts = ui.ctx().graphics(|graphics| {
                let mut copy = graphics.clone();
                copy.drain(&[], &Default::default())
                    .into_iter()
                    .filter_map(|entry| {
                        if let egui::epaint::Shape::Text(text) = entry.shape {
                            let rect = text.galley.rect.translate(text.pos.to_vec2());
                            entry.clip_rect.intersects(rect).then(|| serde_json::json!({
                        "text": text.galley.job.text, "x": rect.center().x, "y": rect.center().y,
                        "left": rect.left(), "right": rect.right(),
                        "top": rect.top(), "bottom": rect.bottom(),
                        "clip_left": entry.clip_rect.left(), "clip_right": entry.clip_rect.right(),
                        "clip_top": entry.clip_rect.top(), "clip_bottom": entry.clip_rect.bottom(),
                    }))
                        } else {
                            None
                        }
                    })
                    .take(2000)
                    .collect::<Vec<_>>()
            });
            let document = web_sys::window().unwrap().document().unwrap();
            if let Some(evidence) = document.get_element_by_id("paint-evidence") {
                evidence.set_text_content(Some(&serde_json::to_string(&texts).unwrap()));
            }
            let simulators = self.views.iter_mut().filter_map(|view| {
                let id = view.id().to_owned();
                view.simulator_settings_mut().map(|settings| serde_json::json!({"view":id,"status":settings.status,"job":settings.job}))
            }).collect::<Vec<_>>();
            let snapshot = self.client_model.snapshot();
            let frames = snapshot.nodes.iter().filter_map(|node| {
            let source = node.identity?;
            snapshot.ndarray_frame(source).map(|frame| serde_json::json!({"node":node.name,"revision":frame.sample_revision,"shape":[frame.rows,frame.columns],"rank":frame.native_rank,"sequence":frame.header.map(|h|h.sequence)}))
        }).collect::<Vec<_>>();
            let mut selected_frames = Vec::new();
            for node in &snapshot.nodes {
                let Some(source) = node.identity else {
                    continue;
                };
                use pipewireao_gui::{
                    client::NdArraySelection,
                    operator_view::{OpticalClassification as O, TriggerState as T},
                };
                for optical in [None, Some(O::Fringed), Some(O::Unfringed)] {
                    for trigger in [None, Some(T::Low), Some(T::High)] {
                        let selection = NdArraySelection {
                            optical_classification: optical,
                            trigger_state: trigger,
                        };
                        if selection.is_raw() {
                            continue;
                        }
                        if let Some(frame) = snapshot.ndarray_frame_selected(source, selection) {
                            selected_frames.push(serde_json::json!({"node":node.name,"selection":selection,"sequence":frame.header.map(|header|header.sequence),"first_bytes":frame.bytes.iter().take(4).copied().collect::<Vec<_>>()}));
                        }
                    }
                }
            }
            if let Some(evidence) = document.get_element_by_id("client-evidence") {
                evidence.set_text_content(Some(&serde_json::json!({"generation":snapshot.connection_generation.map(|g|g.0),"status":format!("{:?}",snapshot.connection_status),"nodes":snapshot.nodes.len(),"frames":frames,"selected_frames":selected_frames,"views":self.views.iter().map(|v|serde_json::json!({"id":v.id(),"status":v.status(snapshot)})).collect::<Vec<_>>(),"controls":snapshot.controls.len(),"control_sources":snapshot.controls.iter().map(|(source,c)|serde_json::json!({"node":snapshot.nodes.iter().find(|n|n.identity==Some(*source)).map(|n|&n.name),"properties":c.properties.len(),"writable":c.properties.iter().filter(|p|p.info.writable).count()})).collect::<Vec<_>>(),"properties":snapshot.controls.values().map(|c|c.properties.len()).sum::<usize>(),"writable_properties":snapshot.controls.values().flat_map(|c|&c.properties).filter(|p|p.info.writable).count(),"observed_properties":snapshot.controls.values().flat_map(|c|&c.properties).filter(|p|matches!(p.observed,pipewireao_gui::client::ObservedPropertyValue::Value(_))).count(),"instrument_verified":self.instrument_state.as_ref().is_some_and(Result::is_ok),"instrument_error":self.instrument_state.as_ref().and_then(|state|state.as_ref().err()),"groups":self.views.iter().filter_map(|view|snapshot.ndarray_observation_group(view.id()).map(|group|serde_json::json!({"view":view.id(),"headers":group.frames.iter().map(|frame|frame.header.map(|header|(header.sequence,header.timestamp_nanoseconds))).collect::<Vec<_>>()}))).collect::<Vec<_>>(),"observations":snapshot.observations.iter().map(|value|serde_json::json!({"view":value.id.view_id,"binding":value.id.binding.label(),"state":format!("{:?}",value.state)})).collect::<Vec<_>>(),"diagnostic":snapshot.diagnostic,"configuration_ready":self.configuration_ready,"rendered_trace_points":trace_points,"text_edit_focused":ui.ctx().text_edit_focused(),"rtc":self.rtc_evidence(),"backend":self.management_state.evidence(),"simulators":simulators,"full_profile":self.rtc_full_profile,"engineering_requested":self.engineering_requested,"direct_engineering_access":self.direct_engineering_access}).to_string()));
            }
        }
    }
}

#[cfg(feature = "review")]
fn rendered_trace_points(shape: &egui::Shape) -> usize {
    match shape {
        egui::Shape::Vec(shapes) => shapes.iter().map(rendered_trace_points).max().unwrap_or(0),
        egui::Shape::Path(path) if !path.closed => path.points.len(),
        _ => 0,
    }
}

async fn load_config(
    resources: &Resources,
    token: &str,
    attachment: Option<&str>,
) -> Result<(Option<OperatorViewDocument>, BridgeCapabilities), String> {
    let capabilities = match resources
        .get("/backend-capabilities", token, 16 * 1024, attachment)
        .await?
    {
        Some(text) => {
            let values: serde_json::Value =
                serde_json::from_str(&text).map_err(|error| error.to_string())?;
            let read = |name: &str| values.get(name).and_then(serde_json::Value::as_bool);
            let full = read("full_observation")
                .or_else(|| read("native_parity"))
                .ok_or("Backend omitted its observation capabilities")?;
            BridgeCapabilities {
                full_observation: full,
                shape_settings: read("shape_settings_v1").unwrap_or(false),
                rtc_controls: read("rtc_controls").unwrap_or(true),
                engineering_controls: read("engineering_controls").unwrap_or(full),
            }
        }
        None => BridgeCapabilities {
            rtc_controls: true,
            ..Default::default()
        },
    };
    let Some(text) = resources
        .get("/view-config.yaml", token, 1024 * 1024, attachment)
        .await?
    else {
        return Ok((None, capabilities));
    };
    let candidate: OperatorViewDocument =
        serde_yaml_ng::from_str(&text).map_err(|error| error.to_string())?;
    if candidate.colormap_files().len() > 16 {
        return Err("Too many palette resources".into());
    }
    let mut catalogs = Vec::new();
    for index in 0..candidate.colormap_files().len() {
        catalogs.push(
            resources
                .get(
                    &format!("/view-colormap/{index}.yaml"),
                    token,
                    1024 * 1024,
                    attachment,
                )
                .await?
                .ok_or("Declared palette resource is unavailable")?,
        );
    }
    parse_and_validate_with_colormaps(&text, &catalogs, ConfigLimits::DEFAULT)
        .map(|document| (Some(document), capabilities))
        .map_err(|error| error.to_string())
}

impl PipeWireAoApp {
    fn poll_instrument(&mut self, context: &egui::Context, now: f64) {
        if let Some(result) = self
            .pending_instrument
            .as_ref()
            .and_then(ResourceLoad::take_result)
        {
            self.pending_instrument = None;
            match result {
                Ok(next) => {
                    if self.instrument.as_ref() != Some(&next) {
                        self.instrument = Some(next);
                        self.instrument_check = None;
                    }
                }
                Err(error) => {
                    self.instrument = None;
                    self.instrument_check = None;
                    self.diagnostic = Some(error);
                }
            }
        }
        if self.adapter.is_none()
            || !self.configuration_ready
            || !self
                .view_document
                .as_ref()
                .is_some_and(OperatorViewDocument::requires_instrument)
            || self.pending_instrument.is_some()
        {
            return;
        }
        if now < self.next_instrument_fetch {
            context
                .request_repaint_after(Duration::from_secs_f64(self.next_instrument_fetch - now));
            return;
        }
        self.next_instrument_fetch = now + 1.0;
        let token = self.token.clone();
        let attachment = self.attachment.clone();
        match ResourceLoad::start(
            "Browser instrument metadata load",
            context,
            |resources| async move {
                let text = resources
                    .get(
                        "/instrument-definition",
                        &token,
                        2 * 1024 * 1024,
                        attachment.as_deref(),
                    )
                    .await?
                    .ok_or("Instrument metadata endpoint is unavailable")?;
                serde_json::from_str(&text).map_err(|error| error.to_string())
            },
        ) {
            Ok(load) => self.pending_instrument = Some(load),
            Err(error) => {
                self.diagnostic = Some(error);
                context.request_repaint_after(Duration::from_secs(1));
            }
        }
    }

    fn reconcile_instrument_views(&mut self) {
        let Some(document) = &self.view_document else {
            return;
        };
        if !document.requires_instrument() {
            return;
        }
        let check = (
            self.instrument.as_ref().map_or(0, |value| value.generation),
            self.instrument_graph
                .as_ref()
                .map_or(0, |(revision, _)| *revision),
        );
        if self.instrument_check == Some(check) {
            return;
        }
        self.instrument_check = Some(check);
        let resolved = (|| {
            let instrument = self
                .instrument
                .as_ref()
                .ok_or("Waiting for verified native instrument metadata")?;
            let (_, graph) = self
                .instrument_graph
                .as_ref()
                .ok_or("The primary graph is disconnected")?;
            let label = document
                .session()
                .ok_or("Instrument views require a configured native session label")?
                .label
                .as_str();
            let definition =
                instrument.definition(graph, ConnectionGeneration(self.generation), label)?;
            document.resolve_instrument(&definition, ConfigLimits::DEFAULT)
        })();
        let state = resolved
            .as_ref()
            .map(|_| {
                (
                    check.0,
                    self.instrument
                        .as_ref()
                        .and_then(|value| value.sha256.clone())
                        .unwrap_or_default(),
                )
            })
            .map_err(Clone::clone);
        if self.instrument_state.as_ref() == Some(&state) {
            return;
        }
        self.instrument_state = Some(state);
        let (next, error) = match resolved {
            Ok(next) => (next, None),
            Err(error) => (document.clone(), Some(error)),
        };
        let ids = self
            .views
            .iter()
            .filter(|view| view.requires_instrument())
            .map(|view| view.id().to_owned())
            .collect::<Vec<_>>();
        let intents = self
            .client_model
            .snapshot()
            .observations
            .iter()
            .filter(|value| ids.contains(&value.id.view_id))
            .map(|value| ClientIntent::StopObservation {
                observation: value.id.clone(),
                kind: value.kind,
            })
            .collect();
        self.process_intents(intents);
        self.rtc_graph_controls_panel
            .set_parameter_bindings(next.parameters());
        for mut view in ViewPanel::from_document(&next) {
            if !view.requires_instrument() {
                continue;
            }
            view.set_instrument_error(error.clone());
            if let Some(current) = self
                .views
                .iter_mut()
                .find(|current| current.id() == view.id())
            {
                view.restore_from(current);
                *current = view;
            }
        }
    }
}

#[wasm_bindgen(start)]
pub fn start() {
    wasm_bindgen_futures::spawn_local(async {
        let document = web_sys::window().unwrap().document().unwrap();
        #[cfg(feature = "review")]
        for id in ["paint-evidence", "client-evidence"] {
            let evidence = document.create_element("script").unwrap();
            evidence.set_id(id);
            evidence.set_attribute("type", "application/json").unwrap();
            document.body().unwrap().append_child(&evidence).unwrap();
        }
        let canvas = document
            .get_element_by_id("gui")
            .unwrap()
            .dyn_into()
            .unwrap();
        let runner = eframe::WebRunner::new();
        runner
            .start(
                canvas,
                eframe::WebOptions::default(),
                Box::new({
                    let document = document.clone();
                    move |cc| {
                        cc.egui_ctx.set_theme(egui::ThemePreference::Dark);
                        pipewireao_gui::export::set_available(&cc.egui_ctx);
                        let clipboard_available = web_sys::window().is_some_and(|window| {
                            window.is_secure_context()
                                && js_sys::Reflect::get(
                                    window.navigator().as_ref(),
                                    &"clipboard".into(),
                                )
                                .is_ok_and(|value| !value.is_null() && !value.is_undefined())
                        });
                        pipewireao_gui::clipboard::set_available(&cc.egui_ctx, clipboard_available);
                        let mut app = PipeWireAoApp::new();
                        app.accessibility = Some(
                            accessibility::Accessibility::new(&cc.egui_ctx, &document).map_err(
                                |error| format!("Browser accessibility initialization: {error:?}"),
                            )?,
                        );
                        app.persistence_context = cc.egui_ctx.clone();
                        app.pending_workspace = Some(persistence::read(cc.storage, &cc.egui_ctx));
                        Ok(Box::new(app))
                    }
                }),
            )
            .await
            .expect("browser renderer");
        visibility::install(&runner, &document).expect("browser visibility listener");
    });
}

fn main() {}
