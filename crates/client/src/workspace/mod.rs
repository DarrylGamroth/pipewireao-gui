//! Shared panel presentation, saved layouts, and observation lifecycle.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    time::Duration,
};

use crate::{
    client::{AdapterEvent, AdapterRequest, ClientIntent, ClientModel, ObservationKind},
    view_panel::{
        DeformableMirrorValues, PanelContent, RtcPanelAction, SettingsLayout, ViewPanel,
        ViewPresentation,
    },
};
use serde::{Deserialize, Serialize};

pub mod arrange;
pub mod arrange_ui;
pub mod panel_lifecycle;
pub mod panel_routing;
pub mod tiles;

use crate::client::DEFAULT_OBSERVATION_UPDATE_RATE;
use panel_routing::{PanelRenderer, PanelRoute, ViewRole};
use tiles::{SavedTileWorkspace, TileWorkspace};

const WORKSPACE_SCHEMA_VERSION: u16 = 8;
pub const WORKSPACE_STORAGE_KEY: &str = "pipewireao-gui-workspace";
pub const MINIMUM_UPDATE_RATE_MILLIS: u64 = 20;
pub const MAXIMUM_UPDATE_RATE_MILLIS: u64 = 10_000;

#[derive(Clone, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
pub enum PanelTab {
    Graph,
    Profiling(crate::profiling::ProfileView),
    RtcSession,
    RtcTransaction,
    RequestHistory,
    /// Read old workspace files; controls now belong to RTC session Settings.
    RtcGraphControls,
    FitsInspection,
    EventLog,
    /// Read old workspace files; removed from the registry and pruned on restore.
    ActuatorLayoutStudy,
    View(String),
    #[serde(alias = "Wfs")]
    Instance(String, u16),
    DmControl(String),
    DmApplied(String),
    DmOffset(String),
    DmResidual(String),
    /// Read old workspace files; removed from the registry and pruned on restore.
    PyramidDifferentialSignalPreview,
}

/// Display choice for one instance of a configured Shack–Hartmann sensor.
/// The display can change without changing the saved layout or the RTC binding.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, Hash, PartialEq, Serialize)]
pub enum WfsDisplay {
    #[default]
    Detector,
    Flux,
    Slopes,
}

impl WfsDisplay {
    pub const ALL: [Self; 3] = [Self::Detector, Self::Flux, Self::Slopes];

    /// Observation whose progress determines whether this map is current.
    pub fn binding(self) -> crate::client::ViewBinding {
        use crate::client::ViewBinding;
        match self {
            Self::Detector => ViewBinding::Source,
            Self::Flux => ViewBinding::Flux,
            Self::Slopes => ViewBinding::Slopes,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Detector => "Detector",
            Self::Flux => "Flux",
            Self::Slopes => "Slopes",
        }
    }

    pub fn cycle(self, backwards: bool) -> Self {
        let i = Self::ALL.iter().position(|&m| m == self).unwrap();
        Self::ALL[(i + if backwards { Self::ALL.len() - 1 } else { 1 }) % Self::ALL.len()]
    }

    pub fn title(self, sensor: &str, instance: u16) -> String {
        if instance == 0 {
            format!("{sensor} · {}", self.label())
        } else {
            format!("{sensor} {} · {}", instance + 1, self.label())
        }
    }
}

/// The original panel keeps its pre-existing layout identity.
pub fn instance_tab(id: &str, instance: u16) -> PanelTab {
    match instance {
        0 => PanelTab::View(id.into()),
        _ => PanelTab::Instance(id.into(), instance),
    }
}

pub fn wfs_products(
    overlay: Option<&crate::operator_view::OverlaySpec>,
) -> Option<&crate::operator_view::NativeShackHartmannProducts> {
    match overlay? {
        crate::operator_view::OverlaySpec::ShackHartmannWavefrontSensor(spec) => {
            spec.native_products.as_deref()
        }
        _ => None,
    }
}

