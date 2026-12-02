//! Detachable engineering GUI for PipeWireAO graphs.

#[cfg(test)]
use pipewireao_gui::schemas;

use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

#[cfg(test)]
#[path = "../crates/client/src/test_ui.rs"]
mod test_ui;

#[path = "main/access.rs"]
mod access;
use pipewireao_gui_native::artifact_loader;
use pipewireao_gui_native::artifact_reader;
#[path = "main/artifacts.rs"]
mod artifacts;
use pipewireao_gui_native::configuration_service;
#[path = "main/connection.rs"]
mod connection;
#[path = "main/export.rs"]
mod export;
#[path = "main/fits.rs"]
mod fits;
mod fits_loader;
#[path = "main/instrument.rs"]
mod instrument;
use pipewireao_gui_native::native_adapter;
#[cfg(test)]
use pipewireao_gui_native::native_rtc;
#[path = "main/navigation.rs"]
mod navigation;
#[path = "main/panel_settings.rs"]
mod panel_settings;
#[path = "main/port_observation.rs"]
mod port_observation;
use pipewireao_gui_native::rtc_adapter;
#[path = "main/rtc_session.rs"]
mod rtc_session;
#[path = "main/rtc_updates.rs"]
mod rtc_updates;
#[path = "main/simulator.rs"]
mod simulator;
#[path = "main/status.rs"]
mod status;
mod view_config;

use connection::ConnectionDialog;
use eframe::egui;
use native_adapter::NativeAdapter;
use pipewireao_gui::workspace::{self, panel_lifecycle, panel_routing, tiles};
use pipewireao_gui::{
    client::{
        AdapterConfiguration, AdapterRequest, ClientAdapter, ClientIntent, ClientModel,
        ConnectionStatus,
    },
    graph_panel::GraphPanel,
    operator_view::SessionBinding,
    rtc::{RtcModel, RtcRefresh, RtcSelectedSession, RtcSessionEntry},
    view_panel::{
        PanelArea, RtcGraphControlsPanel, RtcPanel, RtcSessionPicker, RtcSessionPickerView,
        SettingsLayout, ShelfArea, ShelfLayout, ShelfOptions, ShelfOrientation, ShelfSide,
        ViewPanel,
    },
    workspace_navigation::Navigation,
};
use raw_window_handle::{HasDisplayHandle, RawDisplayHandle};
use view_config::{Startup, load};
use workspace::{
    PanelTab, WORKSPACE_STORAGE_KEY, WorkspaceState, replace_view_panels, restore_workspace,
};

#[cfg(test)]
const DEFAULT_UPDATE_RATE: Duration = pipewireao_gui::client::DEFAULT_OBSERVATION_UPDATE_RATE;
const NAVIGATION_STORAGE_KEY: &str = "pipewireao-gui-show-navigation";
const NAVIGATION_LAYOUT_STORAGE_KEY: &str = "pipewireao-gui-navigation-layout";

fn main() -> eframe::Result {
    let Startup::Run {
        config,
        pipewire_remote,
    } = load(std::env::args_os())
    else {
        return Ok(());
    };
    eframe::run_native(
        "PipeWireAO GUI",
        eframe::NativeOptions::default(),
        Box::new(move |context| {
            let mut app = PipeWireAoApp::new((*config).clone(), context.storage, false);
            if let Some(remote) = &pipewire_remote {
                app.remote.clone_from(remote);
                app.rtc_auto_select = false;
                app.workspace_open = true;
                app.connect(&context.egui_ctx);
            }
            if context
                .storage
                .and_then(|storage| {
                    eframe::get_value::<ShelfLayout>(storage, NAVIGATION_LAYOUT_STORAGE_KEY)
                })
                .is_none()
                && let Some(previous) = egui::containers::PanelState::load(
                    &context.egui_ctx,
                    egui::Id::unique("workspace-navigation"),
                )
            {
                let open = app.workspace_layout.is_open();
                app.workspace_layout = ShelfLayout::new(previous.size().x);
                app.workspace_layout.set_open(open);
            }
            app.wayland = context
                .display_handle()
                .is_ok_and(|handle| matches!(handle.as_raw(), RawDisplayHandle::Wayland(_)));
            Ok(Box::new(app))
        }),
    )
}

