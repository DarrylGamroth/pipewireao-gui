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
    view_panel::DeformableMirrorValues,
    workspace_navigation::{Action, Group, ViewGroups},
};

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
        let actions = self.navigation.show_with_header(ui, &groups, |ui| {
            let enabled = view.is_some_and(|(view, role)| view.can_add_view(role));
            add = ui.add_enabled_ui(enabled, |ui| {
                panel_actions::workspace_button(ui, Icon::Add, "Add view")
                    .on_hover_text("Open another view of the selected source with independent display settings")
                    .on_disabled_hover_text("Select a panel that supports extra views")
                    .clicked()
            }).inner;
            arrange = panel_actions::workspace_button(ui, Icon::Arrange, "Arrange layout…").clicked();
        });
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

    pub(super) fn edit_workspace_view(&mut self, target: &PanelTab, remove: bool) {
        let PanelRoute::View(id, role) = target.route() else {
            return;
        };
        let Some(tiles) = &mut self.tiles_workspace else {
            return;
        };
        let Some(view) = self.views.iter_mut().find(|view| view.id() == id) else {
            return;
        };
        if remove {
            let Some(removed) = view.remove_view(role.instance()) else {
                return;
            };
            tiles.remove_view(&removed);
            self.arrange_ui.remove_view(&removed);
            self.settings_popup = None;
            let tab = tiles
                .selected_target()
                .unwrap_or_else(|| PanelTab::View(id.to_owned()));
            self.navigation.select(tab);
        } else if let Some(tab) = view.add_view(role) {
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