impl PanelTab {
    /// Full titles for dock tabs, menus and navigation hover details.
    /// Labels may be shorter when their navigation group supplies context.
    pub fn title(&self, views: &[ViewPanel]) -> String {
        match self.route() {
            PanelRoute::Graph => "PipeWire graph".into(),
            PanelRoute::Profiling(view) => view.title().into(),
            PanelRoute::RtcSession => "RTC session".into(),
            PanelRoute::RtcTransaction => "RTC transaction".into(),
            PanelRoute::RequestHistory => "Request history".into(),
            PanelRoute::FitsInspection => "File inspection".into(),
            PanelRoute::EventLog => "Event log".into(),
            PanelRoute::View(id, role) => {
                let view = views.iter().find(|view| view.id() == id);
                match role {
                    ViewRole::Primary => view.map_or_else(
                        || format!("Unavailable view: {id}"),
                        |view| role.title(view),
                    ),
                    ViewRole::Instance(_) => view
                        .filter(|view| (1..=view.copy_count()).contains(&role.instance()))
                        .map_or_else(
                            || format!("Unavailable panel: {id}"),
                            |view| role.title(view),
                        ),
                    role => view.filter(|view| view.has_dm_panels()).map_or_else(
                        || format!("Unavailable DM panel: {id}"),
                        |view| role.title(view),
                    ),
                }
            }
            PanelRoute::Removed => "Removed panel".into(),
        }
    }
}

/// Presentation commands never carry a source or an RTC mutation.
#[derive(Clone, Debug)]
enum PanelAction {
    Hide(PanelTab),
    Dock(PanelTab),
    Detach(PanelTab),
    Maximize(PanelTab),
    Restore,
    Settings(PanelTab, egui::Pos2, egui::LayerId),
}

struct PanelViewer<'a> {
    docked_tabs: &'a HashSet<PanelTab>,
    maximized: bool,
    detached: bool,
    panel_actions: Vec<PanelAction>,
    navigation: &'a mut crate::workspace_navigation::Navigation<PanelTab>,
    renderer: PanelRenderer<'a>,
    lifecycle: panel_lifecycle::PanelFrame,
}

pub struct SettingsPopup {
    pub target: PanelTab,
    pub position: egui::Pos2,
    pub layer: egui::LayerId,
}

#[derive(Deserialize, Serialize)]
pub struct WorkspaceState {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub profiles: crate::profiling::ProfilePreferences,
    pub schema_version: u16,
    pub view_kinds: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    copies: BTreeMap<String, Vec<crate::view_panel::SavedDisplay>>,
    #[serde(default)]
    pub view_presentations: BTreeMap<String, ViewPresentation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fits_presentation: Option<crate::array_display::ArrayPresentation>,
    pub update_rate_millis: u64,
    pub show_source_control_tooltips: bool,
    pub settings_layout: SettingsLayout,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tiles: Option<SavedTileWorkspace>,
}

impl PanelViewer<'_> {
    fn id(&mut self, tab: &mut PanelTab) -> egui::Id {
        egui::Id::unique(("pipewireao-panel", tab))
    }

    fn ui(&mut self, ui: &mut egui::Ui, tab: &mut PanelTab) {
        let settings_position = (ui.is_enabled()
            && ui.rect_contains_pointer(
                ui.available_rect_before_wrap()
                    .shrink(ui.style().interaction.resize_grab_radius_side),
            ))
        .then(|| {
            ui.input(|input| {
                input
                    .pointer
                    .secondary_clicked()
                    .then(|| input.pointer.interact_pos())
                    .flatten()
            })
        })
        .flatten();
        if self.maximized || self.detached {
            ui.horizontal(|ui| {
                if self.maximized {
                    ui.label(tab.title(self.renderer.views));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    self.show_panel_actions(ui, tab, ui.available_width());
                });
            });
        }
        if self
            .panel_actions
            .iter()
            .any(|action| matches!(action, PanelAction::Hide(hidden) | PanelAction::Dock(hidden) | PanelAction::Detach(hidden) if hidden == tab))
        {
            return;
        }
        let content = if self.docked_tabs.contains(tab) {
            PanelContent::Display
        } else {
            PanelContent::Combined
        };
        self.renderer.show(ui, tab, content);
        if let Some(position) = settings_position
            && tab.has_settings()
            && (*tab != PanelTab::Graph || !self.renderer.graph_panel.port_menu_opened())
        {
            // Replace child display shortcuts with this panel's full settings.
            egui::Popup::close_all(ui.ctx());
            self.panel_actions
                .push(PanelAction::Settings(tab.clone(), position, ui.layer_id()));
        }
        self.lifecycle.record(
            tab,
            content,
            self.renderer.intents,
            self.renderer.rtc_actions,
        );
    }
}

