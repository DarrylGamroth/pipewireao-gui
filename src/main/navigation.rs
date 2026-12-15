//! Search and reveal existing workspace panel identities, never source targets.

use super::{
    PipeWireAoApp,
    panel_routing::{PanelRoute, ViewRole},
    workspace::PanelTab,
};
#[cfg(test)]
use pipewireao_gui::workspace_navigation::matches_search;
use pipewireao_gui::{
    client::ConnectionStatus,
    panel_actions::{self, Icon},
    view_panel::{ChartKind, ChartSource, DeformableMirrorValues},
    workspace_navigation::{Action, Group, ViewGroups},
};

fn chart_picker(
    ui: &mut egui::Ui,
    snapshot: &pipewireao_gui::client::ClientSnapshot,
    target: Option<&pipewireao_gui::view_panel::ViewPanel>,
) -> Option<(ChartKind, ChartSource)> {
    let mut chart = None;
    let button = panel_actions::workspace_button(ui, Icon::Chart, "New chart")
        .on_hover_text("Create an independent chart from a live ndarray source");
    egui::Popup::menu(&button)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            ui.set_width(340.);
            let key = button.id.with("new-chart");
            let (mut mode, mut search) = ui
                .data(|d| d.get_temp::<(ChartKind, String)>(key))
                .unwrap_or_default();
            ui.horizontal(|ui| {
                for kind in ChartKind::ALL {
                    ui.selectable_value(&mut mode, kind, kind.label());
                }
            });
            ui.add(
                egui::TextEdit::singleline(&mut search)
                    .desired_width(f32::INFINITY)
                    .hint_text("Filter ndarray sources"),
            );
            ui.weak("Choose a source, then select channels in Settings.");
            let filter = search.trim().to_lowercase();
            egui::ScrollArea::vertical()
                .max_height(300.)
                .show(ui, |ui| {
                    let mut found = false;
                    if let Some(view) = target {
                        let presets = view.wfs_readout().map_or_else(
                            || ChartSource::mirror(snapshot, view),
                            |r| ChartSource::sensor(snapshot, r, view.title()),
                        );
                        for (kind, source, label) in presets {
                            if kind != mode || !label.to_lowercase().contains(&filter) {
                                continue;
                            }
                            found = true;
                            if ui.button(label).clicked() {
                                chart = Some((mode, source));
                                search.clear();
                                ui.close();
                            }
                        }
                        if found {
                            ui.separator();
                        }
                    }
                    for (source, label) in ChartSource::choices(snapshot) {
                        if !label.to_lowercase().contains(&filter) {
                            continue;
                        }
                        found = true;
                        if ui.button(label).clicked() {
                            chart = Some((mode, source));
                            search.clear();
                            ui.close();
                        }
                    }
                    if !found {
                        ui.weak("No matching live ndarray sources");
                    }
                });
            ui.data_mut(|d| d.insert_temp(key, (mode, search)));
        });
    chart
}

impl PipeWireAoApp {
    pub(super) fn show_panel_navigation(&mut self, ui: &mut egui::Ui) {
        let groups = self.navigation_groups();
        let target = self.navigation.selected().cloned();
        let view = target.as_ref().and_then(|tab| {
            let PanelRoute::View(id, role) = tab.route() else {
                return None;
            };
            self.views
                .iter()
                .find(|view| view.id() == id)
                .map(|view| (view, role))
        });
        let mut arrange = false;
        let mut add = false;
        let mut chart = None;
        let snapshot = self.client_model.snapshot();
        let actions = self.navigation.show_with_header(ui, &groups, |ui| {
            let enabled = view.is_some_and(|(view, role)| view.can_add_view(role));
            add = ui.add_enabled_ui(enabled, |ui| {
                panel_actions::workspace_button(ui, Icon::Add, "Add view")
                    .on_hover_text("Open another view of the selected source with independent display settings")
                    .on_disabled_hover_text("Select a panel that supports extra views")
                    .clicked()
            }).inner;
            chart = chart_picker(ui,snapshot,view.map(|v|v.0));
            arrange = panel_actions::workspace_button(ui, Icon::Arrange, "Arrange layout…").clicked();
        });
        if let Some((kind, source)) = chart {
            self.create_chart(kind, source);
            ui.ctx().request_repaint();
        }
        if add && let Some(tab) = target {
            self.edit_workspace_view(&tab, false);
            ui.ctx().request_repaint();
        }
        if arrange && let Some(tiles) = &self.tiles_workspace {
            self.arrange_ui
                .open(tiles, &super::workspace::panel_choices(&self.views));
        }
        self.process_navigation_actions(actions);
    }

