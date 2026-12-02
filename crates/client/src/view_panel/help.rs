//! Gesture help shared by preview and live panel headers and image tooltips.

use super::{DeformableMirrorValues, ViewPanel};
use crate::panel::Panel;

pub(crate) fn show_controls(ui: &mut egui::Ui, rows: &[(&str, &str)]) {
    egui::Grid::new(ui.scope_id().with("panel-controls"))
        .num_columns(2)
        .spacing(egui::vec2(16.0, 6.0))
        .show(ui, |ui| {
            for (action, gesture) in rows {
                ui.label(*action);
                ui.label(*gesture);
                ui.end_row();
            }
        });
}

impl ViewPanel {
    /// Contextual help uses the same renderer for previews and live samples.
    pub fn show_help(&self, ui: &mut egui::Ui) {
        if matches!(self.state, super::ViewState::TimeSeries { .. }) {
            show_controls(
                ui,
                &[
                    ("Source / channels / time window", "Settings"),
                    (
                        "Sample readout",
                        "Hover to track all enabled channels at the nearest sample",
                    ),
                    ("Pause / clear history", "Settings → History"),
                    (
                        "Plot navigation",
                        "Drag to pan; scroll to zoom; double-click to reset",
                    ),
                ],
            );
        } else if let Some(dm) = self.dm() {
            dm.show_help(ui, DeformableMirrorValues::Demanded, false);
        } else if let super::ViewState::NdArray { panel, .. } = &self.state {
            panel.show_help(ui);
        } else if let super::ViewState::VideoSource { panel, .. } = &self.state {
            panel.display.show_controls_help(ui);
        } else {
            show_controls(ui, &[("Properties", "Settings shelf")]);
        }
    }

    /// Show controls and the symbol key for an independent DM value panel.
    pub fn show_dm_values_help(&self, ui: &mut egui::Ui, values: DeformableMirrorValues) {
        if let Some(dm) = self.dm() {
            dm.show_help(ui, values, false);
        }
    }

    /// Show controls and the symbol key for the engineering-offset editor.
    pub fn show_dm_control_help(&self, ui: &mut egui::Ui) {
        if let Some(dm) = self.dm() {
            dm.show_help(ui, DeformableMirrorValues::EngineeringOffset, true);
        }
    }
}
