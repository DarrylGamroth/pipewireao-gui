//! Target-neutral workspace hierarchy and selection, independent of docking and RTCs.

use std::{collections::HashMap, hash::Hash};

use crate::{
    operator_view::{GroupSpec, SourceBinding},
    panel_actions::{self, Icon},
    view_panel::{ChartKind, ChartSource, DeformableMirrorValues, ViewPanel},
    workspace::{
        PanelTab,
        panel_routing::{PanelRoute, ViewRole},
        view_tabs,
    },
};

/// The same choices are available from Workspace in both clients.
pub enum AddChoice {
    AnotherView,
    Chart(ChartKind, Box<ChartSource>),
}

/// Only the three chart types need a second step. Presets already bind a source.
pub enum AddEntry {
    Direct(AddChoice),
    Browse(ChartKind),
}

pub fn add_choices(
    copy_title: Option<String>,
    presets: Vec<(ChartKind, ChartSource, String)>,
) -> impl Iterator<Item = (AddEntry, String)> {
    let copy = copy_title.map(|title| {
        (
            AddEntry::Direct(AddChoice::AnotherView),
            format!("Another view · {title}"),
        )
    });
    let shortcuts = presets.into_iter().map(|(kind, source, label)| {
        (
            AddEntry::Direct(AddChoice::Chart(kind, Box::new(source))),
            format!("{} · {label}", kind.label()),
        )
    });
    let kinds = ChartKind::ALL.map(|kind| (AddEntry::Browse(kind), format!("{}…", kind.label())));
    copy.into_iter().chain(shortcuts).chain(kinds)
}

/// Keep the admitted identity and full searchable binding together while the picker is open.
pub struct ChartSourceRow {
    pub source: ChartSource,
    pub label: String,
    pub binding: String,
}

pub fn chart_sources(snapshot: &crate::client::ClientSnapshot) -> Vec<ChartSourceRow> {
    let mut choices = ChartSource::choices(snapshot);
    choices.sort_by(|a, b| a.0.display_name().cmp(b.0.display_name()));
    let mut rows = Vec::with_capacity(choices.len());
    for group in choices.chunk_by(|a, b| a.0.display_name() == b.0.display_name()) {
        for (source, binding) in group {
            let name = source.display_name();
            let label = if group.len() > 1 && source.node_name() != name {
                format!("{name} · {}", source.node_name())
            } else {
                name.to_owned()
            };
            rows.push(ChartSourceRow {
                source: source.clone(),
                label,
                binding: binding.clone(),
            });
        }
    }
    rows
}

/// An existing panel identity and its current presentation metadata.
pub struct Panel<K> {
    pub id: K,
    /// Compact tree label; the full dock title and metadata are available on hover.
    pub label: String,
    pub title: String,
    pub status: String,
    pub details: String,
    /// Whether the panel is currently shown in the workspace.
    pub visible: bool,
    /// Only extra displays can be removed. Configured panels can be hidden.
    pub removable: bool,
    pub chart: bool,
}

/// A GUI-only grouping, not a source, graph, or RTC execution group.
pub struct Group<K> {
    pub id: String,
    pub title: String,
    pub panels: Vec<Panel<K>>,
    pub groups: Vec<Group<K>>,
}

impl<K> Group<K> {
    pub fn new(id: impl Into<String>, title: impl Into<String>, panels: Vec<Panel<K>>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            panels,
            groups: Vec::new(),
        }
    }

    pub fn matches(&self, query: &str, ancestors: &str) -> bool {
        let path = format!("{ancestors} {}", self.title);
        self.panels.iter().any(|panel| panel.matches(query, &path))
            || self.groups.iter().any(|group| group.matches(query, &path))
    }
}

impl<K: PartialEq> Group<K> {
    fn find(&self, id: &K) -> Option<&Panel<K>> {
        self.panels
            .iter()
            .find(|panel| &panel.id == id)
            .or_else(|| self.groups.iter().find_map(|group| group.find(id)))
    }
}