    pub(super) fn create_chart(&mut self, kind: ChartKind, source: ChartSource) {
        let Some(tiles) = &mut self.tiles_workspace else {
            return;
        };
        match source.create_group(kind, self.client_model.snapshot(), |id| {
            self.views.iter().any(|view| view.id() == id)
        }) {
            Ok(views) => {
                for view in views {
                    let tab = PanelTab::View(view.id().into());
                    self.views.push(view);
                    tiles.register(tab.clone());
                    tiles.reveal(&tab);
                    self.navigation.select(tab);
                }
            }
            Err(err) => self.workspace_notice = Some(err.into()),
        }
    }

    pub(super) fn edit_workspace_view(&mut self, target: &PanelTab, remove: bool) {
        let PanelRoute::View(id, role) = target.route() else {
            return;
        };
        let Some(tiles) = &mut self.tiles_workspace else {
            return;
        };
        let Some(index) = self.views.iter().position(|view| view.id() == id) else {
            return;
        };
        if remove {
            let mut intents = Vec::new();
            let removed = if role == ViewRole::Primary && self.views[index].is_runtime_chart() {
                self.views.remove(index).hide(&mut intents);
                super::workspace::arrange::RemovedView {
                    id: id.into(),
                    instance: 0,
                }
            } else {
                let Some(removed) = self.views[index].remove_view(role.instance()) else {
                    return;
                };
                removed
            };
            tiles.remove_view(&removed);
            self.arrange_ui.remove_view(&removed);
            self.settings_popup = None;
            let tab = tiles.selected_target().unwrap_or_else(|| {
                if removed.instance == 0 {
                    PanelTab::Graph
                } else {
                    PanelTab::View(id.to_owned())
                }
            });
            self.navigation.select(tab);
            if !intents.is_empty() {
                self.process_intents(intents);
            }
        } else if let Some(tab) = self.views[index].add_view(role) {
            tiles.register(tab.clone());
            tiles.reveal(&tab);
            self.navigation.select(tab);
        }
    }

    pub(super) fn show_arrange_layout(&mut self, context: &egui::Context) {
        let choices = super::workspace::panel_choices(&self.views);
        if let Some(layout) = self.arrange_ui.show(context, &choices)
            && let Some(tiles) = &mut self.tiles_workspace
        {
            tiles.apply_arrange_layout(&layout);
            context.request_repaint();
            if let Some(target) = tiles.selected_target() {
                self.navigation.select(target);
            }
        }
    }

    fn process_navigation_actions(&mut self, actions: Vec<Action<PanelTab>>) {
        for action in actions {
            match action {
                Action::Reveal(tab) => {
                    self.reveal_panel(tab);
                }
                Action::SetVisibility(tab, visible) => self.set_panel_visibility(tab, visible),
                Action::Rename(tab, name) => {
                    if let PanelRoute::View(id, role) = tab.route()
                        && let Some(mut chart) = self
                            .views
                            .iter_mut()
                            .find(|v| v.id() == id)
                            .and_then(|v| v.chart_mut(role.instance()))
                            .and_then(|c| c.chart_settings())
                        && let Err(message) = chart.rename(&name)
                    {
                        self.workspace_notice = Some(message);
                    }
                }
                Action::RemoveView(tab) => self.edit_workspace_view(&tab, true),
            }
        }
    }

    pub(super) fn reveal_panel(&mut self, tab: PanelTab) {
        if tab.route() == PanelRoute::Removed {
            return;
        }
        if let Some(tiles) = &mut self.tiles_workspace {
            tiles.reveal(&tab);
        }
    }

