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
    view_panel::DeformableMirrorValues,
    workspace_navigation::{Action, Group, Panel, ViewGroups},
};

impl PipeWireAoApp {
    pub(super) fn show_panel_navigation(&mut self, ui: &mut egui::Ui) {
        let groups = self.navigation_groups();
        let actions = self.navigation.show(ui, &groups);
        self.process_navigation_actions(actions);
    }

    fn process_navigation_actions(&mut self, actions: Vec<Action<PanelTab>>) {
        for action in actions {
            match action {
                Action::Reveal(tab) => {
                    self.reveal_panel(tab);
                }
                Action::SetVisibility(tab, visible) => self.set_panel_visibility(tab, visible),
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
        let choices = self.panel_choices();
        let panel = |tab: PanelTab| {
            let title = choices
                .iter()
                .find(|(id, _)| id == &tab)
                .expect("workspace hierarchy uses registered panel identities")
                .1
                .clone();
            Panel {
                visible: self.panel_visible(&tab),
                label: match &tab {
                    PanelTab::RtcSession => "Session".into(),
                    PanelTab::RtcTransaction => "Transaction".into(),
                    PanelTab::Graph => "Graph".into(),
                    _ => title.clone(),
                },
                title,
                status: self.panel_status(&tab).into(),
                details: self.panel_details(&tab),
                id: tab,
            }
        };
        let mut groups = vec![Group::new(
            "rtc",
            "RTC",
            vec![panel(PanelTab::RtcSession), panel(PanelTab::RtcTransaction)],
        )];
        let mut views = ViewGroups::new(&self.view_groups);
        for view in &self.views {
            let parent = views.parent(
                self.view_group_ids.get(view.id()).map(String::as_str),
                view.kind(),
            );
            let tabs = super::workspace::view_tabs(view);
            if view.has_dm_panels() {
                let products = tabs
                    .map(|tab| {
                        let PanelRoute::View(_, role) = tab.route() else {
                            unreachable!("configured mirror tabs route to a view");
                        };
                        let mut product = panel(tab);
                        product.label = role.label().into();
                        product
                    })
                    .collect();
                parent.groups.push(Group::new(
                    format!("view.{}", view.id()),
                    view.title(),
                    products,
                ));
            } else {
                parent.panels.extend(tabs.map(&panel));
            }
        }
        groups.extend(views.finish());
        groups.push(Group::new(
            "graph",
            "PipeWire",
            vec![panel(PanelTab::Graph)],
        ));
        groups.push(Group::new(
            "diagnostics",
            "Diagnostics",
            vec![panel(PanelTab::EventLog)],
        ));
        groups.push(Group::new(
            "local-files",
            "Local files",
            vec![panel(PanelTab::FitsInspection)],
        ));
        groups
    }

    fn panel_details(&self, tab: &PanelTab) -> String {
        match tab {
            PanelTab::FitsInspection => {
                "Read-only local array inspection; currently supports FITS.".into()
            }
            PanelTab::RtcSession => {
                "Connection, observed session state, execution-group requests and RTC controls in Settings.".into()
            }
            PanelTab::View(id)
            | PanelTab::DmControl(id)
            | PanelTab::DmApplied(id)
            | PanelTab::DmOffset(id)
            | PanelTab::DmResidual(id) => {
                self.views.iter().find(|view| view.id() == id).map_or_else(
                    || format!("Unavailable configured view: {id}"),
                    |view| {
                        let binding = match tab.route() {
                            PanelRoute::View(_, ViewRole::Values(values)) => {
                                view.dm_product_source_binding(values)
                            }
                            PanelRoute::View(_, ViewRole::ShapeControl) => view
                                .dm_product_source_binding(
                                    DeformableMirrorValues::EngineeringOffset,
                                ),
                            _ => view.source_binding(),
                        };
                        let source = binding.map_or_else(String::new, |source| {
                            format!(
                                "Node name: {}\nMedia name: {}",
                                source.node_name, source.media_name
                            )
                        });
                        let declarations = view
                            .preview_bindings()
                            .into_iter()
                            .map(|(role, binding)| {
                                format!(
                                    "Preview {}: {} / {}",
                                    role.label(),
                                    binding.component,
                                    binding.product
                                )
                            })
                            .collect::<Vec<_>>()
                            .join("\n");
                        let component = view.target_component().unwrap_or("");
                        format!(
                            "{} · {}\n{source}\n{declarations}\n{component}",
                            view.id(),
                            view.kind()
                        )
                    },
                )
            }
            _ => String::new(),
        }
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
                    "RTC status observed · updates require opt-in"
                }
            }
            PanelTab::View(id)
            | PanelTab::DmControl(id)
            | PanelTab::DmApplied(id)
            | PanelTab::DmOffset(id) => self
                .views
                .iter()
                .find(|view| view.id() == id)
                .map_or("unavailable configured view", |view| {
                    view.status(self.client_model.snapshot())
                }),
            PanelTab::DmResidual(id) => self.views.iter().find(|view| view.id() == id).map_or(
                "unavailable configured view",
                |view| {
                    view.dm_product_status(
                        DeformableMirrorValues::Residual,
                        self.client_model.snapshot(),
                    )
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
