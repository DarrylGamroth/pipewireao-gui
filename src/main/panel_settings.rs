//! Workspace-owned geometry, rendering the focused docked panel's existing controls.

use eframe::egui;
use pipewireao_gui::view_panel::{PanelArea, PanelContent};

use super::{
    PipeWireAoApp,
    panel_routing::{PanelRenderer, PanelRoute},
    workspace::PanelTab,
};

#[cfg(test)]
use crate::workspace::SettingsPopup;

pub(super) fn popup_id() -> egui::Id {
    egui::Id::unique("panel-settings-popup")
}

impl PipeWireAoApp {
    pub(super) fn show_dock_with_settings(&mut self, ui: &mut egui::Ui) {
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

    pub(super) fn active_settings_target(&self) -> Option<PanelTab> {
        self.tiles_workspace
            .as_ref()
            .and_then(super::tiles::TileWorkspace::selected_target)
    }

    pub(super) fn show_active_panel_settings(&mut self, ui: &mut egui::Ui) {
        ui.strong("Settings");
        let Some(target) = self.active_settings_target() else {
            ui.weak("Select a docked view.");
            return;
        };
        self.show_panel_settings(ui, &target);
    }

    pub(super) fn show_panel_settings_popup(&mut self, ctx: &egui::Context) {
        let Some(popup) = self.settings_popup.take() else {
            return;
        };
        if !self
            .tiles_workspace
            .as_ref()
            .is_some_and(|tiles| tiles.admits(&popup.target))
        {
            egui::Popup::close_id(ctx, popup_id());
            return;
        }
        // A dropdown is a separate foreground layer. Choosing an option there
        // must not count as clicking outside the surrounding Settings popup.
        let over_child_popup = egui::Popup::is_any_open(ctx)
            && ctx
                .pointer_interact_pos()
                .and_then(|pos| ctx.layer_id_at(pos))
                .is_some_and(|layer| {
                    layer.order == egui::Order::Foreground && layer.id != popup_id()
                });
        let close_behavior = if over_child_popup {
            egui::PopupCloseBehavior::IgnoreClicks
        } else {
            egui::PopupCloseBehavior::CloseOnClickOutside
        };
        let frame = egui::Frame::popup(&ctx.global_style());
        let margin = frame.total_margin();
        let viewport = ctx.content_rect();
        let width = viewport.width().min(380.0);
        let content_width = (width - margin.left - margin.right).max(1.0);
        let content_height = (viewport.height() - margin.top - margin.bottom).clamp(1.0, 600.0);
        let mut open = true;
        egui::Popup::new(
            popup_id(),
            ctx.clone(),
            egui::PopupAnchor::Position(popup.position),
            popup.layer,
        )
        .open_bool(&mut open)
        .close_behavior(close_behavior)
        .width(width)
        .frame(frame)
        .show(|ui| {
            // Popup::width only seeds the first frame. Keep overflowing widgets
            // inside the scroll area so they cannot resize next frame's sliders.
            ui.set_width(content_width);
            // The area starts with last frame's size. Give the scroll area room
            // to grow when a section opens, then let it shrink to fit the content.
            ui.set_max_height(content_height);
            egui::ScrollArea::both()
                .min_scrolled_height(0.0)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.strong("Settings");
                    self.show_panel_settings(ui, &popup.target);
                });
        });
        if open {
            self.settings_popup = Some(popup);
        }
    }

    fn show_panel_settings(&mut self, ui: &mut egui::Ui, target: &PanelTab) {
        ui.label(target.title(&self.views));
        ui.separator();
        if !target.has_settings() {
            ui.weak("This panel has no settings.");
            return;
        }
        let mut intents = Vec::new();
        let mut rtc_actions = Vec::new();
        let session_matches = self.native_shape_session_matches();
        let graph_session_matches = self.graph_session_matches();
        let rtc_snapshot = self.rtc_model.snapshot();
        let now = ui.input(|input| input.time);
        super::panel_lifecycle::reconcile_controls(&mut self.views, &rtc_snapshot, now);
        let mut renderer = PanelRenderer {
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
        };
        let searchable = match target.route() {
            PanelRoute::Graph | PanelRoute::RtcSession => !self.panel_preview,
            PanelRoute::Profiling(_) | PanelRoute::FitsInspection => true,
            PanelRoute::View(id, _) => renderer
                .views
                .iter()
                .any(|view| view.id() == id && view.kind() != "component_status"),
            _ => false,
        };
        if searchable {
            pipewireao_gui::settings_search::show(ui, target, |ui| {
                renderer.show(ui, target, PanelContent::Settings);
            });
        } else {
            renderer.show(ui, target, PanelContent::Settings);
        }
        let mut lifecycle = super::panel_lifecycle::PanelFrame::default();
        lifecycle.record(target, PanelContent::Settings, &intents, &rtc_actions);
        if lifecycle.complete(
            &mut self.views,
            super::panel_lifecycle::PanelUpdate {
                rtc: &rtc_snapshot,
                session_matches,
                now,
                preview: self.panel_preview,
            },
            &mut intents,
            &mut rtc_actions,
        ) {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_secs_f64(
                    pipewireao_gui::dm_control::ShapeControl::EDIT_INTERVAL,
                ));
        }
        if !self.panel_preview {
            self.process_intents(intents);
            self.discard_hidden_shape_edits(&mut rtc_actions);
            self.process_rtc_actions(rtc_actions);
        }
    }
}

#[cfg(test)]
#[path = "panel_settings/tests.rs"]
mod tests;