impl<K> Panel<K> {
    pub fn matches(&self, query: &str, ancestors: &str) -> bool {
        matches_search(
            query,
            &format!("{ancestors} {} {}", self.label, self.title),
            &self.details,
        )
    }
}

struct BuiltInPanel {
    id: PanelTab,
    group: &'static str,
    label: &'static str,
    details: &'static str,
}

const BUILT_IN_PANELS: [BuiltInPanel; 6] = [
    BuiltInPanel {
        id: PanelTab::Graph,
        group: "graph",
        label: "Graph",
        details: "",
    },
    BuiltInPanel {
        id: PanelTab::RtcSession,
        group: "rtc",
        label: "Session",
        details: "Connection, observed session state, and RTC controls.",
    },
    BuiltInPanel {
        id: PanelTab::RtcTransaction,
        group: "rtc",
        label: "Transaction",
        details: "",
    },
    BuiltInPanel {
        id: PanelTab::RequestHistory,
        group: "rtc",
        label: "Request history",
        details: "Local RTC requests, targets and outcomes.",
    },
    BuiltInPanel {
        id: PanelTab::FitsInspection,
        group: "local-files",
        label: "File inspection",
        details: "Read-only local array inspection; currently supports FITS.",
    },
    BuiltInPanel {
        id: PanelTab::EventLog,
        group: "diagnostics",
        label: "Event log",
        details: "",
    },
];

fn built_ins() -> impl Iterator<Item = BuiltInPanel> {
    BUILT_IN_PANELS
        .into_iter()
        .chain(crate::profiling::ProfileView::ALL.map(|view| BuiltInPanel {
            id: PanelTab::Profiling(view),
            group: "profiling",
            label: view.title(),
            details: view.description(),
        }))
}

pub(crate) fn built_in_tabs() -> impl Iterator<Item = PanelTab> {
    built_ins().map(|panel| panel.id)
}

/// Assemble authored groups and category fallbacks for panels supported by a host.
pub struct ViewGroups<'a, K> {
    specs: &'a [GroupSpec],
    configured: HashMap<String, Group<K>>,
    defaults: Vec<Group<K>>,
}

impl<'a, K> ViewGroups<'a, K> {
    pub fn new(specs: &'a [GroupSpec]) -> Self {
        Self {
            specs,
            configured: specs
                .iter()
                .map(|spec| {
                    let group =
                        Group::new(format!("view-group.{}", spec.id), &spec.title, Vec::new());
                    (spec.id.clone(), group)
                })
                .collect(),
            defaults: Vec::new(),
        }
    }

    pub fn parent(&mut self, configured: Option<&str>, kind: &str) -> &mut Group<K> {
        if let Some(id) = configured {
            return self.configured.get_mut(id).expect("validated view group");
        }
        let (id, title) = match kind {
            "deformable_mirror_actuator_map" => ("deformable-mirrors", "Deformable mirrors"),
            "video_source" => ("video-sources", "Video/Source"),
            "ndarray" => ("ndarrays", "Images"),
            "node_properties" => ("node-properties", "Node properties"),
            "time_series" => ("charts", "Charts"),
            _ => ("status", "Status"),
        };
        let id = format!("category.{id}");
        let index = self
            .defaults
            .iter()
            .position(|group| group.id == id)
            .unwrap_or_else(|| {
                self.defaults.push(Group::new(id, title, Vec::new()));
                self.defaults.len() - 1
            });
        &mut self.defaults[index]
    }

    pub fn finish(mut self) -> Vec<Group<K>> {
        let mut groups = configured_groups(self.specs, None, &mut self.configured);
        groups.extend(self.defaults);
        groups
    }
}