impl PanelViewer<'_> {
    fn show_panel_actions(&mut self, ui: &mut egui::Ui, tab: &PanelTab, width: f32) {
        use crate::panel_actions::{Icon, button};
        let (icon, label, action) = if self.maximized {
            (Icon::Restore, "Restore panels", PanelAction::Restore)
        } else {
            (
                Icon::Maximize,
                "Maximize panel",
                PanelAction::Maximize(tab.clone()),
            )
        };
        let (dock_icon, dock_label, dock_action) = if self.detached {
            (Icon::Dock, "Dock", PanelAction::Dock(tab.clone()))
        } else {
            (Icon::Undock, "Undock", PanelAction::Detach(tab.clone()))
        };
        let actions = [
            (icon, label, action),
            (dock_icon, dock_label, dock_action),
            (Icon::Visible, "Hide panel", PanelAction::Hide(tab.clone())),
        ];
        // Leave room for a tab title and its close button in narrow groups.
        if width < 300.0 {
            let response = ui
                .menu_button("...", |ui| {
                    ui.menu_button("Help", |ui| self.show_panel_help(ui, tab));
                    for (_, label, action) in actions.into_iter().rev() {
                        if ui.button(label).clicked() {
                            self.panel_actions.push(action);
                            ui.close();
                        }
                    }
                })
                .response;
            response.widget_info(|| {
                egui::WidgetInfo::labeled(egui::Role::Button, response.enabled(), "Panel actions")
            });
            response.on_hover_text("Panel actions");
        } else {
            for (icon, label, action) in actions {
                if matches!(action, PanelAction::Hide(_)) && !self.detached && !self.maximized {
                    continue;
                }
                if button(ui, icon, label).clicked() {
                    self.panel_actions.push(action);
                }
            }
            let help = button(ui, Icon::Help, "Help");
            egui::Popup::menu(&help).show(|ui| self.show_panel_help(ui, tab));
        }
    }

    fn show_panel_help(&mut self, ui: &mut egui::Ui, tab: &PanelTab) {
        ui.set_max_width(420.0);
        ui.strong(tab.title(self.renderer.views));
        ui.separator();
        self.renderer.show_help(ui, tab);
        if tab.has_settings() {
            ui.separator();
            ui.label("Right-click the panel to open Settings.");
        }
    }
}

/// Present the dock and complete its panel work before the host dispatches it.
pub fn show_dock(
    ui: &mut egui::Ui,
    tiles: &mut TileWorkspace,
    navigation: &mut crate::workspace_navigation::Navigation<PanelTab>,
    settings_popup: &mut Option<SettingsPopup>,
    renderer: PanelRenderer<'_>,
) -> HashSet<PanelTab> {
    use panel_lifecycle::{PanelFrame, PanelUpdate, reconcile_controls};

    let now = ui.input(|input| input.time);
    reconcile_controls(renderer.views, renderer.rtc_snapshot, now);
    if renderer.session_matches {
        for view in renderer.views.iter_mut() {
            view.sync_dm_settings(renderer.snapshot);
        }
    }
    let docked_tabs = tiles.docked_visible();
    let update = PanelUpdate {
        rtc: renderer.rtc_snapshot,
        session_matches: renderer.session_matches,
        now,
        preview: renderer.panel_preview,
    };
    let mut viewer = PanelViewer {
        docked_tabs: &docked_tabs,
        maximized: false,
        detached: false,
        lifecycle: PanelFrame::default(),
        panel_actions: Vec::new(),
        renderer,
        navigation,
    };
    tiles.show(ui, &mut viewer);
    crate::workstation_menu::show_help(ui.ctx(), |ui| {
        if let Some(tab) = tiles.selected_target() {
            viewer.show_panel_help(ui, &tab);
        } else {
            ui.label("Choose a panel in Workspace to see its controls.");
        }
    });
    let PanelViewer {
        lifecycle,
        renderer,
        panel_actions,
        ..
    } = viewer;
    let displayed = lifecycle.displayed_tabs();
    if lifecycle.complete(
        renderer.views,
        update,
        renderer.intents,
        renderer.rtc_actions,
    ) {
        ui.ctx().request_repaint_after(Duration::from_secs_f64(
            crate::dm_control::ShapeControl::EDIT_INTERVAL,
        ));
    }
    for action in panel_actions {
        if let PanelAction::Settings(target, position, layer) = action {
            *settings_popup = Some(SettingsPopup {
                target,
                position,
                layer,
            });
        } else {
            tiles.queue(action);
        }
    }
    displayed
}

