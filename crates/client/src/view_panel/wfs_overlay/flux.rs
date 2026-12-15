//! One settings editor for detector overlays and independent flux maps.
use super::{
    ShackHartmannFluxScale as FluxScale, WfsFixture, WfsOverlay, WfsOverlayPresentation,
    flux_scale, show_settings_grid,
};
use crate::{
    array_display::{self, DisplayLevels, Scale},
    client::ClientSnapshot,
    settings_search::Section,
    view_panel::WfsSamples,
};

impl WfsOverlay {
    pub(super) fn show_flux_settings(
        &mut self,
        ui: &mut egui::Ui,
        snapshot: &ClientSnapshot,
        id: &str,
    ) {
        Section::new("Flux colour scale")
            .keywords(concat!(
                "Subaperture flux Colormap Blue–cyan Scale Linear Log Symmetric log ",
                "ASINH Power Percentile Threshold Exponent Black White Reset levels"
            ))
            .matching_child(crate::colormap::matches_settings(ui, &self.catalog))
            .id_salt(("wfs-flux", id))
            .show(ui, |ui| self.flux_options(ui, snapshot, id));
    }

    fn flux_options(&mut self, ui: &mut egui::Ui, snapshot: &ClientSnapshot, id: &str) {
        let WfsOverlayPresentation::ShackHartmannWavefrontSensor(layers) = &self.presentation
        else {
            return;
        };
        let automatic = if let Some(WfsFixture::ShackHartmann(fixture)) = self.fixture() {
            flux_scale(fixture, &layers.flux)
        } else {
            self.readout
                .as_ref()
                .and_then(|r| r.samples(snapshot, id))
                .and_then(|samples| match samples {
                    WfsSamples::Subapertures(rows) => FluxScale::from_samples(&layers.flux, &rows),
                    _ => None,
                })
        };
        let WfsOverlayPresentation::ShackHartmannWavefrontSensor(layers) = &mut self.presentation
        else {
            return;
        };
        let settings = &mut layers.flux;
        let levels = FluxScale::effective(settings, automatic).map(FluxScale::levels);
        show_settings_grid(ui, ("wfs-flux-settings", id), |ui| {
            let label = ui.label("Colormap");
            egui::ComboBox::from_id_salt("flux-colormap")
                .selected_text(FluxScale::palette_name(settings.colormap.as_ref()))
                .show_ui(ui, |ui| {
                    for palette in FluxScale::palettes(&self.catalog) {
                        let label = FluxScale::palette_name(palette.as_ref()).to_owned();
                        ui.selectable_value(&mut settings.colormap, palette, label);
                    }
                })
                .response
                .labelled_by(label.id);
            ui.end_row();
            let mut bounds = levels.unwrap_or(DisplayLevels {
                black: 0.,
                white: 1.,
            });
            if array_display::scale_controls(
                ui,
                &mut settings.scale,
                &mut settings.linear_threshold,
                &mut settings.power_exponent,
                &mut settings.percentile,
                bounds,
            ) {
                settings.levels.set(None);
                self.flux_drag_start.set(None);
                return;
            }
            if levels.is_some() {
                let speed = ((bounds.white - bounds.black).abs() / 200.).max(0.01);
                let mut changed = false;
                for (name, value) in [("Black", &mut bounds.black), ("White", &mut bounds.white)] {
                    let label = ui.label(name);
                    changed |= ui
                        .add(
                            egui::DragValue::new(value)
                                .speed(speed)
                                .update_while_editing(false),
                        )
                        .labelled_by(label.id)
                        .changed();
                    ui.end_row();
                }
                if changed && let Err(error) = settings.set_levels(bounds) {
                    ui.colored_label(ui.visuals().error_fg_color, error);
                    ui.end_row();
                }
            } else if settings.scale == Scale::Log {
                ui.weak("No positive display range");
                ui.end_row();
            }
            let manual = settings.levels.get().is_some();
            ui.label(if manual { "Manual" } else { "Auto" });
            if ui
                .add_enabled(manual, egui::Button::new("Reset levels"))
                .clicked()
            {
                settings.levels.set(None);
                self.flux_drag_start.set(None);
            }
            ui.end_row();
        });
    }
}