impl ViewGroups<'_, PanelTab> {
    /// Add a configured view with only the products admitted by the host.
    pub fn add_view(
        &mut self,
        view: &ViewPanel,
        group: Option<&str>,
        visibility: impl Fn(&PanelTab) -> Option<bool>,
        status: impl Fn(&PanelTab) -> &'static str,
    ) {
        let mirror = view.has_dm_panels();
        let panels: Vec<_> = view_tabs(view)
            .filter_map(|id| {
                let visible = visibility(&id)?;
                let PanelRoute::View(_, role) = id.route() else {
                    unreachable!("configured view tab");
                };
                let source = match role {
                    ViewRole::Primary | ViewRole::Instance(_) if mirror => view
                        .mirror_values(role)
                        .and_then(|p| view.dm_product_source_binding(p)),
                    ViewRole::Primary | ViewRole::Instance(_) => {
                        match (
                            view.wfs_display(role.instance()),
                            crate::workspace::wfs_products(view.overlay_spec()),
                        ) {
                            (Some(crate::workspace::WfsDisplay::Flux), Some(p)) => {
                                Some(&p.flux.source)
                            }
                            (Some(crate::workspace::WfsDisplay::Slopes), Some(p)) => {
                                Some(&p.slopes.source)
                            }
                            _ => view.source_binding(),
                        }
                    }
                    ViewRole::Values(values) => view.dm_product_source_binding(values),
                    ViewRole::ShapeControl => {
                        view.dm_product_source_binding(DeformableMirrorValues::EngineeringOffset)
                    }
                };
                let title = id.title(std::slice::from_ref(view));
                let mut details = if let Some(binding) = view.runtime_source() {
                    format!(
                        "{} · {}\nNode name: {}\nMedia name: {}",
                        view.id(),
                        view.kind(),
                        binding.name,
                        binding.media_name
                    )
                } else {
                    view_details(view.id(), view.kind(), source)
                };
                for (role, binding) in view.preview_bindings() {
                    details.push_str(&format!(
                        "
Preview {}: {} / {}",
                        role.label(),
                        binding.component,
                        binding.product
                    ));
                }
                if let Some(component) = view.target_component() {
                    details.push_str(&format!(
                        "
{component}"
                    ));
                }
                Some(Panel {
                    label: if mirror {
                        role.display_label(view)
                    } else {
                        title.clone()
                    },
                    title,
                    status: status(&id).into(),
                    details,
                    visible,
                    chart: view.can_rename_chart(),
                    removable: view.is_runtime_chart() || matches!(id, PanelTab::Instance(..)),
                    id,
                })
            })
            .collect();
        if !panels.is_empty() {
            let group = group.or_else(|| {
                (view.is_runtime_chart() && self.configured.contains_key("charts"))
                    .then_some("charts")
            });
            let parent = self.parent(group, view.kind());
            if mirror {
                parent.groups.push(Group::new(
                    format!("view.{}", view.id()),
                    view.title(),
                    panels,
                ));
            } else {
                parent.panels.extend(panels);
            }
        }
    }

    /// Add a source view represented by its metadata and a terminal readout.
    pub fn add_source_view(
        &mut self,
        tab: PanelTab,
        title: &str,
        kind: &str,
        source: &SourceBinding,
        group: Option<&str>,
    ) {
        let PanelRoute::View(id, _) = tab.route() else {
            return;
        };
        self.parent(group, kind).panels.push(Panel {
            label: title.into(),
            title: title.into(),
            status: String::new(),
            details: view_details(id, kind, Some(source)),
            visible: false,
            chart: false,
            removable: matches!(tab, PanelTab::Instance(..)),
            id: tab,
        });
    }

    /// Include the shared built-in groups around the configured view hierarchy.
    pub fn finish_catalog(
        self,
        local_files: bool,
        visible: impl Fn(&PanelTab) -> bool,
        status: impl Fn(&PanelTab) -> &'static str,
    ) -> Vec<Group<PanelTab>> {
        let group = |id: &str, title: &str| {
            let panels = built_ins()
                .filter(|panel| panel.group == id)
                .map(|panel| Panel {
                    title: panel.id.title(&[]),
                    label: panel.label.into(),
                    status: status(&panel.id).into(),
                    details: panel.details.into(),
                    visible: visible(&panel.id),
                    chart: false,
                    removable: false,
                    id: panel.id,
                })
                .collect();
            Group::new(id, title, panels)
        };
        let mut groups = vec![group("rtc", "RTC")];
        groups.extend(self.finish());
        groups.extend([
            group("graph", "PipeWire"),
            group("diagnostics", "Diagnostics"),
        ]);
        if local_files {
            groups.push(group("local-files", "Local files"));
        }
        groups.push(group("profiling", "Profiling"));
        groups
    }
}