struct PipeWireAoApp {
    wayland: bool,
    adapter: Option<NativeAdapter>,
    rtc_adapter: Option<rtc_adapter::RtcAdapter>,
    artifact_import: artifacts::ArtifactImport,
    simulator_client: simulator::SimulatorClient,
    update_batch: Option<rtc_updates::UpdateBatch>,
    rtc_discovery: Option<rtc_adapter::RtcDiscovery>,
    rtc_session_entries: Vec<RtcSessionEntry>,
    rtc_discovery_error: Option<String>,
    rtc_selection_pending: Option<String>,
    rtc_attach_pending: bool,
    rtc_selected_session: Option<RtcSelectedSession>,
    rtc_selected_status_fresh: bool,
    rtc_auto_select: bool,
    rtc_discovery_after: Instant,
    rtc_graph_pending: Option<bool>,
    rtc_graph_remote: Option<String>,
    rtc_queries: VecDeque<pipewireao_gui::rtc::RtcCommand>,
    rtc_refresh: RtcRefresh,
    rtc_refresh_started: Instant,
    session_binding: Option<SessionBinding>,
    rtc_session_picker: RtcSessionPicker,
    rtc_model: RtcModel,
    rtc_panel: RtcPanel,
    rtc_graph_controls_panel: RtcGraphControlsPanel,
    workspace_open: bool,
    client_model: ClientModel,
    fits_inspection: pipewireao_gui::fits_inspection::FitsInspectionPanel,
    inspection_actions: Vec<pipewireao_gui::fits_inspection::InspectionAction>,
    fits_job: Option<fits_loader::FitsInspectionJob>,
    export_job: Option<export::ExportJob>,
    fits_path: Option<std::path::PathBuf>,
    graph_panel: GraphPanel,
    views: Vec<ViewPanel>,
    view_document: pipewireao_gui::operator_view::OperatorViewDocument,
    instrument_generation: Option<u64>,
    view_groups: Vec<pipewireao_gui::operator_view::GroupSpec>,
    view_group_ids: std::collections::BTreeMap<String, String>,
    tiles_workspace: Option<tiles::TileWorkspace>,
    settings_layout: SettingsLayout,
    settings_popup: Option<workspace::SettingsPopup>,
    config_error: Option<String>,
    workspace_notice: Option<String>,
    connection_error: Option<String>,
    config_source: String,
    remote: String,
    update_rate: Duration,
    show_source_control_tooltips: bool,
    direct_engineering_access: bool,
    panel_preview: bool,
    navigation: Navigation<PanelTab>,
    workspace_layout: ShelfLayout,
    connection_dialog: Option<ConnectionDialog>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum WorkspaceAction {
    None,
    OpenViewConfiguration,
    OpenFits,
    ConnectSession,
    Disconnect,
}

impl PipeWireAoApp {
    fn new(
        config: view_config::ViewConfig,
        storage: Option<&dyn eframe::Storage>,
        panel_preview: bool,
    ) -> Self {
        let view_groups = config.document.groups().to_vec();
        let view_group_ids = config
            .document
            .views()
            .iter()
            .filter_map(|view| {
                view.group()
                    .map(|group| (view.id().to_owned(), group.to_owned()))
            })
            .collect();
        let mut views: Vec<_> = ViewPanel::from_document(&config.document);
        let mut fits_inspection = pipewireao_gui::fits_inspection::FitsInspectionPanel::default();
        fits_inspection.set_colormaps(config.document.colormaps().clone());
        let workspace = storage
            .and_then(|storage| eframe::get_value::<WorkspaceState>(storage, WORKSPACE_STORAGE_KEY))
            .filter(WorkspaceState::is_supported);
        let restore_layout = workspace
            .as_ref()
            .is_some_and(|state| state.tiles.is_some());
        let workspace_notice = workspace.as_ref().and_then(WorkspaceState::layout_notice);
        let (update_rate, show_source_control_tooltips, settings_layout) =
            restore_workspace(&mut views, &mut fits_inspection, workspace.as_ref());
        let remote = std::env::var("PIPEWIREAO_REMOTE").unwrap_or_else(|_| "pipewire-ao-0".into());
        let initial_tiles = workspace::default_workspace(&views);
        let mut app = Self {
            wayland: false,
            adapter: None,
            rtc_adapter: None,
            artifact_import: artifacts::ArtifactImport::new(config.document.parameters().to_vec()),
            simulator_client: simulator::SimulatorClient::default(),
            update_batch: None,
            rtc_discovery: None,
            rtc_session_entries: Vec::new(),
            rtc_discovery_error: None,
            rtc_selection_pending: None,
            rtc_attach_pending: false,
            rtc_selected_session: None,
            rtc_selected_status_fresh: false,
            rtc_auto_select: !panel_preview && config.error.is_none(),
            rtc_discovery_after: Instant::now(),
            rtc_graph_pending: None,
            rtc_graph_remote: None,
            rtc_queries: VecDeque::new(),
            rtc_refresh: RtcRefresh::default(),
            rtc_refresh_started: Instant::now(),
            session_binding: config.document.session().cloned(),
            rtc_session_picker: RtcSessionPicker,
            rtc_model: RtcModel::default(),
            rtc_panel: RtcPanel::default(),
            rtc_graph_controls_panel: RtcGraphControlsPanel::default(),
            workspace_open: false,
            client_model: ClientModel::default(),
            fits_inspection,
            inspection_actions: Vec::new(),
            fits_job: None,
            export_job: None,
            fits_path: None,
            graph_panel: GraphPanel::default(),
            views,
            view_document: config.document.clone(),
            instrument_generation: None,
            view_groups,
            view_group_ids,
            tiles_workspace: Some(initial_tiles),
            settings_layout,
            settings_popup: None,
            config_error: config.error,
            workspace_notice,
            connection_error: None,
            config_source: config.source,
            remote,
            update_rate,
            show_source_control_tooltips,
            direct_engineering_access: false,
            navigation: Navigation::default(),
            workspace_layout: storage
                .and_then(|storage| eframe::get_value(storage, NAVIGATION_LAYOUT_STORAGE_KEY))
                .unwrap_or_else(|| {
                    let mut layout = ShelfLayout::new(220.0);
                    layout.set_open(
                        storage
                            .and_then(|storage| eframe::get_value(storage, NAVIGATION_STORAGE_KEY))
                            .unwrap_or(true),
                    );
                    layout
                }),
            connection_dialog: None,
            // Restored visibility is authoritative, including closed preview tabs.
            panel_preview: panel_preview && restore_layout,
        };
        app.set_panel_preview(panel_preview);
        app.rtc_graph_controls_panel
            .set_parameter_bindings(config.document.parameters());
        let capabilities = pipewireao_gui::rtc::RtcCapabilities::NATIVE;
        app.rtc_panel.set_lifecycle_controls(capabilities.lifecycle);
        app.rtc_graph_controls_panel
            .set_artifact_controls(capabilities.configuration_management);
        let mut tiles = app.tiles_workspace.take().expect("initial tiles owner");
        if let Some(state) = workspace
            && let Some(saved) = state.tiles
        {
            workspace::restore_tiles(&mut tiles, saved, &app.views, &state.view_kinds);
        }
        if let Some(target) = tiles.selected_target() {
            app.navigation.select(target);
        }
        app.tiles_workspace = Some(tiles);
        app
    }

