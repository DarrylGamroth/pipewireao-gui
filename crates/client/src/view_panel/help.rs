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
        if self.is_simulator() {
            ui.label(super::SimulatorSummary::HELP);
            return;
        }
        if let super::ViewState::TimeSeries { spec, panel } = &self.state {
            const NAVIGATION: &str = "Drag to pan, scroll to zoom, or double-click to reset";
            if spec.is_spectrum() {
                ui.label("Each spectrum uses consecutive source samples. A gap restarts averaging. Frequencies follow the source clock.");
                show_controls(
                    ui,
                    &[
                        (
                            "Band RMS",
                            "Settings → Spectrum → Minimum and Maximum in Hz. Zero maximum follows Nyquist.",
                        ),
                        ("Peak", "Strongest non-DC bin in the selected band"),
                        (
                            "Data stale",
                            "No new source sample for 3 seconds. Live display resumes automatically.",
                        ),
                        (
                            "Freeze spectrum",
                            "Hold this view while the analysis graph continues",
                        ),
                        (
                            "FFT and averages",
                            "Settings → Estimator shows the shared graph configuration",
                        ),
                        ("Export", "Save the full spectrum in source units as CSV"),
                    ],
                );
            } else if spec.indicator().is_some() {
                ui.label("Shows the current state published by the source.");
                show_controls(ui, &[("Source details", "Settings → Details")]);
            } else if spec.is_xy() {
                let navigation = if panel.xy_range(spec).is_some() {
                    "Turn on Autoscale in Settings → Plot range to pan or zoom"
                } else {
                    NAVIGATION
                };
                show_controls(
                    ui,
                    &[
                        ("X/Y channels", "Settings → X/Y axes"),
                        (
                            "Trail",
                            "Older samples fade. The red dot marks the latest sample.",
                        ),
                        (
                            "Sample readout",
                            "Hover near a point to read its X, Y, and time",
                        ),
                        ("Plot range", "Settings → Plot range"),
                        ("Plot navigation", navigation),
                        ("Time window / pause / clear history", "Settings → History"),
                    ],
                );
            } else {
                show_controls(
                    ui,
                    &[
                        ("Source / channels", "Settings"),
                        (
                            "Sample readout",
                            "Hover to read enabled channels at the nearest sample in time",
                        ),
                        ("Time window / pause / clear history", "Settings → History"),
                        ("Plot navigation", NAVIGATION),
                    ],
                );
            }
        } else if let Some(dm) = self.dm() {
            dm.show_help(ui, DeformableMirrorValues::Demanded, false);
        } else if let super::ViewState::NdArray { panel, .. } = &self.state {
            panel.show_help(ui);
        } else if let super::ViewState::VideoSource { panel, .. } = &self.state {
            panel.display.show_controls_help(ui);
        } else {
            show_controls(ui, &[("Properties", "Settings shelf")]);
        }
        if self.overlay().is_some_and(|overlay| {
            matches!(
                overlay.spec(),
                crate::operator_view::OverlaySpec::PyramidWavefrontSensor(_)
            )
        }) {
            ui.separator();
            ui.label("Each pupil’s outline and flux trace share a colour. The readout shows raw flux and its percentage of the four-pupil total. A missing or zero total has no percentage. Hover over a pupil for flux from the displayed exposure.");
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
