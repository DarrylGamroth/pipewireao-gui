//! Built-in presentation routing; request admission and lifecycle stay in the host.

use crate::{
    client::{ClientIntent, ClientSnapshot},
    graph_panel::{GraphPanel, GraphRtcControls},
    view_panel::{
        DeformableMirrorValues, PanelContent, RtcGraphControlsPanel, RtcPanel, RtcPanelAction,
        ViewPanel, ViewPanelOptions,
    },
};

use super::PanelTab;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ViewRole {
    Primary,
    Instance(u16),
    ShapeControl,
    Values(DeformableMirrorValues),
}

impl ViewRole {
    pub fn label(self) -> &'static str {
        match self {
            Self::Primary | Self::Values(DeformableMirrorValues::Demanded) => "Demanded",
            Self::ShapeControl => "Shape control",
            Self::Instance(_) => "View",
            Self::Values(DeformableMirrorValues::Applied) => "Applied",
            Self::Values(DeformableMirrorValues::EngineeringOffset) => "Offset",
            Self::Values(DeformableMirrorValues::Residual) => "Residual",
        }
    }

    pub fn instance(self) -> u16 {
        match self {
            Self::Instance(index) => index,
            _ => 0,
        }
    }

    pub fn title(self, view: &ViewPanel) -> String {
        if let Some(chart) = view.chart(self.instance()) {
            return chart
                .chart_name()
                .map_or_else(|| self.numbered(chart.title()), String::from);
        }
        if let Some(display) = view.wfs_display(self.instance()) {
            return display.title(view.title(), self.instance());
        }
        if view.has_dm_panels() {
            format!("{} · {}", view.title(), self.display_label(view))
        } else {
            self.numbered(view.title())
        }
    }

    pub fn display_label(self, view: &ViewPanel) -> String {
        self.numbered(
            view.mirror_values(self)
                .map_or_else(|| self.label(), |p| Self::Values(p).label()),
        )
    }

    fn numbered(self, label: &str) -> String {
        if let Self::Instance(i) = self {
            format!("{label} {}", u32::from(i) + 1)
        } else {
            label.into()
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PanelRoute<'a> {
    Graph,
    Profiling(crate::profiling::ProfileView),
    RtcSession,
    RtcTransaction,
    RequestHistory,
    FitsInspection,
    EventLog,
    View(&'a str, ViewRole),
    Removed,
}

impl PanelTab {
    pub fn has_settings(&self) -> bool {
        !matches!(
            self.route(),
            PanelRoute::Removed
                | PanelRoute::RtcTransaction
                | PanelRoute::RequestHistory
                | PanelRoute::EventLog
        )
    }

    pub fn route(&self) -> PanelRoute<'_> {
        match self {
            Self::Graph => PanelRoute::Graph,
            Self::Profiling(view) => PanelRoute::Profiling(*view),
            Self::RtcSession => PanelRoute::RtcSession,
            Self::RtcTransaction => PanelRoute::RtcTransaction,
            Self::RequestHistory => PanelRoute::RequestHistory,
            Self::RtcGraphControls => PanelRoute::Removed,
            Self::FitsInspection => PanelRoute::FitsInspection,
            Self::EventLog => PanelRoute::EventLog,
            Self::View(id) => PanelRoute::View(id, ViewRole::Primary),
            Self::Instance(id, product) => PanelRoute::View(id, ViewRole::Instance(*product)),
            Self::DmControl(id) => PanelRoute::View(id, ViewRole::ShapeControl),
            Self::DmApplied(id) => {
                PanelRoute::View(id, ViewRole::Values(DeformableMirrorValues::Applied))
            }
            Self::DmOffset(id) => PanelRoute::View(
                id,
                ViewRole::Values(DeformableMirrorValues::EngineeringOffset),
            ),
            Self::DmResidual(id) => {
                PanelRoute::View(id, ViewRole::Values(DeformableMirrorValues::Residual))
            }
            Self::ActuatorLayoutStudy | Self::PyramidDifferentialSignalPreview => {
                PanelRoute::Removed
            }
        }
    }
}

/// Short host borrows shared by docked, detached and Settings presentation.
/// This is private application wiring, not an extension API or lifecycle owner.
pub struct PanelRenderer<'a> {
    pub event_log: &'a crate::event_log::EventLog,
    pub fits_inspection: &'a mut crate::fits_inspection::FitsInspectionPanel,
    pub inspection_actions: &'a mut Vec<crate::fits_inspection::InspectionAction>,
    pub graph_panel: &'a mut GraphPanel,
    pub views: &'a mut [ViewPanel],
    pub snapshot: &'a ClientSnapshot,
    pub intents: &'a mut Vec<ClientIntent>,
    pub show_source_control_tooltips: bool,
    pub direct_engineering_access: bool,
    pub panel_preview: bool,
    pub rtc_panel: &'a mut RtcPanel,
    pub rtc_graph_controls_panel: &'a mut RtcGraphControlsPanel,
    pub rtc_snapshot: &'a crate::rtc::RtcSnapshot,
    pub session_matches: bool,
    pub graph_session_matches: bool,
    pub rtc_graphs: &'a [String],
    pub rtc_actions: &'a mut Vec<RtcPanelAction>,
}