    fn poll_adapter(&mut self) {
        let Some(adapter) = &mut self.adapter else {
            return;
        };
        let events = adapter.poll();
        let topology_changed = events.iter().any(port_observation::changes_port_topology);
        let mut requests = Vec::new();
        for event in events {
            requests.extend(workspace::reduce_observation_event(
                &mut self.client_model,
                event,
                self.tiles_workspace.as_ref(),
                true,
                &mut self.views,
            ));
        }
        requests.extend(self.client_model.reconcile_observations());
        self.submit_requests(requests);
        if topology_changed {
            self.retire_stale_port_inspectors();
        }
        let snapshot = self.client_model.snapshot();
        self.graph_panel.update(snapshot);
        if let Some(adapter) = &mut self.adapter
            && let Err(error) = adapter.configure(AdapterConfiguration {
                selected_inspector: self.graph_panel.selected_node(),
                ..Default::default()
            })
        {
            self.connection_error = Some(error);
        }
        workspace::update_chart_histories(
            self.tiles_workspace.as_ref(),
            true,
            &mut self.views,
            snapshot,
        );
        let rtc = self.rtc_model.snapshot();
        for view in &mut self.views {
            view.update_sources(snapshot);
            view.update_dm_control(&rtc);
        }
    }

    fn process_intents(&mut self, intents: Vec<ClientIntent>) {
        if let Some(enabled) = self.graph_panel.take_engineering_access_request() {
            self.direct_engineering_access = enabled
                && !self.panel_preview
                && self.adapter.is_some()
                && self.client_model.snapshot().connection_status == ConnectionStatus::Connected;
        }
        let mut requests = Vec::new();
        for intent in intents {
            requests.extend(self.client_model.reduce_intent(intent));
        }
        self.submit_requests(requests);
    }