/// Ingest chart samples and retire invalidated DM feedback before the next event.
pub fn reduce_observation_event(
    model: &mut ClientModel,
    event: AdapterEvent,
    tiles: Option<&TileWorkspace>,
    display_active: bool,
    views: &mut [ViewPanel],
) -> Vec<AdapterRequest> {
    let invalidated = match &event {
        AdapterEvent::ObservationInvalidated {
            source,
            kind: ObservationKind::NdArray,
            ..
        } => Some(*source),
        AdapterEvent::ObservationSelectionInvalidated {
            source,
            kind: ObservationKind::NdArray,
            selection,
            ..
        } if selection.is_raw() => Some(*source),
        _ => None,
    };
    let previous_revision = model.snapshot().revision;
    let requests = model.reduce_event(event);
    let snapshot = model.snapshot();
    // The model leaves its revision unchanged when it rejects a stale invalidation.
    if let Some(source) = invalidated
        && snapshot.revision != previous_revision
    {
        for view in views.iter_mut() {
            view.invalidate_dm_feedback(source);
        }
    }
    update_chart_histories(tiles, display_active, views, snapshot);
    requests
}

/// Preserve each admitted chart sample without collecting inactive opted-out feeds.
pub fn update_chart_histories(
    tiles: Option<&TileWorkspace>,
    display_active: bool,
    views: &mut [ViewPanel],
    snapshot: &crate::client::ClientSnapshot,
) {
    let Some(tiles) = tiles else {
        return;
    };
    for view in views {
        if view.chart(0).is_none() {
            continue;
        }
        for i in 0..=view.copy_count() {
            let tab = instance_tab(view.id(), i);
            if let Some(chart) = view.chart_mut(i)
                // Invalidation applies to every copy, even with history collection off.
                && (snapshot.connection_status == crate::client::ConnectionStatus::Disconnected
                    || chart.record_hidden()
                    || (tiles.admits(&tab)
                        && ((display_active && tiles.displayed(&tab))
                            || chart.background_history_enabled())))
            {
                chart.update_time_series(snapshot);
            }
        }
    }
}

/// Retain streams for open displays painted this frame and opted-in recording charts.
pub fn release_undisplayed_observations(
    open: impl Fn(&PanelTab) -> bool,
    displayed: &HashSet<PanelTab>,
    snapshot: &crate::client::ClientSnapshot,
    views: &mut [ViewPanel],
    intents: &mut Vec<ClientIntent>,
) {
    let mut observing = displayed.clone();
    observing.retain(&open);
    for view in views.iter_mut() {
        if view.copy_count() > 0 && view.chart(0).is_some() {
            for i in 0..=view.copy_count() {
                let tab = instance_tab(view.id(), i);
                if !observing.contains(&tab)
                    && let Some(chart) = view.chart_mut(i)
                {
                    if !open(&tab) && !chart.record_hidden() {
                        chart.hide(&mut Vec::new());
                    } else if chart.record_hidden() || chart.background_history_enabled() {
                        chart.update_time_series(snapshot);
                        observing.insert(tab);
                    } else {
                        chart.pause_observations(&mut Vec::new());
                    }
                }
            }
            continue;
        }
        let tab = PanelTab::View(view.id().to_owned());
        if !observing.contains(&tab)
            && (view.record_hidden() || (open(&tab) && view.background_history_enabled()))
        {
            view.update_time_series(snapshot);
            view.request_primary_observations(intents);
            observing.insert(tab);
        }
    }
    release_observations(
        &open,
        |tab| observing.contains(tab),
        snapshot,
        views,
        intents,
    );
}

