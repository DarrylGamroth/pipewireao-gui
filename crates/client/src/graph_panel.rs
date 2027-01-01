//! Observed PipeWire topology, node diagnostics and advertised engineering controls.

mod blocks;
mod details;
mod selection;
mod topology;
mod visibility;
use selection::Selection;

use egui;

use crate::settings_search::Section;
use crate::{
    client::{ClientIntent, ClientSnapshot, NodeIdentity, NodeSnapshot, PortObservation},
    property_editor::PropertyEditor,
    rtc::RtcSnapshot,
    view_panel::{
        PanelContent, RtcGraphControlsPanel, RtcPanelAction, ViewPanelOptions,
        layout::{
            PanelArea, settings_checkbox, settings_combo, settings_value, show_panel_content,
            show_settings_grid,
        },
    },
};

/// Verified RTC context for declared graph controls on this PipeWire connection.
pub struct GraphRtcControls<'a> {
    /// Current observations from the selected native RTC session.
    pub snapshot: &'a RtcSnapshot,
    /// Exact configured RTC graph targets; display labels are not identifiers.
    pub graphs: &'a [String],
    /// The verified RTC session and PipeWire remote are the same current session.
    pub session_matches: bool,
    /// Explicit operator actions, dispatched by the application's RTC client.
    pub actions: &'a mut Vec<RtcPanelAction>,
    /// Shared owner of immediate edits and the separate transaction builder.
    pub panel: &'a mut RtcGraphControlsPanel,
}

#[derive(Default)]
struct ProfileDisplay {
    frame_notice: Option<&'static str>,
    waterfall: crate::profiling::Waterfall,
    inspection: crate::profiling::Inspection,
    latency_window: crate::profiling::LatencyWindow,
}

#[derive(Default)]
pub struct GraphPanel {
    panels: std::collections::BTreeMap<crate::profiling::ProfileView, ProfileDisplay>,

    selection: Option<Selection>,
    property_filter: String,
    visibility: visibility::Visibility,
    connected_ports_only: bool,
    filter_graphs: crate::filter_graph::GraphExpansion,
    layout_cache: topology::Cache,
    property_editor: PropertyEditor,
    port_observation: Option<PortObservation>,
    port_inspector_notice: Option<&'static str>,
    port_menu_opened: bool,
    engineering_access: Option<bool>,
    engineering_access_request: Option<bool>,
}

impl ProfileDisplay {
    fn settings(&mut self, ui: &mut egui::Ui, snapshot: &ClientSnapshot) {
        use crate::profiling::ProfileSetting;
        let view = self.inspection.view;
        for title in ProfileSetting::SECTIONS {
            let settings: Vec<_> = self
                .inspection
                .settings()
                .into_iter()
                .filter(|f| f.section() == title)
                .collect();
            if settings.is_empty() {
                continue;
            }
            Section::new(title)
            .keywords(
                "Capture above Compare with median frame Colormap Hide percentiles Measurement Compare History Latency axis Color scale Side histogram Frame rate Event markers Overlay WFS statistics Window Bin width Async Trace type Source Range view Summary Breakdown Period Line color width Add remove",
            )
            .id_salt(("profiler-display", view, title))
            .default_open(true)
            .show(ui, |ui| {
                show_settings_grid(ui, ("profile-options", view,title), |ui| {
                    for field in settings {
                        if field.removes_line() {
                            let remove = ui.button(field.label()).clicked();
                            ui.end_row();
                            if remove {
                                field.apply(0, "", &mut self.inspection, &mut self.latency_window);
                                break;
                            }
                            continue;
                        }
                        let data = self.inspection.data(snapshot);
                        let (current, choices) = field.choices(
                            &self.inspection,
                            self.latency_window,
                            data.map_or(snapshot.monitor.as_ref(), |(_, _, m)| m),
                            data.map(|(p, _, _)| p),
                        );
                        let mut selected = current;
                        if field.checkbox() {
                            let mut enabled = current != 0;
                            settings_checkbox(ui, &mut enabled, &field.label());
                            selected = enabled as usize;
                        } else {
                            let label = ui.label(field.label());
                            if choices.len() < 2 {
                                settings_value(
                                    ui,
                                    choices.first().map_or("Waiting for source", String::as_str),
                                );
                            } else {
                                settings_combo(
                                    ui,
                                    egui::ComboBox::from_id_salt(field)
                                        .truncate()
                                        .selected_text(&choices[current]),
                                    |ui| {
                                        for (i, option) in choices.iter().enumerate().skip(usize::from(field.adds_line())) {
                                            ui.selectable_value(&mut selected, i, option);
                                        }
                                    },
                                )
                                .labelled_by(label.id);
                            }
                            ui.end_row();
                        }
                        if selected != current {
                            field.apply(
                                selected,
                                &choices[selected],
                                &mut self.inspection,
                                &mut self.latency_window,
                            );
                            if matches!(field, ProfileSetting::Trace | ProfileSetting::Source) {
                                self.waterfall = Default::default();
                            }
                        }
                    }
                });
            });
        }
        if let Some((_, _, monitor)) = self.inspection.data(snapshot) {
            let exports = crate::profiling::ProfileExport::ALL
                .into_iter()
                .filter(|e| e.available(&self.inspection, monitor));
            for export in exports {
                if ui
                    .add_enabled(
                        crate::export::available(ui.ctx()),
                        egui::Button::new(format!("Export {}", export.label())),
                    )
                    .clicked()
                {
                    match export.text(&self.inspection, monitor) {
                        Ok(text) => crate::export::queue_text(ui.ctx(), export.filename(), text),
                        Err(e) => crate::export::finish(ui.ctx(), e),
                    }
                }
            }
            crate::export::show_status(ui);
        }
    }

    fn show_selected_frame(&mut self, ui: &mut egui::Ui) {
        let Some(pick) = self.inspection.selection.as_mut() else {
            return;
        };
        ui.separator();
        ui.horizontal(|ui| {
            ui.strong("Waterfall");
            if ui
                .add_enabled(pick.index > 0, egui::Button::new("Previous"))
                .clicked()
            {
                self.waterfall.fit();
                pick.select(pick.index - 1);
                ui.ctx().request_repaint();
            }
            if ui
                .add_enabled(pick.index + 1 < pick.count(), egui::Button::new("Next"))
                .clicked()
            {
                self.waterfall.fit();
                pick.select(pick.index + 1);
                ui.ctx().request_repaint();
            }
            self.waterfall.comparison =
                self.inspection.compare.then(|| pick.comparison()).flatten();
            if self.inspection.compare {
                ui.label(self.waterfall.comparison.as_ref().map_or_else(
                    || "No reference".into(),
                    |c| format!("Δ vs median frame #{}", c.frame),
                ));
            }
            ui.add(egui::Label::new(egui::RichText::new(pick.status()).monospace()).truncate())
                .on_hover_text(format!(
                    "{}\nLongest latency first. Only retained frame traces can be opened.",
                    pick.status()
                ));
        });
        self.waterfall.show(ui, &pick.capture);
    }

    fn show(&mut self, ui: &mut egui::Ui, snapshot: &ClientSnapshot) {
        use crate::profiling::{LatencyWindow, ProfileView};
        self.waterfall.show_breakdown = self.inspection.show_breakdown;
        let Some((profile, windows, monitor)) = self.inspection.data(snapshot) else {
            return;
        };
        if !profile.notice.is_empty() {
            ui.label(&profile.notice);
            return;
        }
        let trace = self.inspection.trace;
        match self.inspection.view {
            ProfileView::Percentiles => monitor.show_percentiles(ui, profile, &self.inspection),
            ProfileView::Overview | ProfileView::Histogram => {
                let window = if windows.available() {
                    self.latency_window
                } else {
                    LatencyWindow::SinceReset
                };
                let selected = windows.select(profile, window);
                if self.inspection.view == ProfileView::Overview {
                    let mut range = self.inspection.heat_range;
                    if let Some(result) =
                        monitor.overview(ui, selected, &self.inspection, window, &mut range)
                    {
                        self.frame_notice = result.as_ref().err().copied();
                        if let Ok(selection) = result {
                            self.inspection.pin_frame(snapshot, selection);
                            self.waterfall = Default::default();
                            ui.ctx().request_repaint();
                            return;
                        }
                    }
                    if range.is_some() && !self.inspection.paused() {
                        self.inspection.toggle(snapshot);
                    }
                    self.inspection.heat_range = range;
                    self.show_selected_frame(ui);
                } else {
                    selected.show_histogram(ui, window, self.inspection.show_async)
                }
            }
            ProfileView::Scheduling => {
                monitor.scheduling(ui, self.inspection.show_async);
            }
            ProfileView::Trace | ProfileView::Controller => {
                let (source, capture) = monitor.capture(trace, self.inspection.source);
                if let Some(c) = capture {
                    if self.inspection.view == ProfileView::Controller {
                        self.waterfall.show_replays(ui, c);
                    } else {
                        self.waterfall.show(ui, c);
                    }
                    if self.waterfall.timeline.selecting() && !self.inspection.paused() {
                        self.inspection.toggle(snapshot);
                    }
                } else {
                    ui.label(trace.waiting());
                }
                self.inspection.source = source;
            }
        }
    }
}