fn view_details(id: &str, kind: &str, source: Option<&SourceBinding>) -> String {
    let mut details = format!("{id} · {kind}");
    if let Some(source) = source {
        details.push_str(&format!(
            "
Node name: {}
Media name: {}",
            source.node_name, source.media_name
        ));
    }
    details
}

/// The validated YAML hierarchy is finite and acyclic. Declaration order is presentation order.
fn configured_groups<K>(
    specs: &[GroupSpec],
    parent: Option<&str>,
    contents: &mut HashMap<String, Group<K>>,
) -> Vec<Group<K>> {
    specs
        .iter()
        .filter(|spec| spec.parent.as_deref() == parent)
        .map(|spec| {
            let mut group = contents
                .remove(&spec.id)
                .expect("each configured group is assembled once");
            group
                .groups
                .extend(configured_groups(specs, Some(&spec.id), contents));
            group
        })
        .collect()
}

/// Actions emitted by the workspace hierarchy.
#[derive(Debug, PartialEq)]
pub enum Action<K> {
    Reveal(K),
    SetVisibility(K, bool),
    RemoveView(K),
    Rename(K, String),
}

/// Transient UI state. It contains no source selection or property drafts.
pub struct Navigation<K> {
    pub search: String,
    selected: Option<K>,
    rename: Option<(K, String)>,
    save_requested: bool,
    save_feedback: Option<Result<f64, String>>,
}

impl<K> Default for Navigation<K> {
    fn default() -> Self {
        Self {
            search: String::new(),
            selected: None,
            rename: None,
            save_requested: false,
            save_feedback: None,
        }
    }
}

impl<K: Clone + Eq + Hash + std::fmt::Debug> Navigation<K> {
    pub fn request_save(&mut self) {
        self.save_requested = true;
    }

    pub fn take_save_request(&mut self) -> bool {
        std::mem::take(&mut self.save_requested)
    }

    pub fn save_finished(&mut self, ctx: &egui::Context, result: Result<(), String>) {
        self.save_feedback = Some(result.map(|()| ctx.input(|i| i.time) + 2.0));
        ctx.request_repaint();
    }

    pub fn save_error(&self) -> Option<&str> {
        self.save_feedback
            .as_ref()?
            .as_ref()
            .err()
            .map(String::as_str)
    }

    pub fn selected(&self) -> Option<&K> {
        self.selected.as_ref()
    }

    pub fn select(&mut self, id: K) {
        self.selected = Some(id);
    }

    /// Reconcile against the complete registry, not the search result or open tabs.
    pub fn reconcile(&mut self, groups: &[Group<K>]) {
        if self
            .selected
            .as_ref()
            .is_some_and(|id| find(groups, id).is_none())
        {
            self.selected = None;
        }
    }

    pub fn show(&mut self, ui: &mut egui::Ui, groups: &[Group<K>]) -> Vec<Action<K>> {
        self.show_with_header(ui, groups, |_| {})
    }