#[cfg(test)]
fn release_closed_observations(
    open: impl Fn(&PanelTab) -> bool,
    views: &mut [ViewPanel],
    intents: &mut Vec<ClientIntent>,
) {
    release_observations(&open, &open, &Default::default(), views, intents);
}

fn release_observations(
    open: impl Fn(&PanelTab) -> bool,
    observing: impl Fn(&PanelTab) -> bool,
    snapshot: &crate::client::ClientSnapshot,
    views: &mut [ViewPanel],
    intents: &mut Vec<ClientIntent>,
) {
    for view in views {
        if !open(&PanelTab::DmControl(view.id().into())) {
            view.cancel_queued_dm_control_edit();
        }
        if view.has_native_dm_products() {
            let id = view.id().to_owned();
            let control_displayed = observing(&PanelTab::DmControl(id.clone()));
            let wanted = DeformableMirrorValues::ALL.map(|product| {
                let tab = match product {
                    DeformableMirrorValues::Demanded => PanelTab::View(id.clone()),
                    DeformableMirrorValues::Applied => PanelTab::DmApplied(id.clone()),
                    DeformableMirrorValues::EngineeringOffset => PanelTab::DmOffset(id.clone()),
                    DeformableMirrorValues::Residual => PanelTab::DmResidual(id.clone()),
                };
                let enabled = observing(&tab)
                    || (1..=view.copy_count()).any(|i| {
                        view.mirror_values(ViewRole::Instance(i)) == Some(product)
                            && observing(&instance_tab(&id, i))
                    });
                if enabled
                    && view.copy_count() > 0
                    && !(control_displayed
                        && product == DeformableMirrorValues::EngineeringOffset
                        && view.dm_shape_control_binding().is_some())
                {
                    view.request_dm_observation(product, intents);
                }
                (product, enabled)
            });
            view.release_dm_observations(
                |product| wanted.contains(&(product, true)),
                control_displayed,
                intents,
            );
        } else if wfs_products(view.overlay_spec()).is_some() {
            let mut any = false;
            let mut detector = false;
            for index in 0..=view.copy_count() {
                if observing(&instance_tab(view.id(), index)) {
                    any = true;
                    detector |= view.wfs_display(index) == Some(WfsDisplay::Detector);
                }
            }
            if detector {
                view.request_primary_observations(intents);
            } else if any {
                view.request_wfs_only(snapshot, intents);
            } else if open(&PanelTab::View(view.id().into())) {
                view.pause_observations(intents);
            } else {
                view.hide(intents);
            }
        } else if view.copy_count() > 0 {
            let active = (0..=view.copy_count()).find(|&i| observing(&instance_tab(view.id(), i)));
            if let Some(i) = active {
                view.chart(i)
                    .unwrap_or(view)
                    .request_primary_observations(intents);
            } else if (0..=view.copy_count()).any(|i| open(&instance_tab(view.id(), i))) {
                view.pause_observations(intents);
            } else {
                view.hide(intents);
            }
        } else if !observing(&PanelTab::View(view.id().into())) {
            if open(&PanelTab::View(view.id().into())) {
                view.pause_observations(intents);
            } else {
                view.hide(intents);
            }
        }
    }
}

pub fn discard_closed_shape_edits(
    open: impl Fn(&PanelTab) -> bool,
    views: &mut [ViewPanel],
    actions: &mut Vec<RtcPanelAction>,
) {
    actions.retain(|action| match action {
        RtcPanelAction::ApplyDmOffset { view_id, .. }
            if !open(&PanelTab::DmControl(view_id.clone())) =>
        {
            if let Some(view) = views.iter_mut().find(|view| view.id() == view_id) {
                view.cancel_queued_dm_control_edit();
            }
            false
        }
        _ => true,
    });
}