impl GraphPanel {
    pub fn profile_preferences(&self) -> crate::profiling::ProfilePreferences {
        self.panels
            .iter()
            .map(|(&view, p)| (view, p.inspection.save_display(p.latency_window)))
            .collect()
    }

    pub fn restore_profiles(&mut self, profiles: &crate::profiling::ProfilePreferences) {
        for (&view, saved) in profiles {
            let pane = self.profiler(view);
            pane.latency_window = pane.inspection.restore_display(saved);
        }
    }
    pub fn set_colormaps(&mut self, catalog: &crate::operator_view::ColormapCatalog) {
        self.profiler(crate::profiling::ProfileView::Overview)
            .inspection
            .heat
            .set_colormaps(catalog);
    }

    fn profiler(&mut self, view: crate::profiling::ProfileView) -> &mut ProfileDisplay {
        self.panels.entry(view).or_insert_with(|| ProfileDisplay {
            inspection: crate::profiling::Inspection::for_panel(view),
            ..Default::default()
        })
    }
    fn collection_settings(
        ui: &mut egui::Ui,
        snapshot: &ClientSnapshot,
        intents: &mut Vec<ClientIntent>,
    ) {
        use crate::profiling::ProfileMode;
        let current = snapshot.profile.as_ref().map(|p| p.mode);
        let connected = snapshot.connection_status == crate::client::ConnectionStatus::Connected;
        Section::new("Workspace profiling")
            .keywords("Collection Latency only PipeWire cycles Detailed tracing Stop profiling")
            .id_salt("workspace-profiling")
            .default_open(true)
            .show(ui, |ui| {
                ui.weak("Shared by all profiling panels");
                let help = |mode| match mode {
                    ProfileMode::Latency => "Monitor WFS to command latency. Release cycle and trace collection.",
                    ProfileMode::Cycles => "Collect scheduling delays, processing times and xruns.",
                    ProfileMode::Frames => "Collect WFS frames, callback scheduling and controller stages without graph-wide cycle profiling.",
                    ProfileMode::Trace => "Collect detailed traces and PipeWire cycles for all nodes.",
                };
                let mut selected = current;
                ui.add_enabled_ui(connected, |ui| {
                    show_settings_grid(ui, "workspace-profiling-grid", |ui| {
                        let label = ui.label("Collection");
                        settings_combo(
                            ui,
                            egui::ComboBox::from_id_salt("collection-mode")
                                .truncate()
                                .selected_text(selected.map_or("Off", ProfileMode::label)),
                            |ui| {
                                ui.selectable_value(&mut selected, None, "Off").on_hover_text("Stop collection for this workspace");
                                for mode in ProfileMode::ALL {
                                    ui.selectable_value(&mut selected, Some(mode), mode.label())
                                        .on_hover_text(help(mode));
                                }
                            },
                        )
                        .labelled_by(label.id)
                        .on_hover_text(selected.map_or("Choose a collection mode", help));
                        ui.end_row();
                    });
                });
                if selected != current {
                    intents.push(ClientIntent::Profile(selected));
                }
            });
    }

    pub(crate) fn profiler_settings(
        &mut self,
        ui: &mut egui::Ui,
        snapshot: &ClientSnapshot,
        intents: &mut Vec<ClientIntent>,
        view: crate::profiling::ProfileView,
    ) {
        Self::collection_settings(ui, snapshot, intents);
        self.profiler(view).settings(ui, snapshot);
        ui.separator();
        ui.label(view.description());
        if let Some((profile, _, _)) = self.profiler(view).inspection.data(snapshot)
            && profile.collection_counters().next().is_some()
        {
            Section::new("Profile data quality")
                .keywords("Gaps Omitted Async")
                .id_salt(("profile-counters", view))
                .default_open(false)
                .show(ui, |ui| {
                    ui.weak(
                        "Profiler records only. See WFS statistics for late or missing commands.",
                    );
                    show_settings_grid(ui, ("profile-health", view), |ui| {
                        for (label, n, help) in profile.collection_counters() {
                            ui.label(label).on_hover_text(help);
                            ui.monospace(n.to_string());
                            ui.end_row();
                        }
                    })
                });
        }
    }

    pub(crate) fn show_profiler(
        &mut self,
        ui: &mut egui::Ui,
        snapshot: &ClientSnapshot,
        view: crate::profiling::ProfileView,
    ) {
        ui.set_max_width(ui.available_width().min(ui.clip_rect().width()));
        let live = snapshot.profile.as_deref();
        if !live.is_some_and(|p| view.available(p.mode)) {
            ui.label(view.description());
            let connected =
                snapshot.connection_status == crate::client::ConnectionStatus::Connected;
            if !connected {
                ui.weak("Connect to PipeWire to start profiling.");
            } else {
                ui.weak(format!(
                    "Settings / Workspace profiling / Collection / {}",
                    view.collection(live.map(|p| p.mode)).label()
                ));
            }
            return;
        }
        ui.horizontal(|ui| {
            let pane = self.profiler(view);
            if ui
                .add_sized(
                    [68., ui.spacing().interact_size.y],
                    egui::Button::new(if pane.inspection.paused() {
                        "Resume"
                    } else {
                        "Freeze"
                    }),
                )
                .clicked()
            {
                if pane.inspection.paused() {
                    pane.waterfall.fit();
                }
                pane.frame_notice = None;
                pane.inspection.toggle(snapshot);
            }
            if pane.inspection.selection.is_some() && ui.button("Clear frame").clicked() {
                pane.inspection.selection = None;
                pane.waterfall.fit();
            }
            if pane.inspection.heat_range.is_some() && ui.button("Clear range").clicked() {
                pane.inspection.heat_range = None;
            }
            let context = match view {
                crate::profiling::ProfileView::Overview
                | crate::profiling::ProfileView::Histogram => {
                    let w = if snapshot.latency_windows.available() {
                        pane.latency_window
                    } else {
                        Default::default()
                    };
                    let status = live.and_then(|p| pane.inspection.capture_status(p.mode));
                    Some(status.map_or_else(
                        || format!("WFS statistics · {}", w.label()),
                        |s| format!("{} · {s}", w.label()),
                    ))
                }
                crate::profiling::ProfileView::Trace
                | crate::profiling::ProfileView::Controller => {
                    let state = if pane.inspection.selection.is_some() {
                        "Pinned"
                    } else if pane.inspection.paused() {
                        "Frozen"
                    } else {
                        "Live"
                    };
                    Some(format!("{state} · {}", pane.inspection.trace.label()))
                }
                _ => None,
            };
            if let Some(message) = self.profiler(view).frame_notice {
                ui.label(message);
            }
            if let Some(text) = context {
                ui.add(egui::Label::new(text).truncate());
            }
        });
        ui.push_id(view, |ui| self.profiler(view).show(ui, snapshot));
    }

    /// Present connection-scoped direct controls only when supported by the host.
    /// `requested` is separate from the acknowledged access used to enable edits.
    pub fn set_engineering_access(&mut self, requested: Option<bool>) {
        self.engineering_access = requested;
        if requested.is_none() {
            self.engineering_access_request = None;
        }
    }

    /// Take a deliberate operator opt-in; the host owns admission and acknowledgement.
    pub fn take_engineering_access_request(&mut self) -> Option<bool> {
        self.engineering_access_request.take()
    }

