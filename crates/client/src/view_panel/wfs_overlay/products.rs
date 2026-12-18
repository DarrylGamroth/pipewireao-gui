//! Independent SHWFS maps reuse the detector renderer, hit testing and units.
use super::{
    ShackHartmannData, ShackHartmannPresentation, Viewport, WfsOverlayPresentation,
    hover_subaperture, image_canvas, subaperture_at,
};
use crate::{
    client::{ClientIntent, ClientSnapshot, SHACK_HARTMANN_PRODUCT_ROLES},
    view_panel::{
        DATA_UNAVAILABLE, PanelContent, SubapertureMeasurement, ViewPanel, WfsReadout, WfsSamples,
        layout::{DATA_AVAILABLE, show_settings_grid},
        shack_hartmann::{
            input::{SensorStatistics, SubapertureGeometry},
            render::subaperture_region,
        },
    },
    workspace::WfsDisplay,
};

impl ViewPanel {
    pub fn wfs_status(&self, snapshot: &ClientSnapshot) -> &'static str {
        let Some(readout) = self.overlay().and_then(|overlay| overlay.readout.as_ref()) else {
            return DATA_UNAVAILABLE;
        };
        if snapshot.ndarray_observation_group(self.id()).is_some() {
            DATA_AVAILABLE
        } else {
            readout.missing_samples_status(snapshot)
        }
    }

    pub(crate) fn request_wfs_only(
        &mut self,
        snapshot: &ClientSnapshot,
        intents: &mut Vec<ClientIntent>,
    ) {
        // A hidden detector must release its pixels, summary, indicators and
        // cached frame, without stopping/restarting the still-visible maps.
        let mut stops = Vec::new();
        self.pause_observations(&mut stops);
        intents.extend(stops.into_iter().filter(|intent| match intent {
            ClientIntent::StopObservation { observation, .. } => {
                !SHACK_HARTMANN_PRODUCT_ROLES.contains(&observation.binding)
            }
            _ => true,
        }));
        if !self.panel_preview
            && let Some(readout) = self.overlay().and_then(|overlay| overlay.readout.as_ref())
        {
            intents.extend(readout.observe(snapshot, self.id()));
        }
    }

    pub(crate) fn show_wfs_product(
        &mut self,
        ui: &mut egui::Ui,
        product: WfsDisplay,
        snapshot: &ClientSnapshot,
        content: PanelContent,
    ) {
        if content != PanelContent::Settings
            && let Some(health) = self.health.get(&product.binding())
        {
            health.schedule(ui);
            if health.stale() {
                crate::view_panel::layout::show_panel_header(
                    ui,
                    crate::view_panel::DATA_STALE,
                    |_| {},
                );
            }
        }
        let id = self.id().to_owned();
        let Some(overlay) = self.overlay_mut() else {
            return;
        };
        if product == WfsDisplay::Flux && content != PanelContent::Display {
            overlay.show_flux_settings(ui, snapshot, &id);
        }
        let (
            Some(readout),
            Some(native),
            WfsOverlayPresentation::ShackHartmannWavefrontSensor(layers),
        ) = (&overlay.readout, &overlay.native, &mut overlay.presentation)
        else {
            if content == PanelContent::Settings {
                ui.weak(DATA_UNAVAILABLE);
            } else {
                let (canvas, _) = ui.allocate_exact_size(ui.available_size(), egui::Sense::hover());
                crate::view_panel::layout::paint_data_status(ui, canvas, 4.0, DATA_UNAVAILABLE);
            }
            return;
        };
        if content != PanelContent::Display {
            show_settings_grid(ui, ("wfs-map", &id, product), |ui| {
                selection_control(ui, readout);
                if product == WfsDisplay::Slopes {
                    let label = ui.label("Display scale");
                    ui.add(egui::Slider::new(&mut layers.slope_scale, 0.1..=8.0))
                        .labelled_by(label.id);
                    ui.end_row();
                }
            });
            ui.weak(units(readout));
            if content == PanelContent::Settings {
                return;
            }
        }
        let samples = match readout.samples(snapshot, &id) {
            Some(WfsSamples::Subapertures(samples)) => samples,
            _ => {
                ui.weak(format!(
                    "{} · Geometry only",
                    readout.missing_samples_status(snapshot)
                ));
                Vec::new()
            }
        };
        let data = MapInput {
            readout,
            geometry: &native.geometry,
            samples: &samples,
        };
        let Some(layout) = readout.shack_hartmann_layout() else {
            return;
        };
        let available = ui.available_size();
        let height = (available.y - compact_height(ui)).max(0.0);
        let [rows, cols] = layout.detector_shape.map(|v| v as f32);
        let bar_width = if product == WfsDisplay::Flux && available.x >= 160.0 {
            64.0
        } else {
            0.0
        };
        let scale = ((available.x - bar_width) / cols).min(height / rows);
        if scale > 0.0 {
            let size = egui::vec2(cols, rows) * scale;
            let (rect, _) =
                ui.allocate_exact_size(egui::vec2(available.x, height), egui::Sense::hover());
            let canvas = egui::Rect::from_center_size(
                rect.center() - egui::vec2(bar_width * 0.5, 0.0),
                size,
            );
            let response = ui.interact(
                canvas,
                ui.scope_id().with((&id, product)),
                egui::Sense::click(),
            );
            let mut presentation = ShackHartmannPresentation::new(product == WfsDisplay::Slopes);
            presentation.show_flux = product == WfsDisplay::Flux;
            if bar_width > 0.0 {
                let rect = egui::Rect::from_min_size(
                    canvas.right_top() + egui::vec2(6.0, 0.0),
                    egui::vec2(bar_width - 6.0, canvas.height()),
                );
                super::WfsOverlay::flux_bar(
                    layers,
                    &overlay.flux_drag_start,
                    super::flux_scale(&data, &layers.flux),
                    Some(readout.flux_units()),
                )
                .show(ui, rect, response.id.with("flux-scale"));
            }
            presentation.flux = layers.flux.clone();
            presentation.show_subapertures = !presentation.show_flux || samples.is_empty();
            presentation.slope_scale = layers.slope_scale;
            presentation.overlay_opacity = 1.0;
            ui.painter().rect_filled(canvas, 0.0, egui::Color32::BLACK);
            // Flux is continuous across lenslets. Validity rings would mask the
            // fill and obscure small slope vectors on the separate maps.
            crate::view_panel::shack_hartmann::render::paint_layers(
                ui.painter(),
                canvas,
                Viewport::FULL,
                &data,
                &presentation,
                false,
            );
            hover_subaperture(
                &response,
                Viewport::FULL,
                &data,
                layers,
                Some(readout),
                None,
            );
            select_and_outline(ui, &response, Viewport::FULL, &data, readout);
        }
        show_compact(ui, readout, &data, layers);
    }
}