    pub fn show_with_header(
        &mut self,
        ui: &mut egui::Ui,
        groups: &[Group<K>],
        header: impl FnOnce(&mut egui::Ui),
    ) -> Vec<Action<K>> {
        self.reconcile(groups);
        ui.ctx().accesskit_node_builder(ui.unique_id(), |node| {
            node.set_role(egui::Role::Navigation);
            node.set_label("Workspace");
        });
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            ui.strong("Workspace");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let saved =
                    matches!(self.save_feedback, Some(Ok(until)) if until > ui.input(|i| i.time));
                let (icon, label) = if saved {
                    ui.ctx()
                        .request_repaint_after(std::time::Duration::from_secs(2));
                    (Icon::Saved, "Workspace saved")
                } else {
                    (Icon::Save, "Save workspace")
                };
                if panel_actions::workspace_button(ui, icon, label)
                    .on_hover_text("Save layout and display settings on this device")
                    .clicked()
                {
                    self.request_save();
                }
                header(ui);
            });
        });
        if let Some(message) = self.save_error() {
            ui.colored_label(ui.visuals().error_fg_color, message);
        }
        ui.add(
            egui::TextEdit::singleline(&mut self.search).hint_text("Search panels and bindings"),
        )
        .accessible_name("Search panels and bindings");
        let query = self.search.trim().to_lowercase();
        let mut actions = Vec::new();
        egui::ScrollArea::vertical()
            .id_salt("workspace-tree")
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                ui.spacing_mut().indent = 14.0;
                // A long collapsing header can expand its child UI. Keep row
                // actions anchored to the tree viewport, independent of depth.
                let right = ui.max_rect().right().min(ui.clip_rect().right());
                for group in groups {
                    self.show_group(ui, group, &query, "", right, &mut actions);
                }
                if !groups.iter().any(|group| group.matches(&query, "")) {
                    ui.label("No matching panels.");
                }
            });
        if self.rename.is_none()
            && ui.memory(|m| m.focused().is_none())
            && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::F3))
            && let Some(panel) = self
                .selected
                .as_ref()
                .and_then(|id| find(groups, id))
                .filter(|p| p.chart)
        {
            self.rename = Some((panel.id.clone(), panel.title.clone()));
        }
        if let Some((id, mut name)) = self.rename.take()
            && find(groups, &id).is_some_and(|p| p.chart)
        {
            let response =
                egui::Modal::new(ui.scope_id().with("chart-rename")).show(ui.ctx(), |ui| {
                    ui.heading("Rename chart");
                    let text = ui
                        .add(egui::TextEdit::singleline(&mut name).char_limit(160))
                        .accessible_name("Chart name");
                    text.request_focus();
                    ui.horizontal(|ui| {
                        let save = ui.button("Save").clicked()
                            || ui.input(|i| i.key_pressed(egui::Key::Enter));
                        (save, ui.button("Cancel").clicked())
                    })
                    .inner
                });
            if response.inner.0 {
                actions.push(Action::Rename(id, name));
            } else if !response.inner.1 && !response.should_close() {
                self.rename = Some((id, name));
            }
        }
        actions
    }

    fn show_group(
        &mut self,
        ui: &mut egui::Ui,
        group: &Group<K>,
        query: &str,
        ancestors: &str,
        right: f32,
        actions: &mut Vec<Action<K>>,
    ) {
        if !group.matches(query, ancestors) {
            return;
        }
        let header = egui::CollapsingHeader::new(&group.title)
            .id_salt(("workspace-group", &group.id))
            .default_open(true);
        let header = if query.is_empty() {
            header
        } else {
            header.open(Some(true))
        };
        let path = format!("{ancestors} {}", group.title);
        header.show(ui, |ui| {
            ui.ctx().accesskit_node_builder(ui.unique_id(), |node| {
                node.set_role(egui::Role::Group);
                node.set_label(group.title.clone());
            });
            for panel in &group.panels {
                if panel.matches(query, &path) {
                    self.show_panel(ui, panel, right, actions);
                }
            }
            for child in &group.groups {
                self.show_group(ui, child, query, &path, right, actions);
            }
        });
    }

    fn show_panel(
        &mut self,
        ui: &mut egui::Ui,
        panel: &Panel<K>,
        right: f32,
        actions: &mut Vec<Action<K>>,
    ) -> egui::Rect {
        ui.push_id(&panel.id, |ui| {
            let mut visible = panel.visible;
            let width = right - ui.available_rect_before_wrap().left();
            let icons = if panel.removable { 2.0 } else { 1.0 };
            ui.spacing_mut().item_spacing.x = 2.0;
            let label_width = (width - icons * (24.0 + ui.spacing().item_spacing.x)).max(1.0);
            let selected = self.selected.as_ref() == Some(&panel.id);
            let background = ui.painter().add(egui::Shape::Noop);
            let (reveal_response, visibility_response) = ui
                .horizontal(|ui| {
                    let response = ui
                        .add_sized(
                            [label_width, 24.0],
                            egui::Button::selectable(selected, ())
                                .fill(egui::Color32::TRANSPARENT)
                                .stroke(egui::Stroke::NONE)
                                .left_text(&panel.label)
                                .truncate(),
                        )
                        .on_hover_text(format!(
                            "{}\n{}\n{}",
                            panel.title, panel.status, panel.details
                        ));
                    ui.ctx().accesskit_node_builder(response.id, |node| {
                        node.set_label(panel.title.clone());
                        node.set_description(panel.status.clone());
                    });
                    if panel.removable
                        && panel_actions::workspace_button(
                            ui, Icon::Remove, &format!("Remove view {}", panel.title),
                        )
                        .on_hover_text("Delete this view and its settings from all layouts. Use visibility to keep it.")
                        .clicked()
                    {
                        actions.push(Action::RemoveView(panel.id.clone()));
                    }
                    // Keep the same hit area as the adjacent Remove button.
                    ui.spacing_mut().interact_size.y = 24.0;
                    let checkbox = ui.add(egui::Checkbox::without_text(&mut visible));
                    ui.ctx().accesskit_node_builder(checkbox.id, |node| {
                        node.set_label(format!("Show {}", panel.title));
                    });
                    let action = if visible { "Hide" } else { "Show" };
                    (response, checkbox.on_hover_text(format!("{action} {}", panel.title)))
                })
                .inner;
            if selected || reveal_response.hovered() {
                let fill = if selected {
                    ui.visuals().selection.bg_fill
                } else {
                    ui.visuals().widgets.hovered.bg_fill
                };
                ui.painter().set(background, egui::Shape::rect_filled(
                    reveal_response.rect.union(visibility_response.rect), 5.0, fill));
            }
            if panel.chart {
                reveal_response.context_menu(|ui| {
                    if ui.button("Rename chart…").clicked() {
                        self.rename = Some((panel.id.clone(), panel.title.clone()));
                        ui.close();
                    }
                    if ui.button("Reset name").clicked() {
                        actions.push(Action::Rename(panel.id.clone(), String::new()));
                        ui.close();
                    }
                });
            }
            if reveal_response.clicked() {
                self.select(panel.id.clone());
                actions.push(Action::Reveal(panel.id.clone()));
            }
            if visibility_response.changed() {
                actions.push(Action::SetVisibility(panel.id.clone(), visible));
            }
            visibility_response.rect
        })
        .inner
    }
}

fn find<'a, K: PartialEq>(groups: &'a [Group<K>], id: &K) -> Option<&'a Panel<K>> {
    groups.iter().find_map(|group| group.find(id))
}

pub fn matches_search(query: &str, title: &str, details: &str) -> bool {
    let title = title.to_lowercase();
    let details = details.to_lowercase();
    query
        .to_lowercase()
        .split_whitespace()
        .all(|word| title.contains(word) || details.contains(word))
}

#[cfg(test)]
mod tests;