    /// Drain the operator's port-view action after the workspace render borrow ends.
    pub fn take_port_observation(&mut self) -> Option<PortObservation> {
        self.port_observation.take()
    }
    /// Show the outcome of a graph-port action in the graph panel.
    pub fn set_port_inspector_notice(&mut self, notice: Option<&'static str>) {
        self.port_inspector_notice = notice;
    }

    /// Whether a port handled the secondary click in the latest graph display.
    pub fn port_menu_opened(&self) -> bool {
        self.port_menu_opened
    }

    pub fn update(&mut self, snapshot: &ClientSnapshot) {
        for pane in self.panels.values_mut() {
            let frozen = pane.inspection.paused();
            pane.inspection.reconcile(snapshot);
            if frozen != pane.inspection.paused() {
                pane.waterfall.fit();
            }
        }
        if self
            .selection
            .is_some_and(|selection| !selection.is_current(snapshot))
        {
            self.selection = None;
            self.property_editor.clear();
        }
        if self.selection.is_none() {
            let blocks = blocks::blocks(snapshot);
            let categories = visibility::categories(snapshot, &blocks);
            self.selection = snapshot.nodes.iter().find_map(|node| {
                node.identity
                    .filter(|identity| self.visibility.includes(categories[&identity.object_id]))
                    .map(Selection::Node)
            });
        }
    }

    /// Current connection-local inspector selection, cleared on source replacement.
    pub fn selected_node(&self) -> Option<NodeIdentity> {
        self.selection.and_then(Selection::node)
    }

    pub fn show(&mut self, ui: &mut egui::Ui, snapshot: &ClientSnapshot) {
        self.show_content(
            ui,
            snapshot,
            ViewPanelOptions {
                show_tooltips: true,
                direct_engineering_access: false,
                content: PanelContent::Combined,
            },
            &mut Vec::new(),
        );
    }

    pub fn show_content(
        &mut self,
        ui: &mut egui::Ui,
        snapshot: &ClientSnapshot,
        options: ViewPanelOptions,
        intents: &mut Vec<ClientIntent>,
    ) {
        self.show_content_with_rtc(ui, snapshot, options, intents, None);
    }

    /// Render graph controls through the selected RTC for explicitly declared graphs.
    pub fn show_content_with_rtc(
        &mut self,
        ui: &mut egui::Ui,
        snapshot: &ClientSnapshot,
        options: ViewPanelOptions,
        intents: &mut Vec<ClientIntent>,
        mut rtc: Option<GraphRtcControls<'_>>,
    ) {
        self.update(snapshot);
        if let Some(controls) = &rtc {
            self.filter_graphs
                .sync(snapshot, controls.snapshot, controls.session_matches);
        } else {
            self.filter_graphs = Default::default();
        }
        show_panel_content(
            ui,
            egui::vec2(900.0, 600.0),
            options.content,
            egui::Id::unique("pipewire-graph-content"),
            |area, ui| match area {
                PanelArea::Display => self.show_display(ui, snapshot, intents),
                PanelArea::Settings => {
                    self.show_settings(ui, snapshot, options, intents, rtc.as_mut())
                }
            },
        );
    }

    fn visible_blocks<'a>(&self, snapshot: &'a ClientSnapshot) -> Vec<blocks::Block<'a>> {
        let blocks = blocks::blocks(snapshot);
        let categories = visibility::categories(snapshot, &blocks);
        let shown = blocks
            .into_iter()
            .filter(|block| {
                self.visibility
                    .includes(categories[&block.primary().object_id()])
            })
            .collect();
        if self.visibility.all_nodes {
            shown
        } else {
            blocks::group_clients(snapshot, shown)
        }
    }

    fn show_display(
        &mut self,
        ui: &mut egui::Ui,
        snapshot: &ClientSnapshot,
        _intents: &mut Vec<ClientIntent>,
    ) {
        self.port_menu_opened = false;
        let shown = self.visible_blocks(snapshot);
        let shown_nodes = shown
            .iter()
            .flat_map(|block| block.nodes().map(NodeSnapshot::object_id))
            .collect::<std::collections::BTreeSet<_>>();
        let shown_links = snapshot
            .links
            .iter()
            .filter(|link| {
                shown_nodes.contains(&link.output_node_id)
                    && shown_nodes.contains(&link.input_node_id)
            })
            .count();
        crate::view_panel::layout::show_panel_header(ui, "PipeWire graph", |ui| {
            ui.weak(format!(
                "{} of {} nodes · {} of {} links",
                shown_nodes.len(), snapshot.nodes.len(), shown_links, snapshot.links.len()
            )).on_hover_text(
                "Read-only topology. Filtered nodes and links remain active. RTC lifecycle is shown in Session."
            );
        });
        if let Some(notice) = self.port_inspector_notice {
            ui.colored_label(ui.visuals().warn_fg_color, notice);
        }

        if snapshot.nodes.is_empty() {
            ui.label(match snapshot.connection_status {
                crate::client::ConnectionStatus::Disconnected => {
                    "Select a running session to view its graph."
                }
                crate::client::ConnectionStatus::Connecting => "Connecting to PipeWire…",
                crate::client::ConnectionStatus::Connected => "Waiting for PipeWire nodes…",
            });
            return;
        }

        let previous = self.selected_node();
        let port_menu_opened = topology::show(
            ui,
            snapshot,
            &shown,
            &mut self.selection,
            &mut self.port_observation,
            egui::Id::unique((
                "pipewire-topology-scroll",
                self.visibility.all_nodes,
                self.visibility.observation,
                self.visibility.infrastructure,
                self.connected_ports_only,
            )),
            !self.connected_ports_only,
            &mut self.layout_cache,
            &mut self.filter_graphs,
        );
        self.port_menu_opened = port_menu_opened;
        if self.selected_node() != previous {
            self.property_editor.clear();
        }
    }

    fn show_settings(
        &mut self,
        ui: &mut egui::Ui,
        snapshot: &ClientSnapshot,
        options: ViewPanelOptions,
        intents: &mut Vec<ClientIntent>,
        mut rtc: Option<&mut GraphRtcControls<'_>>,
    ) {
        egui::ScrollArea::vertical()
            .id_salt("pipewire-graph-controls")
            .show(ui, |ui| {
                Section::new("Display").keywords("View All nodes Processing flow Observation branches Control and drivers Connected ports only")
                    .id_salt("pipewire-graph-display")
                    .default_open(true)
                    .show(ui, |ui| {
                        show_settings_grid(ui, "pipewire-graph-display-grid", |ui| {
                            let label = ui.label("View");
                            egui::ComboBox::from_id_salt("pipewire-graph-view")
                                .truncate()
                                .selected_text(if self.visibility.all_nodes { "All nodes" } else { "Processing flow" })
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(&mut self.visibility.all_nodes, false, "Processing flow");
                                    ui.selectable_value(&mut self.visibility.all_nodes, true, "All nodes");
                                }).response.labelled_by(label.id);
                            ui.end_row();
                            if !self.visibility.all_nodes {
                                settings_checkbox(ui, &mut self.visibility.observation, "Observation branches");
                                settings_checkbox(ui, &mut self.visibility.infrastructure, "Control and drivers");
                            }
                            settings_checkbox(ui, &mut self.connected_ports_only, "Connected ports only");
                        });
                    });
                let stage = if let Some(Selection::Node(id)) = self.selection
                    && let Some((owner, index)) = self.filter_graphs.selected_stage
                    && id == owner
                    && let Some(node) = snapshot.nodes.iter().find(|n| n.identity == Some(id))
                    && let Some(info) = self.filter_graphs.view(node).filter(|d| d.expanded)
                    && let Some(stage) = info.graph.nodes.get(index)
                    && let Some(context) = rtc.as_ref()
                {
                    details::show_stage(ui, node, info, index, context.snapshot);
                    Some(stage.name.as_str())
                } else { None };
                let selected_node = match self.selection {
                    Some(Selection::Node(identity)) => snapshot.nodes.iter().find(|node| node.identity == Some(identity) && node.has_controls),
                    _ => None,
                };
                let rtc_node = selected_node.filter(|node| rtc.as_ref().is_some_and(|context| context.graphs.contains(&node.name)));
                if let Some(node) = rtc_node {
                    let identity = node.identity.unwrap();
                    let scoped = snapshot.graph_controls_for(identity, stage);
                    let controls = scoped.as_deref();
                    Section::new("Controls").keywords("Advertised properties Visibility")
                        .matching_child(self.property_editor.matches_settings(ui, controls))
                        .id_salt(("pipewire-graph-controls-section", identity))
                        .default_open(false)
                        .show(ui, |ui| {
                            let context = rtc.as_mut().unwrap();
                            context.panel.properties.show_single(
                                ui,
                                &mut self.property_editor,
                                controls,
                                options.show_tooltips,
                                &node.name,
                                crate::property_editor::rtc_controls::RtcPropertySession {
                                    snapshot: context.snapshot,
                                    matches: context.session_matches && snapshot.nodes.iter().filter(|candidate| candidate.name == node.name).count() == 1,
                                    actions: context.actions,
                                },
                            );
                        })
                        .map(|section| section.header_response.on_hover_text("Advertised properties of the selected graph or filter stage. Edits use the selected session when editing finishes."));
                }
                if self.engineering_access.is_some() || (selected_node.is_some() && rtc_node.is_none()) {
                    Section::new("Advanced").keywords("Enable direct PipeWire controls Direct node properties Visibility")
                        .matching_child(self.property_editor.matches_settings(ui, selected_node.filter(|_| rtc_node.is_none()).and_then(|node| snapshot.controls_for(node.identity.unwrap()))))
                        .id_salt("pipewire-graph-advanced")
                        .show(ui, |ui| {
                            if snapshot.connection_status == crate::client::ConnectionStatus::Connected
                                && let Some(mut requested) = self.engineering_access
                            {
                                if ui.checkbox(&mut requested, "Enable direct PipeWire controls").changed() {
                                    self.engineering_access = Some(requested);
                                    self.engineering_access_request = Some(requested);
                                }
                                ui.weak("Allows direct node property writes and source commands outside RTC controls for this PipeWire connection.");
                                if requested && !options.direct_engineering_access {
                                    ui.weak("Awaiting direct-control acknowledgement.");
                                }
                            }
                            if let Some(node) = selected_node.filter(|_| rtc_node.is_none()) {
                                ui.strong("Direct node properties");
                                self.property_editor.show(
                                    ui,
                                    "pipewire-graph",
                                    snapshot.controls_for(node.identity.unwrap()),
                                    options.show_tooltips,
                                    options.direct_engineering_access,
                                    intents,
                                );
                            }
                        });
                }
                ui.separator();
                if matches!(self.selection, Some(Selection::Port(_) | Selection::Link(_))) {
                    details::show(ui, snapshot, &mut self.selection);
                } else {
                    Section::new("Node details").keywords("Node name Node ID Select a node Ports Connected links Properties Filter property names and values Object serial Connection generation Client ID Media class Media name State Device API Queue ID Link group Advertised controls").show(ui, |ui| self.show_node_inspector(ui, snapshot));
                }
            });
    }

    fn show_node_inspector(&mut self, ui: &mut egui::Ui, snapshot: &ClientSnapshot) {
        let selected_name = self
            .selected_node()
            .and_then(|identity| {
                snapshot
                    .nodes
                    .iter()
                    .find(|node| node.identity == Some(identity))
            })
            .map(blocks::node_name)
            .unwrap_or("Select a node");
        let mut selected = self.selected_node();
        show_settings_grid(ui, "pipewire-graph-inspector-node", |ui| {
            ui.label("Node");
            egui::ComboBox::from_id_salt("pipewire-graph-inspector-node-selector")
                .truncate()
                .selected_text(selected_name)
                .show_ui(ui, |ui| {
                    for node in snapshot.nodes.iter().filter(|node| node.identity.is_some()) {
                        ui.selectable_value(
                            &mut selected,
                            node.identity,
                            format!(
                                "{} · {} · {}",
                                blocks::node_name(node),
                                blocks::node_class(node),
                                node.state
                            ),
                        );
                    }
                });
            ui.end_row();
        });
        if selected != self.selected_node() {
            self.filter_graphs.selected_stage = None;
            self.selection = selected.map(Selection::Node);
            self.property_editor.clear();
            self.update(snapshot);
        }

        let Some(node) = self.selected_node().and_then(|identity| {
            snapshot
                .nodes
                .iter()
                .find(|node| node.identity == Some(identity))
        }) else {
            return;
        };

        show_node_details(ui, node);
        show_info_properties(ui, node, &mut self.property_filter);
        let port = show_ports(ui, snapshot, node);
        let selected = port.or(show_links(ui, snapshot, node));
        if let Some(selected) = selected {
            self.selection = Some(selected);
        }
    }
}