    fn submit_requests(&mut self, requests: Vec<AdapterRequest>) {
        let _ = access::submit_requests(
            &mut self.client_model,
            self.adapter
                .as_mut()
                .map(|adapter| adapter as &mut dyn ClientAdapter),
            self.direct_engineering_access,
            requests,
        );
    }

    fn panel_choices(&self) -> Vec<(PanelTab, String)> {
        workspace::panel_choices(&self.views)
    }

    #[cfg(test)]
    fn enable_tiles_preview(&mut self) {
        self.tiles_workspace = Some(tiles::TileWorkspace::with_visibility(
            &self.panel_choices(),
            &self.views,
            |tab| *tab != PanelTab::RtcTransaction,
        ));
        if let Some(tab) = self.active_settings_target() {
            self.navigation.select(tab);
        }
    }

    fn load_view_config(&mut self, path: &std::path::Path) {
        match view_config::load_file(path) {
            Ok(config) => {
                let previous_tiles = self.tiles_workspace.take().map(|tiles| tiles.capture());
                let previous_kinds = workspace::configured_view_kinds(&self.views);
                self.clear_artifact();
                self.artifact_import.declared = config.document.parameters().to_vec();
                self.rtc_graph_controls_panel
                    .set_parameter_bindings(config.document.parameters());
                self.session_binding = config.document.session().cloned();
                self.view_document = config.document.clone();
                self.instrument_generation = None;
                self.queue_session_properties();
                self.view_groups = config.document.groups().to_vec();
                self.view_group_ids = config
                    .document
                    .views()
                    .iter()
                    .filter_map(|view| {
                        view.group()
                            .map(|group| (view.id().to_owned(), group.to_owned()))
                    })
                    .collect();
                if !self.panel_preview {
                    self.process_intents(vec![ClientIntent::ClearObservations]);
                }
                self.fits_inspection
                    .set_colormaps(config.document.colormaps().clone());
                let views = ViewPanel::from_document(&config.document);
                replace_view_panels(&mut self.views, views);
                self.set_panel_preview(self.panel_preview);
                if let Some(saved) = previous_tiles {
                    let mut tiles = workspace::default_workspace(&self.views);
                    workspace::restore_tiles(&mut tiles, saved, &self.views, &previous_kinds);
                    self.tiles_workspace = Some(tiles);
                }
                let snapshot = self.client_model.snapshot();
                for view in &mut self.views {
                    view.update_sources(snapshot);
                }
                self.config_source = config.source;
                self.config_error = None;
            }
            Err(error) => self.config_error = Some(error),
        }
    }

    fn connect(&mut self, context: &egui::Context) {
        let remote = self.remote.trim().to_owned();
        if remote.is_empty() {
            self.connection_error = Some("PipeWire remote name must not be empty".into());
            return;
        }
        self.direct_engineering_access = false;
        self.rtc_graph_remote = None;
        self.set_panel_preview(false);
        self.adapter = None;
        self.client_model = ClientModel::default();
        self.retire_stale_port_inspectors();
        let context = context.clone();
        let notifier = std::sync::Arc::new(move || context.request_repaint());
        match NativeAdapter::start(notifier, remote) {
            Ok(mut adapter) => {
                let update_rate_error = adapter.set_update_rate(self.update_rate).err();
                self.adapter = Some(adapter);
                self.connection_error = update_rate_error;
            }
            Err(error) => self.connection_error = Some(error),
        }
    }