pub fn shape_session_matches(
    binding: Option<&crate::operator_view::SessionBinding>,
    selected: Option<&crate::rtc::RtcSelectedSession>,
    rtc: &crate::rtc::RtcSnapshot,
    selected_status_fresh: bool,
) -> bool {
    let (Some(binding), Some(selected)) = (binding, selected) else {
        return false;
    };
    selected_status_fresh
        && rtc.connected
        && rtc.fresh_status
        && selected.record.label == binding.label
        && rtc.session_id.as_deref() == Some(selected.record.session_id.as_str())
}

/// Enumerate the configured tabs in their navigation and startup order.
pub fn view_tabs(view: &ViewPanel) -> impl Iterator<Item = PanelTab> + '_ {
    use DeformableMirrorValues::{Applied, Demanded, EngineeringOffset, Residual};
    let id = || view.id().to_owned();
    [
        (!view.has_dm_panels() || view.has_dm_product_panel(Demanded))
            .then(|| PanelTab::View(id())),
        view.has_dm_product_panel(Applied)
            .then(|| PanelTab::DmApplied(id())),
        view.has_dm_product_panel(EngineeringOffset)
            .then(|| PanelTab::DmOffset(id())),
        view.has_dm_shape_control_panel()
            .then(|| PanelTab::DmControl(id())),
        view.has_dm_product_panel(Residual)
            .then(|| PanelTab::DmResidual(id())),
    ]
    .into_iter()
    .flatten()
    .chain((1..=view.copy_count()).map(|i| instance_tab(view.id(), i)))
}

/// Closed panel registry, shared by menus, navigation and the browser fixture.
pub fn panel_choices(views: &[ViewPanel]) -> Vec<(PanelTab, String)> {
    crate::workspace_navigation::built_in_tabs()
        .chain(views.iter().flat_map(view_tabs))
        .map(|tab| {
            let title = tab.title(views);
            (tab, title)
        })
        .collect()
}

impl WorkspaceState {
    pub fn is_supported(&self) -> bool {
        self.schema_version == WORKSPACE_SCHEMA_VERSION
    }

    pub fn layout_notice(&self) -> Option<String> {
        self.tiles.is_none().then(|| {
            "Saved workspace has no panel layout. Using the default panel layout and keeping compatible display settings.".into()
        })
    }

    pub fn capture(
        views: &[ViewPanel],
        tiles: &TileWorkspace,
        update_rate: Duration,
        show_source_control_tooltips: bool,
        settings_layout: &SettingsLayout,
    ) -> Self {
        Self {
            profiles: Default::default(),
            schema_version: WORKSPACE_SCHEMA_VERSION,
            view_kinds: configured_view_kinds(views),
            copies: views
                .iter()
                .filter(|v| v.copy_count() > 0)
                .map(|v| (v.id().to_owned(), v.saved_displays()))
                .collect(),
            view_presentations: views
                .iter()
                .filter_map(|view| {
                    view.presentation()
                        .map(|presentation| (view.id().to_owned(), presentation))
                })
                .collect(),
            update_rate_millis: update_rate.as_millis() as u64,
            show_source_control_tooltips,
            settings_layout: settings_layout.clone(),
            tiles: Some(tiles.capture()),
            fits_presentation: None,
        }
    }
}

pub fn configured_view_kinds(views: &[ViewPanel]) -> BTreeMap<String, String> {
    views
        .iter()
        .map(|view| (view.id().to_owned(), view.kind().to_owned()))
        .collect()
}

/// Initial visibility for both hosts before applying a saved workspace.
/// Keep the configured image focus, with Session as the initial general panel.
pub fn default_workspace(views: &[ViewPanel]) -> TileWorkspace {
    let choices = panel_choices(views);
    let open_views: HashSet<_> = views
        .iter()
        .filter(|view| view.open_on_start())
        .filter_map(|view| view_tabs(view).next())
        .collect();
    let mut workspace = TileWorkspace::with_visibility(&choices, views, |tab| {
        matches!(
            tab,
            PanelTab::Graph | PanelTab::RtcSession | PanelTab::FitsInspection
        ) || open_views.contains(tab)
    });
    if workspace.selected_target() == Some(PanelTab::Graph) {
        workspace.reveal(&PanelTab::RtcSession);
    }
    workspace
}