fn show_info_properties(ui: &mut egui::Ui, node: &NodeSnapshot, filter: &mut String) {
    ui.separator();
    ui.strong("PipeWire node-info properties");
    if node.info_properties.is_empty() {
        ui.weak("No node-info properties published.");
        return;
    }

    ui.add(
        egui::TextEdit::singleline(filter)
            .hint_text("Filter property names and values")
            .desired_width(f32::INFINITY),
    );
    let properties = node
        .info_properties
        .iter()
        .map(|(key, value)| (key, crate::property_display::digest(key, value)))
        .filter(|(key, value)| property_filter_matches(filter, key, value))
        .collect::<Vec<_>>();
    if properties.is_empty() {
        ui.weak("No matching node-info properties.");
        return;
    }

    egui::ScrollArea::vertical()
        .id_salt("pipewire-node-info-properties")
        .max_height(240.0)
        .show(ui, |ui| {
            show_settings_grid(ui, "pipewire-node-info-properties-grid", |ui| {
                for (key, value) in properties {
                    settings_value(ui, key);
                    settings_value(ui, &value);
                    ui.end_row();
                }
            });
        });
}

fn property_filter_matches(filter: &str, key: &str, value: &str) -> bool {
    let filter = filter.trim().to_lowercase();
    filter.is_empty()
        || key.to_lowercase().contains(&filter)
        || value.to_lowercase().contains(&filter)
}

fn show_node_details(ui: &mut egui::Ui, node: &NodeSnapshot) {
    ui.separator();
    show_settings_grid(ui, "pipewire-node-diagnostics", |ui| {
        let identity = node
            .identity
            .expect("the selected PipeWire node has an identity");
        settings_value(ui, "Node ID");
        settings_value(ui, &identity.object_id.to_string());
        ui.end_row();
        settings_value(ui, "Object serial");
        settings_value(
            ui,
            &identity
                .object_serial
                .map_or_else(|| "—".to_owned(), |serial| serial.to_string()),
        );
        ui.end_row();
        settings_value(ui, "Connection generation");
        settings_value(ui, &identity.connection_generation.0.to_string());
        ui.end_row();
        settings_value(ui, "Client ID");
        settings_value(
            ui,
            &node
                .client_id
                .map_or_else(|| "—".to_owned(), |client_id| client_id.to_string()),
        );
        ui.end_row();
        settings_value(ui, "Media class");
        settings_value(ui, &node.media_class);
        ui.end_row();
        settings_value(ui, "Media name");
        settings_value(ui, text_or_dash(&node.media_name));
        ui.end_row();
        settings_value(ui, "State");
        settings_value(ui, &node.state);
        ui.end_row();
        settings_value(ui, "Device API");
        settings_value(ui, text_or_dash(&node.device_api));
        ui.end_row();
        settings_value(ui, "Queue ID");
        settings_value(ui, text_or_dash(&node.queue_id));
        ui.end_row();
        settings_value(ui, "Link group");
        settings_value(ui, text_or_dash(&node.link_group));
        ui.end_row();
        settings_value(ui, "Advertised controls");
        settings_value(ui, if node.has_controls { "Yes" } else { "No" });
        ui.end_row();
    });
}