    fn disconnect(&mut self) {
        self.disconnect_rtc();
        self.workspace_open = false;
        self.adapter = None;
        self.client_model = ClientModel::default();
        self.retire_stale_port_inspectors();
        self.connection_error = None;
        self.direct_engineering_access = false;
        self.set_panel_preview(false);
        self.graph_panel.update(self.client_model.snapshot());
    }

    fn set_panel_preview(&mut self, enabled: bool) {
        let open_panels = enabled && !self.panel_preview;
        self.panel_preview = enabled;
        workspace::configure_preview_panels(&mut self.views, enabled);
        if open_panels && let Some(tiles) = &mut self.tiles_workspace {
            let mut first = None;
            for view in &self.views {
                if view.supports_preview() {
                    for tab in workspace::view_tabs(view) {
                        first.get_or_insert_with(|| tab.clone());
                        tiles.set_visible(tab, true);
                    }
                }
            }
            if let Some(first) = first {
                tiles.reveal(&first);
                self.navigation.select(first);
            }
        }
    }

    fn show_connection_prompt(&mut self, ui: &mut egui::Ui) {
        egui::CentralPanel::default().show(ui, |_| {});
        let mut connection = None;
        let mut open_fits = false;
        egui::Modal::new(egui::Id::unique("pipewireao-connect-prompt"))
            .area(
                egui::Modal::default_area(egui::Id::unique("pipewireao-connect-prompt-area"))
                    .default_size([360.0, 200.0]),
            )
            .show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    ui.heading("RTC workstation");
                });
                ui.separator();