/// Restore compatible display preferences independently of panel geometry.
pub fn restore_workspace(
    views: &mut Vec<ViewPanel>,
    fits: &mut crate::fits_inspection::FitsInspectionPanel,
    workspace: Option<&WorkspaceState>,
) -> (Duration, bool, SettingsLayout) {
    let Some(workspace) = workspace.filter(|state| state.is_supported()) else {
        return (
            DEFAULT_OBSERVATION_UPDATE_RATE,
            true,
            SettingsLayout::default(),
        );
    };
    for (id, presentation) in &workspace.view_presentations {
        if let ViewPresentation::TimeSeries { display, .. } = presentation
            && let Some(chart) = ViewPanel::restore_runtime_chart(id, display)
            && !views.iter().any(|view| view.id() == id)
        {
            views.push(chart);
        }
    }
    for view in views {
        if !view.is_runtime_chart()
            && workspace
                .view_kinds
                .get(view.id())
                .is_some_and(|kind| kind == view.kind())
            && let Some(presentation) = workspace.view_presentations.get(view.id())
            && view.restore_presentation(presentation)
            && let Some(copies) = workspace.copies.get(view.id())
        {
            view.restore_displays(copies);
        }
    }
    let update_rate = if (MINIMUM_UPDATE_RATE_MILLIS..=MAXIMUM_UPDATE_RATE_MILLIS)
        .contains(&workspace.update_rate_millis)
    {
        Duration::from_millis(workspace.update_rate_millis)
    } else {
        DEFAULT_OBSERVATION_UPDATE_RATE
    };
    let mut settings = workspace.settings_layout.clone();
    settings.normalize();
    if let Some(presentation) = &workspace.fits_presentation {
        fits.restore_presentation(presentation);
    }
    (
        update_rate,
        workspace.show_source_control_tooltips,
        settings,
    )
}

/// Restore layout only for views whose saved identity and kind still match.
pub fn restore_tiles(
    tiles: &mut TileWorkspace,
    saved: SavedTileWorkspace,
    views: &[ViewPanel],
    saved_kinds: &BTreeMap<String, String>,
) {
    // The browser can restore presentation state after constructing the tile registry.
    for view in views {
        if view.is_runtime_chart() {
            tiles.register(PanelTab::View(view.id().into()));
        }
        for index in 1..=view.copy_count() {
            tiles.register(instance_tab(view.id(), index));
        }
    }
    tiles.restore(saved, |tab| match tab.route() {
        PanelRoute::View(id, _) => views.iter().any(|view| {
            view.id() == id && saved_kinds.get(id).is_some_and(|kind| kind == view.kind())
        }),
        _ => true,
    });
}

/// Preview changes never replace or reset panel visibility and geometry.
pub fn configure_preview_panels(views: &mut [ViewPanel], enabled: bool) {
    for view in views {
        view.set_panel_preview(enabled);
    }
}

pub fn replace_view_panels(current: &mut Vec<ViewPanel>, mut next: Vec<ViewPanel>) {
    let previous: HashMap<_, _> = current.iter().map(|view| (view.id(), view)).collect();
    for view in &mut next {
        if let Some(old) = previous.get(view.id()) {
            view.restore_from(old);
        }
    }
    // Rebuild local charts without carrying samples or a live binding across
    // configuration reloads. Authored IDs always take precedence.
    for view in current.iter().filter(|v| v.is_runtime_chart()) {
        if !next.iter().any(|v| v.id() == view.id())
            && let Some(ViewPresentation::TimeSeries { display, .. }) = view.presentation()
            && let Some(chart) = ViewPanel::restore_runtime_chart(view.id(), &display)
        {
            next.push(chart);
        }
    }
    *current = next;
}

#[cfg(test)]
mod tests;