impl PanelRenderer<'_> {
    pub fn show(&mut self, ui: &mut egui::Ui, tab: &PanelTab, content: PanelContent) {
        let settings = content == PanelContent::Settings;
        match tab.route() {
            PanelRoute::RequestHistory => {
                if !settings {
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        crate::view_panel::rtc_history::show_history(ui, self.rtc_snapshot)
                    });
                }
            }
            PanelRoute::EventLog if !settings => self.event_log.show(ui),
            PanelRoute::FitsInspection => {
                self.inspection_actions
                    .extend(self.fits_inspection.show_content(ui, content));
            }
            PanelRoute::Graph | PanelRoute::RtcSession if settings && self.panel_preview => {
                ui.weak("Connect to an existing session to inspect its controls.");
            }
            PanelRoute::RtcSession | PanelRoute::RtcTransaction if self.panel_preview => {
                ui.label("RTC controls are unavailable in preview. Use Connect to session… to leave preview and connect to an existing session.");
            }
            PanelRoute::RtcSession => {
                self.rtc_panel.show_content_with_controls(
                    ui,
                    self.rtc_snapshot,
                    content,
                    self.rtc_graph_controls_panel,
                    self.rtc_actions,
                );
            }
            PanelRoute::RtcTransaction => self.rtc_graph_controls_panel.show_transaction_content(
                ui,
                self.rtc_snapshot,
                content,
                self.rtc_actions,
            ),
            PanelRoute::Profiling(view) => {
                if settings {
                    self.graph_panel
                        .profiler_settings(ui, self.snapshot, self.intents, view);
                } else {
                    if self.panel_preview {
                        ui.label("Live profiling unavailable in preview");
                    } else {
                        self.graph_panel.show_profiler(ui, self.snapshot, view);
                    }
                }
            }
            PanelRoute::Graph if self.panel_preview => {
                ui.strong("PipeWire observation unavailable in preview");
                ui.label("Preview has no PipeWire connection. Connect to an existing RTC session to attach its graph.");
            }
            PanelRoute::Graph => self.graph_panel.show_content_with_rtc(
                ui,
                self.snapshot,
                ViewPanelOptions {
                    show_tooltips: self.show_source_control_tooltips,
                    direct_engineering_access: self.direct_engineering_access,
                    content,
                },
                self.intents,
                Some(GraphRtcControls {
                    snapshot: self.rtc_snapshot,
                    graphs: self.rtc_graphs,
                    session_matches: self.graph_session_matches,
                    actions: self.rtc_actions,
                    panel: self.rtc_graph_controls_panel,
                }),
            ),
            PanelRoute::View(id, role) => {
                let Some(view) = self.views.iter_mut().find(|view| view.id() == id) else {
                    if !settings {
                        ui.colored_label(
                            ui.visuals().error_fg_color,
                            format!("No configured operator view has identity {id}"),
                        );
                    }
                    return;
                };
                if view.is_simulator() && !settings && !self.panel_preview {
                    ui.label("RTC session");
                    ui.add_enabled_ui(self.graph_session_matches, |ui| {
                        self.rtc_panel
                            .show_controls(ui, self.rtc_snapshot, self.rtc_actions);
                    });
                    ui.separator();
                }
                match role {
                    ViewRole::Primary | ViewRole::Instance(_) | ViewRole::Values(_) => view
                        .show_instance(
                            ui,
                            role,
                            self.snapshot,
                            ViewPanelOptions {
                                show_tooltips: self.show_source_control_tooltips,
                                direct_engineering_access: self.direct_engineering_access,
                                content,
                            },
                            self.intents,
                        ),
                    ViewRole::ShapeControl => {
                        if self.panel_preview {
                            view.show_dm_control_content(ui, content);
                        } else {
                            view.show_live_dm_control_content(
                                ui,
                                content,
                                self.rtc_snapshot,
                                self.session_matches,
                            );
                        }
                    }
                }
            }
            PanelRoute::Removed | PanelRoute::EventLog => {}
        }
    }

    pub(super) fn show_help(&self, ui: &mut egui::Ui, tab: &PanelTab) {
        match tab.route() {
            PanelRoute::View(id, role) => {
                if let Some(view) = self.views.iter().find(|view| view.id() == id) {
                    if view.can_add_view(role) && view.wfs_display(role.instance()).is_none() {
                        ui.label("Use Workspace → Add → Another view to compare display settings on the same source.");
                    }
                    if let Some(product) = view.mirror_values(role) {
                        view.show_dm_values_help(ui, product);
                        return;
                    }
                    match role {
                        ViewRole::Primary | ViewRole::Instance(_) => {
                            if let Some(display) = view.wfs_display(role.instance()) {
                                ui.label("Choose Detector, Flux or Slopes in Settings. Workspace → Add → Another view opens another copy with independent display settings. Hover over a subaperture to inspect its flux, slopes and validity. Click to select it in every view of this sensor. Hover over the selection below or beside the image to inspect it again.");
                                match display {
                                    super::WfsDisplay::Detector => {
                                        ui.label("Mean flux and slope RMS use valid subapertures. The bars rise quickly and fade slowly. Hover over a bar for its range.");
                                        view.show_help(ui);
                                    }
                                    super::WfsDisplay::Flux => {
                                        ui.label("Colour shows subaperture flux. Red crosses indicate invalid measurements.");
                                    }
                                    super::WfsDisplay::Slopes => {
                                        ui.label("Arrows show centroid displacements in detector coordinates. Red crosses indicate invalid measurements.");
                                    }
                                }
                            } else {
                                view.show_help(ui);
                            }
                        }
                        ViewRole::ShapeControl => view.show_dm_control_help(ui),
                        ViewRole::Values(values) => view.show_dm_values_help(ui, values),
                    }
                }
            }
            PanelRoute::FitsInspection => self.fits_inspection.show_help(ui),
            PanelRoute::RequestHistory => {
                ui.label("Select a request to inspect its target, submitted values and observed outcome. History is local to this client.");
            }
            PanelRoute::EventLog => {
                ui.label("Scroll to review connection changes and RTC events. Choose Export to save the retained entries.");
            }
            PanelRoute::Profiling(view) => {
                use crate::profiling::ProfileView;
                let rows: &[(&str, &str)] = match view {
                    ProfileView::Overview => &[
                        ("Color bar", "Count or share per cell"),
                        (
                            "Capture above",
                            "Freeze on a traced frame over the threshold",
                        ),
                        (
                            "Compare",
                            "Δ = selected duration minus median frame duration",
                        ),
                        (
                            "Export",
                            "Save WFS intervals or the selected frame in Settings",
                        ),
                        ("Drag", "Summarize a time range"),
                        ("Hover", "Read age, latency and count"),
                        (
                            "Click a cell",
                            "Mark the same frame across traces and show its waterfall below",
                        ),
                    ],
                    ProfileView::Percentiles => &[
                        ("Add trace", "Select a measurement in Settings"),
                        ("Each line", "Choose trace, window, color and width"),
                        ("Window", "10 s, 60 s or Off"),
                        ("Stages", "Enable detailed tracing to collect samples"),
                        ("p99", "99% of samples finish by this time"),
                    ],
                    ProfileView::Histogram => &[
                        ("Rows", "Frame phases, controller stages, PipeWire"),
                        ("Rightward", "Longer duration on a log scale"),
                        ("Height", "Share of samples in the bin"),
                        ("White dot", "p99 duration"),
                    ],
                    ProfileView::Scheduling => &[
                        ("Wait", "Signal to start of processing"),
                        ("Work", "Start to finish, including preemption"),
                        ("Async", "Previous activation, shown on request"),
                    ],
                    ProfileView::Trace => &[
                        ("Live", "Latest matching frame and stages"),
                        ("Triangle", "Expand or collapse a branch"),
                        ("Hover", "Read host time across rows"),
                        ("Range", "Drag the ruler or Shift-drag across spans"),
                        (
                            "Range view",
                            "Settings / Display / Breakdown lists overlaps and gaps",
                        ),
                        ("Zoom to range", "Click a breadcrumb to return"),
                        ("Later stages", "Zoom past the first controller stage"),
                        ("Double-click", "Focus a span. Fit resets the scale"),
                        ("Resume", "Follow live frames again"),
                    ],
                    ProfileView::Controller => &[
                        ("Host", "Elapsed time during the host call"),
                        ("GPU", "Device time from CUDA events"),
                        ("GPU plan", "Expand to see recorded steps in graph order"),
                        ("Fused", "Multiple nodes measured together in one step"),
                        ("Offsets", "Relative to each replay start"),
                    ],
                };
                crate::view_panel::help::show_controls(ui, rows);
                ui.separator();
                ui.weak("Collection is shared. Freeze pauses this panel only.");
            }
            PanelRoute::Graph => {
                crate::view_panel::help::show_controls(
                    ui,
                    &[
                        ("Select node or stage", "Inspect it in Settings"),
                        ("Expand controller", "See stages and connections"),
                        ("Right-click port", "Show available actions"),
                        ("Hover link", "Identify endpoints"),
                        ("PipeWire links", "Blue active · amber paused · red error"),
                        ("Controller wiring", "Blue internal · gray external"),
                        ("z⁻¹", "Feedback from the previous successful frame"),
                    ],
                );
            }
            PanelRoute::RtcSession => {
                self.rtc_panel
                    .show_help(ui, self.rtc_snapshot, self.panel_preview)
            }
            PanelRoute::RtcTransaction => {
                self.rtc_graph_controls_panel.show_help(ui);
                ui.label("Submission requires fresh session status and explicit update opt-in.");
            }
            PanelRoute::Removed => {}
        }
    }
}

#[cfg(test)]
#[path = "panel_routing/tests.rs"]
mod tests;