fn show_ports(
    ui: &mut egui::Ui,
    snapshot: &ClientSnapshot,
    node: &NodeSnapshot,
) -> Option<Selection> {
    let mut selected = None;
    ui.separator();
    ui.strong("Ports");
    let ports: Vec<_> = snapshot
        .ports
        .iter()
        .filter(|port| port.node_id == node.object_id())
        .collect();
    if ports.is_empty() {
        ui.weak("No ports published.");
    } else {
        egui::Grid::new(("pipewire-node-ports", node.object_id()))
            .striped(true)
            .show(ui, |ui| {
                for port in ports {
                    ui.monospace(port.id.to_string());
                    ui.label(format!("{:?}", port.direction));
                    if ui.link(&port.name).clicked() {
                        selected = Selection::port(snapshot, port.id);
                    }
                    ui.end_row();
                }
            });
    }
    selected
}

fn show_links(
    ui: &mut egui::Ui,
    snapshot: &ClientSnapshot,
    node: &NodeSnapshot,
) -> Option<Selection> {
    let mut selected = None;
    ui.separator();
    ui.strong("Links");
    let links: Vec<_> = snapshot
        .links
        .iter()
        .filter(|link| {
            link.output_node_id == node.object_id() || link.input_node_id == node.object_id()
        })
        .collect();
    if links.is_empty() {
        ui.weak("No links connected.");
    } else {
        egui::Grid::new(("pipewire-node-links", node.object_id()))
            .striped(true)
            .show(ui, |ui| {
                for link in links {
                    let output = node_label(snapshot, link.output_node_id);
                    let input = node_label(snapshot, link.input_node_id);
                    if ui.link(link.id.to_string()).clicked() {
                        selected = Selection::link(snapshot, link.id);
                    }
                    ui.label(format!(
                        "{output}:{} to {input}:{}",
                        link.output_port_id, link.input_port_id
                    ));
                    ui.label(&link.state);
                    ui.end_row();
                }
            });
    }
    selected
}

fn text_or_dash(value: &str) -> &str {
    if value.is_empty() { "—" } else { value }
}