    pub(super) fn discard_hidden_shape_edits(
        &mut self,
        actions: &mut Vec<pipewireao_gui::view_panel::RtcPanelAction>,
    ) {
        if let Some(tiles) = &self.tiles_workspace {
            super::workspace::discard_closed_shape_edits(
                |tab| tiles.admits(tab),
                &mut self.views,
                actions,
            );
        }
    }

    pub(super) fn set_panel_visibility(&mut self, tab: PanelTab, visible: bool) {
        if tab.route() == PanelRoute::Removed {
            return;
        }
        if !visible
            && let PanelTab::DmControl(id) = &tab
            && let Some(view) = self.views.iter_mut().find(|view| view.id() == id)
        {
            view.cancel_queued_dm_control_edit();
        }
        if let Some(tiles) = &mut self.tiles_workspace {
            tiles.set_visible(tab, visible);
        }
    }

    pub(super) fn panel_visible(&self, tab: &PanelTab) -> bool {
        self.tiles_workspace
            .as_ref()
            .is_some_and(|tiles| tiles.visible(tab))
    }

    /// Group only declared GUI views, never guessed RTC graphs or device roles.
    pub(super) fn navigation_groups(&self) -> Vec<Group<PanelTab>> {
        let mut groups = ViewGroups::new(&self.view_groups);
        for view in &self.views {
            groups.add_view(
                view,
                self.view_group_ids.get(view.id()).map(String::as_str),
                |tab| Some(self.panel_visible(tab)),
                |tab| self.panel_status(tab),
            );
        }
        groups.finish_catalog(
            true,
            |tab| self.panel_visible(tab),
            |tab| self.panel_status(tab),
        )
    }

    fn panel_status(&self, tab: &PanelTab) -> &'static str {
        match tab {
            PanelTab::EventLog => "Recent GUI events",
            PanelTab::FitsInspection => "Local file",
            PanelTab::Graph if self.panel_preview => "unavailable in preview",
            PanelTab::Graph
                if self.client_model.snapshot().connection_status
                    == ConnectionStatus::Connecting =>
            {
                "PipeWire connecting"
            }
            PanelTab::Graph
                if self.client_model.snapshot().connection_status
                    == ConnectionStatus::Connected =>
            {
                "read-only PipeWire topology"
            }
            PanelTab::Graph => "PipeWire disconnected",
            PanelTab::RtcSession | PanelTab::RtcTransaction if self.panel_preview => {
                "RTC controls unavailable in preview"
            }
            PanelTab::RtcSession | PanelTab::RtcTransaction => {
                let snapshot = self.rtc_model.snapshot();
                if !snapshot.connected {
                    "RTC endpoint not selected"
                } else if !snapshot.fresh_status {
                    "RTC endpoint selected · status required"
                } else {
                    "RTC status observed"
                }
            }
            PanelTab::View(id)
            | PanelTab::Instance(id, _)
            | PanelTab::DmControl(id)
            | PanelTab::DmApplied(id)
            | PanelTab::DmOffset(id)
            | PanelTab::DmResidual(id) => self.views.iter().find(|view| view.id() == id).map_or(
                "unavailable configured view",
                |view| {
                    let snapshot = self.client_model.snapshot();
                    match tab.route() {
                        PanelRoute::View(_, role @ ViewRole::Instance(_))
                            if view.has_dm_panels() =>
                        {
                            view.mirror_values(role).map_or("unavailable", |product| {
                                view.dm_product_status(product, snapshot)
                            })
                        }
                        PanelRoute::View(_, ViewRole::Values(product)) => {
                            view.dm_product_status(product, snapshot)
                        }
                        PanelRoute::View(_, ViewRole::ShapeControl) => view
                            .dm_product_status(DeformableMirrorValues::EngineeringOffset, snapshot),
                        PanelRoute::View(_, role)
                            if view.wfs_display(role.instance()).is_some_and(|display| {
                                display != super::workspace::WfsDisplay::Detector
                            }) =>
                        {
                            view.wfs_status(snapshot)
                        }
                        _ => view.status(snapshot),
                    }
                },
            ),
            PanelTab::RtcGraphControls
            | PanelTab::ActuatorLayoutStudy
            | PanelTab::PyramidDifferentialSignalPreview => "unavailable legacy panel",
        }
    }
}

#[cfg(test)]
#[path = "navigation/tests.rs"]
mod tests;