                ui.label(if self.rtc_discovery.is_some() {
                    "Finding running sessions…"
                } else {
                    "Start an RTC service, or select a running session."
                });
                if let Some(error) = &self.config_error {
                    ui.colored_label(ui.visuals().error_fg_color, error);
                }
                ui.with_layout(
                    egui::Layout::top_down_justified(egui::Align::Center),
                    |ui| {
                        if ui.button("Connect to session…").clicked() {
                            connection = Some(ConnectionDialog::Session);
                        }
                        if ui.button("Open FITS…").clicked() {
                            open_fits = true;
                        }
                    },
                );
            });

        if let Some(connection) = connection {
            self.open_connection_dialog(connection);
        }
        if open_fits {
            self.open_fits(ui.ctx());
        }
    }

    fn show_settings_tree(&mut self, ui: &mut egui::Ui) -> bool {
        ui.set_min_width(320.0);
        let mut update_rate_changed = false;

        pipewireao_gui::appearance::show(ui);

        egui::CollapsingHeader::new("Interaction")
            .id_salt("settings-interaction")
            .default_open(true)
            .show(ui, |ui| {
                ui.checkbox(
                    &mut self.show_source_control_tooltips,
                    "Show source control help",
                );
            });

        egui::CollapsingHeader::new("Updates")
            .id_salt("settings-updates")
            .default_open(true)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Refresh interval").on_hover_text(
                        "Time between GUI sample updates. Shorter intervals use more CPU; the acquisition rate is unchanged.",
                    );
                    update_rate_changed = ui
                        .add(
                            egui::DragValue::from_get_set(|value| {
                                if let Some(value) = value {
                                    self.update_rate = Duration::from_secs_f64(value);
                                    value
                                } else {
                                    self.update_rate.as_secs_f64()
                                }
                            })
                            .range(0.02_f64..=10.0_f64)
                            .speed(0.001)
                            .custom_parser(|value| {
                                value.parse::<f64>().ok().map(|value| value / 1000.0)
                            })
                            .custom_formatter(|seconds, _| {
                                format!("{:.0} ms", seconds * 1000.0)
                            }),
                        )
                        .changed();
                });
            });

        update_rate_changed
    }

    fn show_workspace(&mut self, ui: &mut egui::Ui) {
        self.graph_panel.set_engineering_access(
            (!self.panel_preview && self.adapter.is_some())
                .then_some(self.direct_engineering_access),
        );
        egui::CentralPanel::default().show(ui, |ui| {
            match self.show_workspace_menu(ui) {
                WorkspaceAction::OpenFits => self.open_fits(ui.ctx()),
                WorkspaceAction::Disconnect => {
                    self.disconnect();
                    return;
                }
                WorkspaceAction::OpenViewConfiguration => {
                    if let Some(path) = rfd::FileDialog::new()
                        .set_title("Open view configuration")
                        .add_filter("Operator-view YAML", &["yaml", "yml"])
                        .pick_file()
                    {
                        self.load_view_config(&path);
                    }
                }
                WorkspaceAction::ConnectSession => {
                    self.open_connection_dialog(ConnectionDialog::Session);
                }
                WorkspaceAction::None => {}
            }
            ui.separator();
            self.show_workspace_status(ui);
            ui.separator();
            if !self.workspace_layout.is_open() {
                let groups = self.navigation_groups();
                self.navigation.reconcile(&groups);
            }
            if self.views.is_empty() && self.session_binding.is_none() {
                ui.label("No views configured; use File > Open view configuration…");
                ui.separator();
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
                    ShelfArea::Content => {
                        if self
                            .active_settings_target()
                            .is_some_and(|tab| !tab.has_settings())
                        {
                            self.show_dock_area(ui);
                            return;
                        }
                        let mut layout = std::mem::take(&mut self.settings_layout);
                        layout.show(ui, egui::vec2(1100.0, 650.0), |area, ui| match area {
                            PanelArea::Display => self.show_dock_area(ui),
                            PanelArea::Settings => self.show_active_panel_settings(ui),
                        });
                        self.settings_layout = layout;
                    }
                },
            );
            self.workspace_layout = workspace_layout;
            self.show_panel_settings_popup(ui.ctx());
            if let Some(tiles) = &mut self.tiles_workspace {
                tiles.finish_frame();
            }
            self.rtc_graph_controls_panel
                .finish_frame(ui.ctx().cumulative_frame_nr());
        });
    }

    fn show_workspace_menu(&mut self, ui: &mut egui::Ui) -> WorkspaceAction {
        let mut action = WorkspaceAction::None;
        let mut update_rate_changed = false;
        egui::MenuBar::new().ui(ui, |ui| {
            ui.menu_button("File", |ui| {
                if ui
                    .add_enabled(self.fits_job.is_none(), egui::Button::new("Open FITS…"))
                    .clicked()
                {
                    action = WorkspaceAction::OpenFits;
                    ui.close();
                }
                if ui.button("Open view configuration…").clicked() {
                    action = WorkspaceAction::OpenViewConfiguration;
                }
                ui.separator();
                if ui.button("Quit").clicked() {
                    ui.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            });
            ui.menu_button("⚙", |ui| {
                update_rate_changed = self.show_settings_tree(ui);
            })
            .response
            .on_hover_text("Appearance and preferences");
            ui.separator();
            let attached = self.adapter.is_some() || self.rtc_model.snapshot().connected;
            if self.panel_preview {
                if ui.button("Leave renderer study").clicked() {
                    action = WorkspaceAction::Disconnect;
                }
            } else if attached {
                if ui
                    .button("Disconnect")
                    .on_hover_text("Disconnect GUI adapters without stopping the RTC session")
                    .clicked()
                {
                    action = WorkspaceAction::Disconnect;
                }
            } else if ui.button("Connect to session…").clicked() {
                action = WorkspaceAction::ConnectSession;
            }
            if self.panel_preview && ui.button("Connect to session…").clicked() {
                action = WorkspaceAction::ConnectSession;
            }
        });
        if update_rate_changed
            && let Some(adapter) = &mut self.adapter
            && let Err(error) = adapter.set_update_rate(self.update_rate)
        {
            self.connection_error = Some(error);
        }
        action
    }

    fn native_shape_session_matches(&self) -> bool {
        !self.panel_preview
            && workspace::shape_session_matches(
                self.session_binding.as_ref(),
                self.rtc_selected_session.as_ref(),
                &self.rtc_model.snapshot(),
                self.rtc_selected_status_fresh,
            )
    }

    fn graph_session_matches(&self) -> bool {
        let rtc = self.rtc_model.snapshot();
        !self.panel_preview
            && rtc.connected
            && rtc.fresh_status
            && self.rtc_selected_session.as_ref().is_some_and(|selected| {
                self.session_binding
                    .as_ref()
                    .is_some_and(|binding| binding.label == selected.record.label)
                    && rtc.session_id.as_deref() == Some(selected.record.session_id.as_str())
                    && self.rtc_graph_remote.as_deref() == Some(selected.record.remote.as_str())
                    && self.remote == selected.record.remote
                    && self.client_model.snapshot().connection_status == ConnectionStatus::Connected
            })
    }

    fn show_dock_area(&mut self, ui: &mut egui::Ui) {
        let mut intents = Vec::new();
        let mut rtc_actions = Vec::new();
        let session_matches = self.native_shape_session_matches();
        let graph_session_matches = self.graph_session_matches();
        let rtc_snapshot = self.rtc_model.snapshot();
        let displayed = workspace::show_dock(
            ui,
            self.tiles_workspace.as_mut().expect("tiles workspace"),
            &mut self.navigation,
            &mut self.settings_popup,
            panel_routing::PanelRenderer {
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
        if let Some(port) = self.graph_panel.take_port_observation() {
            self.open_port_observation(port, self.view_document.colormaps().clone());
        }
        // Native RTC actions can update the workspace before observation release.
        self.discard_hidden_shape_edits(&mut rtc_actions);
        self.process_rtc_actions(rtc_actions);
        if !self.panel_preview {
            if let Some(tiles) = &self.tiles_workspace {
                workspace::release_undisplayed_observations(
                    |tab| tiles.admits(tab),
                    &displayed,
                    self.client_model.snapshot(),
                    &mut self.views,
                    &mut intents,
                );
            }
            self.process_intents(intents);
        }
    }
}

impl eframe::App for PipeWireAoApp {
    fn raw_input_hook(&mut self, _ctx: &egui::Context, input: &mut egui::RawInput) {
        if self.wayland {
            for event in &mut input.events {
                if let egui::Event::MouseWheel { phase, .. } = event
                    && *phase == egui::TouchPhase::Start
                {
                    // Wayland wheel gestures need not send End. Use egui's
                    // timed wheel smoothing instead of an unbounded InTouch
                    // state, which suppresses all tooltips until End/Cancel.
                    *phase = egui::TouchPhase::Move;
                }
            }
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        pipewireao_gui::export::set_available(ui.ctx());
        ui.ctx()
            .request_repaint_after(self.update_rate + Duration::from_millis(20));
        self.poll_adapter();
        self.poll_rtc(ui.ctx());
        let now = ui.input(|input| input.time);
        let rtc = self.rtc_model.snapshot();
        for view in &mut self.views {
            view.update_dm_control_at(&rtc, now);
        }
        self.poll_simulator(now);
        self.poll_artifact();
        self.poll_fits(ui.ctx());
        self.connect_pending_session_graph(ui.ctx());
        if self.workspace_open
            || self.panel_visible(&PanelTab::FitsInspection)
            || self.panel_preview
            || self.client_model.snapshot().connection_status == ConnectionStatus::Connected
        {
            self.show_workspace(ui);
        } else {
            self.show_connection_prompt(ui);
        }
        self.show_connection_dialog(ui);
        self.process_inspection_actions(ui.ctx());
        self.process_exports(ui.ctx());
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        let mut workspace = WorkspaceState::capture(
            &self.views,
            self.tiles_workspace.as_ref().expect("tiles workspace"),
            self.update_rate,
            self.show_source_control_tooltips,
            &self.settings_layout,
        );
        workspace.fits_presentation = Some(self.fits_inspection.presentation());
        workspace.tiles = self
            .tiles_workspace
            .as_ref()
            .map(tiles::TileWorkspace::capture);
        eframe::set_value(storage, WORKSPACE_STORAGE_KEY, &workspace);
        eframe::set_value(
            storage,
            NAVIGATION_LAYOUT_STORAGE_KEY,
            &self.workspace_layout,
        );
    }
}

#[cfg(test)]
#[path = "main/tests.rs"]
mod tests;

#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "main/inspection_tests.rs"]
mod inspection_tests;

#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "main/tiles_interaction_tests.rs"]
mod tiles_interaction_tests;

#[cfg(test)]
#[path = "main/workspace_tests.rs"]
mod workspace_tests;