fn node_label(snapshot: &ClientSnapshot, node_id: u64) -> String {
    snapshot
        .nodes
        .iter()
        .find(|node| node.object_id() == node_id)
        .map_or_else(
            || format!("node {node_id}"),
            |node| blocks::node_name(node).to_owned(),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::ConnectionGeneration;
    use crate::test_ui::HeadlessContext as _;

    fn node(generation: u64, object_id: u64, name: &str) -> NodeSnapshot {
        NodeSnapshot {
            identity: Some(NodeIdentity::new(
                ConnectionGeneration(generation),
                object_id,
            )),
            name: name.into(),
            ..NodeSnapshot::default()
        }
    }

    #[test]
    fn profiling_workspace_round_trip_preserves_display_only() {
        use crate::profiling::{
            HeatSetting, LatencyWindow, LineSetting, ProfileSetting::*, ProfileView::*,
        };
        let mut graph = GraphPanel::default();
        for (view, settings) in [
            (
                Overview,
                vec![
                    (Heat(HeatSetting::AddTrace), 1, "reconstruction"),
                    (Heat(HeatSetting::Bins(1)), 0, ""),
                    (Heat(HeatSetting::Palette), 0, ""),
                    (Capture, 1, ""),
                    (Compare, 1, ""),
                ],
            ),
            (
                Percentiles,
                vec![
                    (AddTrace, 1, "pdm-command"),
                    (Line(2, LineSetting::Color), 7, ""),
                    (Line(2, LineSetting::Width), 2, ""),
                ],
            ),
        ] {
            let pane = graph.profiler(view);
            pane.latency_window = LatencyWindow::TenSeconds;
            for (setting, i, name) in settings {
                setting.apply(i, name, &mut pane.inspection, &mut pane.latency_window);
            }
        }
        let json = serde_json::to_string(&graph.profile_preferences()).unwrap();
        let mut restored = GraphPanel::default();
        restored.restore_profiles(&serde_json::from_str(&json).unwrap());
        assert_eq!(
            json,
            serde_json::to_string(&restored.profile_preferences()).unwrap()
        );
        let pane = restored.profiler(Overview);
        assert_eq!(pane.inspection.heat.trace_count(), 2);
        assert_eq!(pane.inspection.heat_bin(1).micros(), 1);
        assert!(pane.inspection.compare);
        assert!(
            pane.inspection
                .capture_status(crate::profiling::ProfileMode::Frames)
                .is_none()
        );
        assert!(!pane.inspection.paused());
        assert_eq!(pane.latency_window, LatencyWindow::TenSeconds);
        let invalid = json
            .replace("\"history\":2", "\"history\":999")
            .replace("\"width\":2", "\"width\":999");
        let mut panel = GraphPanel::default();
        panel.restore_profiles(&serde_json::from_str(&invalid).unwrap());
        assert_eq!(panel.profiler(Overview).inspection.heat.trace_count(), 1);
        assert!(
            !panel
                .profiler(Percentiles)
                .inspection
                .settings()
                .contains(&RemoveTrace(2))
        );
    }

    #[test]
    fn profiler_sidebar_changes_only_the_selected_display() {
        use crate::profiling::ProfileView;
        use egui_kittest::{Harness, kittest::Queryable};
        let snapshot = ClientSnapshot {
            profile: Some(
                crate::profiling::Profile {
                    gaps: 5,
                    ..Default::default()
                }
                .into(),
            ),
            ..Default::default()
        };
        let mut h = Harness::builder()
            .with_size(egui::vec2(355., 980.))
            .build_ui_state(
                |ui, (graph, view): &mut (GraphPanel, ProfileView)| {
                    graph.profiler_settings(ui, &snapshot, &mut Vec::new(), *view)
                },
                (GraphPanel::default(), ProfileView::Overview),
            );
        for view in ProfileView::ALL {
            h.state_mut().1 = view;
            h.run_steps(3);
            h.get_by_label("Display");
            if view == ProfileView::Percentiles {
                h.get_by_label("Profile data quality").click();
                h.run_steps(6);
                h.get_by_label("Cycle gaps");
                assert!(h.query_by_label("Omitted records").is_none());
                h.get_by_role_and_label(egui::Role::ComboBox, "Add trace")
                    .click();
                h.run_steps(3);
                h.get_by_role_and_label(egui::Role::Button, "WFS to command")
                    .click();
                h.run_steps(3);
                h.get_by_label("Line 3 window");
                h.get_by_label("Remove line 2").click();
                h.run_steps(3);
                assert!(h.query_by_label("Line 3 window").is_none());
            }
            if view == ProfileView::Overview {
                h.get_by_role_and_label(egui::Role::ComboBox, "Bin width 1")
                    .click();
                h.run_steps(3);
                h.get_by_label("100 µs").click();
                h.run_steps(3);
                assert_eq!(
                    h.state().0.panels[&view].inspection.heat_bin(0).micros(),
                    100
                );
                h.get_by_label("Hide percentiles").click();
                h.run_steps(3);
                for n in 2..=3 {
                    h.get_by_role_and_label(egui::Role::ComboBox, "Add trace")
                        .click();
                    h.run_steps(3);
                    h.get_by_role_and_label(egui::Role::Button, "WFS to command")
                        .click();
                    h.run_steps(3);
                    assert_eq!(h.state().0.panels[&view].inspection.heat.trace_count(), n);
                }
                h.get_by_label("Remove trace 1").click();
                h.run_steps(3);
                assert_eq!(
                    h.state().0.panels[&view].inspection.heat_bin(0).micros(),
                    50
                );
            }
        }
    }

    #[test]
    fn workspace_profilers_require_explicit_collection_and_freeze_independently() {
        use crate::profiling::{Profile, ProfileMode, ProfileView};
        use egui_kittest::{Harness, kittest::Queryable};
        let mut h = Harness::builder()
            .with_size(egui::vec2(700., 460.))
            .build_ui_state(
                |ui,
                 (graph, snapshot, _, view): &mut (
                    GraphPanel,
                    ClientSnapshot,
                    Vec<ClientIntent>,
                    ProfileView,
                )| {
                    graph.show_profiler(ui, snapshot, *view);
                },
                (
                    GraphPanel::default(),
                    ClientSnapshot::default(),
                    Vec::new(),
                    ProfileView::Overview,
                ),
            );
        h.run_steps(2);
        h.get_by_label("Connect to PipeWire to start profiling.");
        h.state_mut().1.connection_status = crate::client::ConnectionStatus::Connected;
        for (view, expected) in [
            (ProfileView::Overview, ProfileMode::Latency),
            (ProfileView::Scheduling, ProfileMode::Cycles),
            (ProfileView::Controller, ProfileMode::Trace),
        ] {
            h.state_mut().3 = view;
            h.run_steps(2);
            assert!(h.state().2.is_empty());
            assert!(h.query_by_label(view.start_label()).is_none());
            h.get_by_label_contains(&format!("Collection / {}", expected.label()));
            h.state_mut().1.profile = Some(
                Profile {
                    mode: expected,
                    ..Default::default()
                }
                .into(),
            );
        }
        h.run_steps(2);
        h.get_by_label("Freeze").click();
        h.run_steps(2);
        h.state_mut().3 = ProfileView::Percentiles;
        h.run_steps(2);
        h.get_by_label("Freeze");
        assert!(
            h.state().0.panels[&ProfileView::Controller]
                .inspection
                .paused()
        );
        assert!(h.query_by_label("Stop profiling").is_none());
        assert!(h.query_by_label("Latency only").is_none());
        let mut h =
            Harness::builder()
                .with_size(egui::vec2(345., 560.))
                .build_ui_state(
                    |ui,
                     (graph, snapshot, intents): &mut (
                        GraphPanel,
                        ClientSnapshot,
                        Vec<ClientIntent>,
                    )| {
                        graph.profiler_settings(ui, snapshot, intents, ProfileView::Percentiles);
                    },
                    (
                        GraphPanel::default(),
                        ClientSnapshot {
                            connection_status: crate::client::ConnectionStatus::Connected,
                            ..Default::default()
                        },
                        vec![],
                    ),
                );
        h.run_steps(2);
        for (label, requested) in [
            ("Off", None),
            ("PipeWire cycles", Some(ProfileMode::Cycles)),
            ("Latency only", Some(ProfileMode::Latency)),
            ("Detailed tracing", Some(ProfileMode::Frames)),
            ("Tracing + cycles", Some(ProfileMode::Trace)),
        ] {
            h.get_by_role_and_label(egui::Role::ComboBox, "Collection")
                .click();
            h.run_steps(3);
            assert!(h.state().2.is_empty());
            h.get_by_label(label).click();
            h.run_steps(3);
            if let Some(expected) = requested {
                assert!(
                    matches!(h.state_mut().2.pop(), Some(ClientIntent::Profile(Some(mode))) if mode == expected)
                );
                h.state_mut().1.profile = Some(
                    Profile {
                        mode: expected,
                        ..Default::default()
                    }
                    .into(),
                );
                h.run_steps(3);
            }
            assert!(h.state().2.is_empty());
        }
        h.get_by_role_and_label(egui::Role::ComboBox, "Collection")
            .click();
        h.run_steps(3);
        h.get_by_label("Off").click();
        h.run_steps(2);
        assert!(matches!(
            h.state_mut().2.pop(),
            Some(ClientIntent::Profile(None))
        ));
    }

    #[test]
    fn graph_stays_on_topology_during_workspace_tracing() {
        use crate::profiling::{Profile, ProfileMode, ProfileView};
        use egui_kittest::{Harness, kittest::Queryable};
        let mut h = Harness::builder()
            .with_size(egui::vec2(610., 400.))
            .build_ui_state(
                |ui,
                 (graph, snapshot, intents, heatmap): &mut (
                    GraphPanel,
                    ClientSnapshot,
                    Vec<ClientIntent>,
                    bool,
                )| {
                    if *heatmap {
                        graph.show_profiler(ui, snapshot, ProfileView::Overview);
                    } else {
                        graph.show_display(ui, snapshot, intents);
                    }
                },
                (
                    GraphPanel::default(),
                    ClientSnapshot {
                        connection_status: crate::client::ConnectionStatus::Connected,
                        ..Default::default()
                    },
                    vec![],
                    false,
                ),
            );
        h.run_steps(3);
        for active in [false, true] {
            h.state_mut().1.profile = active.then(|| {
                Profile {
                    mode: ProfileMode::Frames,
                    ..Default::default()
                }
                .into()
            });
            for heatmap in [false, true] {
                h.state_mut().3 = heatmap;
                h.run_steps(3);
                for label in ["Profile", "Start waterfall", "Open waterfall"] {
                    assert!(h.query_by_label(label).is_none());
                }
                if !heatmap {
                    h.get_by_label("PipeWire graph");
                    assert!(h.query_by_label("Freeze").is_none());
                }
            }
        }
        assert!(h.state().2.is_empty());
    }

    #[test]
    fn port_and_link_details_navigate_to_the_observed_objects() {
        use crate::client::{LinkSnapshot, PortDirection, PortSnapshot};
        let mut snapshot = ClientSnapshot {
            connection_generation: Some(ConnectionGeneration(1)),
            nodes: vec![node(1, 10, "Source"), node(1, 11, "Sink")],
            ports: vec![
                PortSnapshot {
                    id: 20,
                    node_id: 10,
                    name: "samples".into(),
                    direction: PortDirection::Output,
                    object_serial: Some(120),
                },
                PortSnapshot {
                    id: 21,
                    node_id: 11,
                    name: "input".into(),
                    direction: PortDirection::Input,
                    object_serial: None,
                },
            ],
            links: vec![LinkSnapshot {
                id: 30,
                output_node_id: 10,
                output_port_id: 20,
                input_node_id: 11,
                input_port_id: 21,
                state: "active".into(),
                object_serial: Some(130),
            }],
            ..Default::default()
        };
        let context = egui::Context::default();
        context.global_style_mut(|style| style.animation_time = 0.0);
        let render = |snapshot: &ClientSnapshot, selection: &mut Option<Selection>, events| {
            context.run_test_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    egui::CentralPanel::default()
                        .show(ui, |ui| details::show(ui, snapshot, selection));
                },
            )
        };
        let position = |output: &egui::FullOutput, label: &str| {
            output
                .shapes
                .iter()
                .find_map(|shape| text_position(&shape.shape, label))
        };
        let click = |pos| {
            let mut events = vec![egui::Event::PointerMoved(pos)];
            events.extend([true, false].map(|pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            }));
            events
        };

        let mut selection = Selection::port(&snapshot, 20);
        render(&snapshot, &mut selection, vec![]);
        let output = render(&snapshot, &mut selection, vec![]);
        assert!(position(&output, "Port details").is_some());
        assert!(position(&output, "120").is_some());
        let link = position(&output, "30 · Source to Sink · active").unwrap();
        render(&snapshot, &mut selection, click(link));
        assert_eq!(selection, Selection::link(&snapshot, 30));
        let output = render(&snapshot, &mut selection, vec![]);
        assert!(position(&output, "Link details").is_some());
        assert!(position(&output, "130").is_some());
        let sink = position(&output, "input (21)").unwrap();
        render(&snapshot, &mut selection, click(sink));
        assert_eq!(selection, Selection::port(&snapshot, 21));

        snapshot.links.clear();
        let output = render(&snapshot, &mut selection, vec![]);
        assert!(
            position(
                &output,
                "No PipeWire links. Parameter data may be bound by the owner."
            )
            .is_some()
        );
        render(
            &snapshot,
            &mut selection,
            click(position(&output, "Sink").unwrap()),
        );
        assert_eq!(selection, snapshot.nodes[1].identity.map(Selection::Node));
    }

    #[test]
    fn unused_ports_are_visible_in_both_views_until_compact_mode_is_selected() {
        use crate::client::{PortDirection, PortSnapshot};
        let snapshot = ClientSnapshot {
            connection_generation: Some(ConnectionGeneration(1)),
            nodes: vec![node(1, 10, "endpoint")],
            ports: vec![PortSnapshot {
                id: 20,
                node_id: 10,
                name: "unused-output".into(),
                direction: PortDirection::Output,
                object_serial: Some(21),
            }],
            ..Default::default()
        };
        let mut panel = GraphPanel::default();
        let context = egui::Context::default();
        for all_nodes in [false, true] {
            panel.visibility.all_nodes = all_nodes;
            for compact in [false, true] {
                panel.connected_ports_only = compact;
                let output = context.run_test_ui(Default::default(), |ui| {
                    panel.show_content(
                        ui,
                        &snapshot,
                        ViewPanelOptions {
                            content: PanelContent::Display,
                            show_tooltips: false,
                            direct_engineering_access: false,
                        },
                        &mut Vec::new(),
                    );
                });
                let painted = output.shapes.iter().any(|shape| {
                    matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text() == "unused-output")
                });
                assert_eq!(
                    painted, !compact,
                    "all_nodes={all_nodes}, compact={compact}"
                );
            }
        }
    }

    #[test]
    fn processing_flow_groups_visible_endpoints_and_all_nodes_expands_them() {
        use crate::client::{PortDirection, PortSnapshot};
        use std::{collections::BTreeMap, sync::Arc};
        let mut snapshot = ClientSnapshot {
            connection_generation: Some(ConnectionGeneration(1)),
            nodes: vec![
                node(1, 10, "alpha"),
                node(1, 11, "beta"),
                node(1, 12, "hidden"),
            ],
            ports: vec![PortSnapshot {
                id: 21,
                node_id: 12,
                name: "in".into(),
                direction: PortDirection::Input,
                object_serial: None,
            }],
            ..Default::default()
        };
        for node in &mut snapshot.nodes {
            node.client_id = Some(91);
        }
        snapshot.nodes[2].info_properties =
            Arc::new(BTreeMap::from([("media.role".into(), "Analysis".into())]));
        let mut panel = GraphPanel::default();
        let flow = panel.visible_blocks(&snapshot);
        assert_eq!(flow.len(), 1);
        assert_eq!(
            flow[0]
                .nodes()
                .map(NodeSnapshot::object_id)
                .collect::<Vec<_>>(),
            vec![10, 11]
        );
        panel.visibility.observation = true;
        assert_eq!(panel.visible_blocks(&snapshot)[0].nodes().count(), 3);
        panel.visibility.all_nodes = true;
        let full = panel.visible_blocks(&snapshot);
        assert_eq!(full.len(), 3);
        assert!(
            full.iter()
                .all(|block| matches!(block, blocks::Block::Node(_)))
        );
        drop(full);
        for node in &mut snapshot.nodes[..2] {
            node.info_properties = Arc::new(BTreeMap::from([
                ("pipewireao.graph.group.id".into(), "explicit".into()),
                (
                    "pipewireao.graph.group.name".into(),
                    "Published group".into(),
                ),
                ("pipewireao.graph.group.class".into(), "Owner class".into()),
            ]));
        }
        for all_nodes in [false, true] {
            panel.visibility.all_nodes = all_nodes;
            let shown = panel.visible_blocks(&snapshot);
            let group = shown
                .iter()
                .find(|block| matches!(block, blocks::Block::Group { .. }))
                .unwrap();
            assert_eq!(group.name(), "Published group");
            assert_eq!(group.ids(), "10 / 11");
            assert!(
                shown
                    .iter()
                    .all(|block| !matches!(block, blocks::Block::Client { .. }))
            );
        }
    }

    #[test]
    fn selects_first_node() {
        let snapshot = ClientSnapshot {
            nodes: vec![
                node(1, 10, "controller"),
                NodeSnapshot {
                    media_class: "Video/Source".into(),
                    ..node(1, 11, "video-source")
                },
            ],
            ..ClientSnapshot::default()
        };
        let mut panel = GraphPanel::default();

        panel.update(&snapshot);

        assert_eq!(
            panel.selected_node(),
            Some(NodeIdentity::new(ConnectionGeneration(1), 10))
        );
    }

    #[test]
    fn selection_tracks_connection_generation() {
        let mut panel = GraphPanel::default();
        panel.update(&ClientSnapshot {
            nodes: vec![node(1, 10, "old source")],
            ..ClientSnapshot::default()
        });
        panel.update(&ClientSnapshot {
            nodes: vec![node(2, 10, "replacement source")],
            ..ClientSnapshot::default()
        });

        assert_eq!(
            panel.selected_node(),
            Some(NodeIdentity::new(ConnectionGeneration(2), 10))
        );
    }

    #[test]
    fn direct_controls_require_an_explicit_advanced_opt_in_and_host_acknowledgement() {
        let context = egui::Context::default();
        context.global_style_mut(|style| style.animation_time = 0.0);
        let mut panel = GraphPanel::default();
        let mut snapshot = ClientSnapshot {
            connection_status: crate::client::ConnectionStatus::Connected,
            ..Default::default()
        };
        panel.set_engineering_access(Some(false));
        let render = |panel: &mut GraphPanel, snapshot: &ClientSnapshot, events| {
            let mut intents = Vec::new();
            let output = context.run_test_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    panel.show_settings(
                        ui,
                        snapshot,
                        ViewPanelOptions {
                            show_tooltips: false,
                            direct_engineering_access: false,
                            content: PanelContent::Settings,
                        },
                        &mut intents,
                        None,
                    );
                },
            );
            assert!(
                intents.is_empty(),
                "opening settings and opting in never writes node properties"
            );
            output
        };
        let position = |output: &egui::FullOutput, label| {
            output
                .shapes
                .iter()
                .find_map(|shape| text_position(&shape.shape, label))
        };
        let click = |pos| {
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        };
        render(&mut panel, &snapshot, vec![]);
        let output = render(&mut panel, &snapshot, vec![]);
        assert!(position(&output, "Enable direct PipeWire controls").is_none());
        assert_eq!(panel.take_engineering_access_request(), None);
        let advanced = position(&output, "Advanced").unwrap();
        render(&mut panel, &snapshot, click(advanced));
        let output = render(&mut panel, &snapshot, vec![]);
        let checkbox = position(&output, "Enable direct PipeWire controls").unwrap();
        assert_eq!(
            panel.take_engineering_access_request(),
            None,
            "opening Advanced does not opt in"
        );
        render(&mut panel, &snapshot, click(checkbox));
        assert_eq!(panel.take_engineering_access_request(), Some(true));
        assert_eq!(panel.take_engineering_access_request(), None);
        let output = render(&mut panel, &snapshot, vec![]);
        assert!(position(&output, "Awaiting direct-control acknowledgement.").is_some());
        // The browser retains an initial request while Enable(true) is pending,
        // then clears it when the adapter consumes a rejection without enabling.
        assert!(crate::browser_adapter::engineering_access_requested(
            false,
            Some(&crate::engineering::Request::Enable(true)),
        ));
        let requested = crate::browser_adapter::engineering_access_requested(false, None);
        assert!(!requested);
        panel.set_engineering_access(Some(requested));
        let output = render(&mut panel, &snapshot, vec![]);
        assert!(position(&output, "Enable direct PipeWire controls").is_some());
        assert!(position(&output, "Awaiting direct-control acknowledgement.").is_none());
        assert_eq!(
            panel.take_engineering_access_request(),
            None,
            "a rejected initial enable is never retried"
        );
        // Capability/preview removal hides opt-in even when Advanced remains open.
        panel.set_engineering_access(None);
        let output = render(&mut panel, &snapshot, vec![]);
        assert!(position(&output, "Enable direct PipeWire controls").is_none());
        panel.set_engineering_access(Some(false));
        snapshot.connection_status = crate::client::ConnectionStatus::Disconnected;
        let output = render(&mut panel, &snapshot, vec![]);
        assert!(position(&output, "Enable direct PipeWire controls").is_none());
        assert_eq!(panel.take_engineering_access_request(), None);
    }

    #[test]
    fn stage_settings_separate_startup_values_from_readbacks() {
        use crate::client::{ObservedPropertyValue, PropertyValue};
        use crate::filter_graph::tests::{SAMPLE, fixture};
        use crate::rtc::RtcScalar;
        use sha2::{Digest, Sha256};
        use std::{collections::BTreeMap, sync::Arc};
        let (mut snapshot, mut rtc) = fixture(SAMPLE, "compute");
        let props = Arc::make_mut(&mut snapshot.nodes[0].info_properties);
        let key = "pipewireao.rtc.session.graphs.parameters";
        let data = serde_json::json!({
            "schema_version":1,
            "topology_sha256":props["pipewireao.rtc.session.graphs.sha256"],
            "graphs":{"compute":{"a":{"configuration":{"image_size":[32,64]},"properties":{"gain":0.25}}}}
        }).to_string();
        props.insert(key.into(), data.clone());
        props.insert(
            format!("{key}.sha256"),
            format!("{:x}", Sha256::digest(data.as_bytes())),
        );
        rtc.properties.insert(
            "compute".into(),
            BTreeMap::from([
                ("a:gain".into(), RtcScalar::Float(0.5)),
                ("a:active-generation".into(), RtcScalar::Long(3)),
                ("aa:gain".into(), RtcScalar::Float(0.9)),
            ]),
        );
        let mut panel = GraphPanel::default();
        let owner = snapshot.nodes[1].identity.unwrap();
        panel.selection = Some(Selection::Node(owner));
        panel.filter_graphs.sync(&snapshot, &rtc, true);
        panel.filter_graphs.toggle(owner);
        panel.filter_graphs.selected_stage = Some((owner, 0));
        let context = egui::Context::default();
        let mut controls = RtcGraphControlsPanel::default();
        let mut render = |snapshot: &ClientSnapshot, rtc: &RtcSnapshot| {
            let mut intents = Vec::new();
            let mut actions = Vec::new();
            let output = context.run_test_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(500., 900.),
                    )),
                    ..Default::default()
                },
                |ui| {
                    panel.show_content_with_rtc(
                        ui,
                        snapshot,
                        ViewPanelOptions {
                            show_tooltips: false,
                            direct_engineering_access: false,
                            content: PanelContent::Settings,
                        },
                        &mut intents,
                        Some(GraphRtcControls {
                            snapshot: rtc,
                            graphs: &["compute".into()],
                            session_matches: true,
                            actions: &mut actions,
                            panel: &mut controls,
                        }),
                    );
                },
            );
            assert!(intents.is_empty() && actions.is_empty());
            move |label: &str| {
                output
                    .shapes
                    .iter()
                    .any(|shape| text_position(&shape.shape, label).is_some())
            }
        };
        render(&snapshot, &rtc)("Filter stage");
        let shown = render(&snapshot, &rtc);
        for label in [
            "Filter stage",
            "Gain",
            "Properties",
            "0.5",
            "Diagnostics",
            "[32,64]",
            "raw · boundary",
            "b:y",
        ] {
            assert!(shown(label), "{label}");
        }
        assert!(!shown("0.9"));
        assert!(!shown("active-generation"));
        assert!(!shown("0.25") && !shown("Startup properties"));
        snapshot.nodes[1].props_params = Some(Arc::new(BTreeMap::from([(
            "a:gain".into(),
            ObservedPropertyValue::Value(PropertyValue::Float(0.75)),
        )])));
        let shown = render(&snapshot, &rtc);
        assert!(shown("0.75") && !shown("0.5"));
        Arc::make_mut(&mut snapshot.nodes[0].info_properties).remove(&format!("{key}.sha256"));
        snapshot.graph_revision += 1;
        let shown = render(&snapshot, &rtc);
        assert!(shown("0.75") && !shown("0.25"));
        rtc.fresh_status = false;
        assert!(!render(&snapshot, &rtc)("Filter stage"));
    }

    #[test]
    fn controls_follow_node_selection_and_start_collapsed() {
        use crate::client::SourceControlSnapshot;
        let identity = NodeIdentity::new(ConnectionGeneration(1), 10);
        let snapshot = ClientSnapshot {
            nodes: vec![
                NodeSnapshot {
                    has_controls: true,
                    ..node(1, 10, "arbitrary-device")
                },
                node(1, 11, "ordinary-endpoint"),
            ],
            controls: std::collections::BTreeMap::from([(
                identity,
                SourceControlSnapshot {
                    source: identity,
                    prop_info_revision: 1,
                    props_revision: 1,
                    properties: vec![],
                    diagnostic: Some("Device control diagnostic".into()),
                },
            )]),
            ..Default::default()
        };
        let context = egui::Context::default();
        let mut panel = GraphPanel::default();
        let mut intents = Vec::new();
        for (selection, controls_shown) in [
            (Some(Selection::Node(identity)), true),
            (
                Some(Selection::Node(NodeIdentity::new(
                    ConnectionGeneration(1),
                    11,
                ))),
                false,
            ),
            (
                Some(Selection::Port(selection::Port {
                    node: identity,
                    id: 20,
                    serial: None,
                })),
                false,
            ),
            (None, false),
        ] {
            panel.selection = selection;
            let output = context.run_test_ui(Default::default(), |ui| {
                panel.show_settings(
                    ui,
                    &snapshot,
                    ViewPanelOptions {
                        show_tooltips: false,
                        direct_engineering_access: false,
                        content: PanelContent::Settings,
                    },
                    &mut intents,
                    None,
                );
            });
            let shown = |label| {
                output
                    .shapes
                    .iter()
                    .any(|shape| text_position(&shape.shape, label).is_some())
            };
            assert_eq!(
                shown("Advanced"),
                controls_shown,
                "selection: {selection:?}"
            );
            assert!(!shown("Controls source"));
            assert!(!shown("Controls unavailable"));
            assert!(
                !shown("Device control diagnostic"),
                "Advanced controls must start collapsed"
            );
            assert!(shown("Processing flow"));
        }
        assert!(intents.is_empty());
    }

    #[test]
    fn filters_node_info_properties() {
        assert!(property_filter_matches(
            "VIDEO",
            "media.class",
            "Video/Source"
        ));
        assert!(property_filter_matches(
            "node.name",
            "node.name",
            "test-source"
        ));
        assert!(!property_filter_matches(
            "sink",
            "media.class",
            "Video/Source"
        ));
    }

    fn text_position(shape: &egui::Shape, label: &str) -> Option<egui::Pos2> {
        match shape {
            egui::Shape::Text(text) if text.galley.text() == label => Some(text.pos),
            egui::Shape::Vec(shapes) => shapes.iter().find_map(|shape| text_position(shape, label)),
            _ => None,
        }
    }

    #[test]
    fn inspector_finds_the_displayed_digest_without_changing_node_info() {
        let mut node = node(1, 10, "controller");
        let key = crate::operator_view::instrument::INSTRUMENT_SHA256_PROPERTY;
        let raw = "AB".repeat(32);
        std::sync::Arc::make_mut(&mut node.info_properties).insert(key.into(), raw.clone());
        let expected = format!("sha256:{}", raw.to_ascii_lowercase());
        let mut filter = expected.clone();
        let output = egui::Context::default().run_test_ui(egui::RawInput::default(), |ui| {
            show_info_properties(ui, &node, &mut filter);
        });
        assert!(
            output
                .shapes
                .iter()
                .any(|shape| text_position(&shape.shape, key).is_some())
        );
        assert_eq!(node.info_properties[key], raw);
    }

    #[test]
    fn inspector_selector_and_metadata_use_shared_columns_at_narrow_and_wide_widths() {
        let node = node(1, 10, "controller");
        let snapshot = ClientSnapshot {
            nodes: vec![node.clone()],
            ..ClientSnapshot::default()
        };
        let mut panel = GraphPanel::default();
        panel.update(&snapshot);

        let mut metadata_columns = Vec::new();
        for width in [280.0, 900.0] {
            let context = egui::Context::default();
            let output = context.run_test_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, 800.0),
                    )),
                    ..Default::default()
                },
                |ui| panel.show_node_inspector(ui, &snapshot),
            );
            let find_position = |label| {
                output
                    .shapes
                    .iter()
                    .find_map(|shape| text_position(&shape.shape, label))
            };
            let position = |label| {
                find_position(label).unwrap_or_else(|| panic!("missing {label:?} at width {width}"))
            };
            let selector_label = position("Node");
            let selector_value = position("controller");
            let metadata_label = position("Node ID");
            let metadata_value = position("10");
            assert_eq!(selector_label.x, metadata_label.x);
            let button_padding = context.global_style().spacing.button_padding.x;
            assert!(
                (selector_value.x - metadata_value.x - button_padding).abs() < 0.1,
                "selector and metadata values should differ by button padding at width {width}: {selector_value:?}, {metadata_value:?}, padding {button_padding}"
            );
            assert!(selector_label.x < selector_value.x);
            assert!(metadata_label.x < metadata_value.x);
            assert!(find_position("PipeWire node").is_none());
            assert!(find_position("Node inspector").is_none());
            metadata_columns.push((metadata_value.x - metadata_label.x, width));
        }
        assert!(
            metadata_columns[1].0 > metadata_columns[0].0,
            "{metadata_columns:?}"
        );
    }
}