pub(super) fn selection_control(ui: &mut egui::Ui, readout: &WfsReadout) {
    let label = ui.label("Subaperture");
    let mut selected = readout.selected() + 1;
    if ui
        .add(egui::DragValue::new(&mut selected).range(1..=readout.origins().len()))
        .labelled_by(label.id)
        .changed()
    {
        readout.select(selected.saturating_sub(1));
    }
    ui.end_row();
}

pub(super) fn select_and_outline(
    ui: &egui::Ui,
    response: &egui::Response,
    viewport: Viewport,
    data: &dyn ShackHartmannData,
    readout: &WfsReadout,
) {
    if let Some(position) = response.hover_pos()
        && ui.input(|input| input.pointer.primary_clicked())
        && let Some(index) = subaperture_at(data, response.rect, viewport, position)
    {
        readout.select(index);
        ui.ctx().request_repaint();
    }
    if let Some(region) = data
        .geometry(readout.selected())
        .and_then(subaperture_region)
        && let Some(full) = image_canvas(response.rect, viewport)
    {
        ui.painter().with_clip_rect(response.rect).rect_stroke(
            region.canvas_rect(full),
            0.0,
            (2.0, egui::Color32::YELLOW),
            egui::StrokeKind::Inside,
        );
    }
}

fn units(readout: &WfsReadout) -> String {
    format!(
        "Slopes ({})\nFlux ({})",
        readout.slope_units().unwrap_or("—"),
        readout.flux_units()
    )
}

pub(super) fn compact_height(ui: &egui::Ui) -> f32 {
    ui.spacing()
        .interact_size
        .y
        .max(ui.text_style_height(&egui::TextStyle::Body))
        + ui.spacing().item_spacing.y
}

pub(super) fn show_compact(
    ui: &mut egui::Ui,
    readout: &WfsReadout,
    data: &dyn ShackHartmannData,
    layers: &ShackHartmannPresentation,
) {
    let i = readout.selected();
    let count = format!("{} / {}", i + 1, readout.origins().len());
    let (validity, color) = match data.validity(i) {
        Some(false) => ("Invalid", ui.visuals().warn_fg_color),
        Some(true) => ("Valid", ui.visuals().text_color()),
        None => ("—", ui.visuals().weak_text_color()),
    };
    let text = |label: &str, color| {
        ui.painter().layout_no_wrap(
            label.to_owned(),
            egui::TextStyle::Body.resolve(ui.style()),
            color,
        )
    };
    let label = text("Subaperture", ui.visuals().text_color());
    let count = text(&count, ui.visuals().text_color());
    let state = text(validity, color);
    let gap = ui.spacing().item_spacing.x;
    let width = count.size().x + gap + state.size().x;
    let full = width + gap + label.size().x;
    let response = ui
        .horizontal(|ui| {
            let show_label = full <= ui.available_width();
            let used = if show_label { full } else { width };
            ui.add_space(((ui.available_width() - used) * 0.5).max(0.0));
            if show_label {
                ui.label(label);
            }
            ui.label(count);
            ui.label(state);
        })
        .response;
    response.on_hover_ui(|ui| {
        crate::view_panel::hover::show_title(ui, &format!("Selected subaperture {}", i + 1));
        super::show_lenslet(ui, i, data, Some(readout), layers);
    });
}

struct MapInput<'a> {
    readout: &'a WfsReadout,
    geometry: &'a [SubapertureGeometry],
    samples: &'a [SubapertureMeasurement],
}

impl ShackHartmannData for MapInput<'_> {
    fn len(&self) -> usize {
        self.geometry.len()
    }
    fn geometry(&self, i: usize) -> Option<SubapertureGeometry> {
        self.geometry.get(i).copied()
    }
    fn statistics(&self) -> Option<SensorStatistics> {
        None
    }
    fn slope(&self, i: usize) -> Option<[f32; 2]> {
        self.samples.get(i)?.slope
    }
    fn slope_display(&self, i: usize) -> Option<[f32; 2]> {
        self.readout.slope_display(self.samples.get(i)?)
    }
    fn validity(&self, i: usize) -> Option<bool> {
        Some(self.samples.get(i)?.valid)
    }
    fn flux(&self, i: usize) -> Option<f32> {
        self.samples.get(i)?.flux
    }
}
