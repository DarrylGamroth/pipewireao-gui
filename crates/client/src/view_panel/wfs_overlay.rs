//! Explicit pixel-product overlays over shared, immutable preview data.

mod flux;
pub(super) mod frame;
mod native;
mod products;
mod pyramid;
pub(super) mod readout;

use pyramid::fixture::FourFacePyramidFixture;

use super::{
    image_region::image_coordinate_at,
    layout::{measurement_checkboxes, settings_checkbox, show_settings_grid},
    meters,
    shack_hartmann::{
        ShackHartmannFluxScale, ShackHartmannMeasurement, ShackHartmannPresentation,
        fixture::ShackHartmannFixture,
        input::ShackHartmannData,
        render::{flux_scale, image_canvas, paint_overlays, subaperture_at},
    },
};
use crate::settings_search::Section;
use crate::{
    array_display::{AdditionalScale, ScalarFrame, Viewport},
    operator_view::OverlaySpec,
};
use serde::{Deserialize, Serialize};
use std::{cell::OnceCell, rc::Rc};

/// Independent display-only layers for a pixel panel's declared WFS overlay.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(
    tag = "kind",
    content = "layers",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum WfsOverlayPresentation {
    ShackHartmannWavefrontSensor(ShackHartmannPresentation),
    PyramidWavefrontSensor(pyramid::PyramidPresentation),
}

pub(super) enum WfsFixture {
    ShackHartmann(ShackHartmannFixture),
    Pyramid(Box<FourFacePyramidFixture>),
}

impl WfsFixture {
    fn frame(&self, calibrated: bool) -> &dyn ScalarFrame {
        match self {
            Self::ShackHartmann(fixture) => fixture.frame(calibrated),
            Self::Pyramid(fixture) => fixture.frame(calibrated),
        }
    }
}

pub(super) struct WfsOverlay {
    pub(super) catalog: std::sync::Arc<crate::operator_view::ColormapCatalog>,
    pub(super) mode: crate::workspace::WfsDisplay,
    spec: OverlaySpec,
    pub(super) readout: Option<readout::WfsReadout>,
    model: Rc<OnceCell<WfsFixture>>,
    pub(super) presentation: WfsOverlayPresentation,
    preview: bool,
    native: Option<native::NativeShackHartmannData>,
    pub(super) flux_drag_start: std::cell::Cell<Option<(f64, f64)>>,
    meters: std::cell::RefCell<meters::ShackHartmannMeters>,
    native_pyramid: Option<pyramid::native::NativePyramidData>,
}

impl WfsOverlay {
    pub(super) fn new(spec: OverlaySpec, model: Rc<OnceCell<WfsFixture>>) -> Self {
        let presentation = match &spec {
            OverlaySpec::ShackHartmannWavefrontSensor(overlay) => {
                WfsOverlayPresentation::ShackHartmannWavefrontSensor(
                    ShackHartmannPresentation::new(
                        overlay
                            .egui
                            .as_ref()
                            .is_none_or(|presentation| presentation.show_quiver),
                    ),
                )
            }
            OverlaySpec::PyramidWavefrontSensor(overlay) => {
                WfsOverlayPresentation::PyramidWavefrontSensor(pyramid::PyramidPresentation::new(
                    overlay.egui.as_ref(),
                ))
            }
        };
        let native = match &spec {
            OverlaySpec::ShackHartmannWavefrontSensor(spec) => {
                spec.native_layout.clone().map(|layout| {
                    native::NativeShackHartmannData::new(
                        layout,
                        spec.native_products.as_deref().cloned(),
                    )
                })
            }
            _ => None,
        };
        let native_pyramid = match &spec {
            OverlaySpec::PyramidWavefrontSensor(spec) => spec
                .native_layout
                .clone()
                .zip(spec.native_flux.clone())
                .map(|(layout, flux)| pyramid::native::NativePyramidData::new(layout, flux)),
            _ => None,
        };
        Self {
            catalog: Default::default(),
            mode: Default::default(),
            readout: crate::workspace::wfs_products(Some(&spec))
                .and_then(|_| readout::WfsReadout::new(&spec)),
            spec,
            native,
            native_pyramid,
            model,
            presentation,
            preview: false,
            meters: Default::default(),
            flux_drag_start: std::cell::Cell::new(None),
        }
    }

    pub(super) fn set_preview(&mut self, enabled: bool) {
        self.preview =
            enabled && self.spec.instrument().is_none() && !self.spec.has_native_layout();
    }
    pub(super) fn spec(&self) -> &OverlaySpec {
        &self.spec
    }
    pub(super) fn presentation(&self) -> WfsOverlayPresentation {
        self.presentation.clone()
    }

    pub(super) fn restore(&mut self, presentation: &WfsOverlayPresentation) {
        self.flux_drag_start.set(None);
        *self.meters.get_mut() = Default::default();
        if let Some(layers) = self.normalized_layers(presentation) {
            self.presentation = layers;
        }
    }

    pub(super) fn normalized_layers(
        &self,
        presentation: &WfsOverlayPresentation,
    ) -> Option<WfsOverlayPresentation> {
        Some(match (&self.spec, presentation) {
            (
                OverlaySpec::ShackHartmannWavefrontSensor(_),
                WfsOverlayPresentation::ShackHartmannWavefrontSensor(layers),
            ) => {
                let mut layers = layers.clone().normalized();
                layers.flux.resolve(&self.catalog);
                WfsOverlayPresentation::ShackHartmannWavefrontSensor(layers)
            }
            (
                OverlaySpec::PyramidWavefrontSensor(_),
                WfsOverlayPresentation::PyramidWavefrontSensor(layers),
            ) => WfsOverlayPresentation::PyramidWavefrontSensor(layers.clone().normalized()),
            _ => return None,
        })
    }

    pub(super) fn frame(&self, calibrated: bool) -> Option<&dyn ScalarFrame> {
        self.fixture().map(|fixture| fixture.frame(calibrated))
    }

    pub(super) fn has_native_pyramid_flux(&self) -> bool {
        self.native_pyramid.is_some()
    }

    pub(super) fn retained_native_frame(
        &self,
        latest: &crate::client::NdArrayFrameSnapshot,
        now: web_time::Instant,
    ) -> Option<std::sync::Arc<crate::client::NdArrayFrameSnapshot>> {
        if let Some(native) = &self.native_pyramid {
            return native.retained_frame(latest, now);
        }
        self.native.as_ref()?.retained_frame(latest, now)
    }

    pub(super) fn admitted_group_frame(
        &self,
        group: &crate::client::NdArrayObservationGroup,
    ) -> Option<std::sync::Arc<crate::client::NdArrayFrameSnapshot>> {
        if let Some(native) = &self.native_pyramid {
            return native.admitted_group_frame(group);
        }
        self.native.as_ref()?.admitted_group_frame(group)
    }

    fn fixture(&self) -> Option<&WfsFixture> {
        if self.spec.has_native_layout() || self.spec.instrument().is_some() {
            return None;
        }
        self.preview.then(|| {
            self.model.get_or_init(|| match self.spec {
                OverlaySpec::ShackHartmannWavefrontSensor(_) => {
                    WfsFixture::ShackHartmann(ShackHartmannFixture::new())
                }
                OverlaySpec::PyramidWavefrontSensor(_) => {
                    WfsFixture::Pyramid(Box::new(FourFacePyramidFixture::new()))
                }
            })
        })
    }

    fn registered_fixture(&self, dimensions: [u32; 2]) -> Option<&WfsFixture> {
        self.fixture().filter(|fixture| {
            let frame = fixture.frame(false);
            [frame.columns(), frame.rows()] == dimensions
        })
    }

    pub(super) fn matches_measurements(&self, ui: &egui::Ui) -> bool {
        match &self.presentation {
            WfsOverlayPresentation::ShackHartmannWavefrontSensor(_) => {
                crate::settings_search::matches_any(
                    ui,
                    ShackHartmannMeasurement::OPTIONS.map(|(_, label, _)| label),
                )
            }
            WfsOverlayPresentation::PyramidWavefrontSensor(_) => {
                crate::settings_search::matches_any(
                    ui,
                    pyramid::PyramidMeasurement::OPTIONS.map(|(_, label, _)| label),
                ) || crate::settings_search::matches_any(ui, ["Pupil flux"])
            }
        }
    }

    pub(super) fn show_measurement_settings(&mut self, ui: &mut egui::Ui) {
        if matches!(&self.spec, OverlaySpec::PyramidWavefrontSensor(spec) if (spec.native_layout.is_some() || spec.instrument.is_some()) && spec.native_flux.is_none())
        {
            ui.label("Pupil flux");
            ui.weak("Unavailable")
                .on_hover_text("Pupil flux measurements require an owner-published product.");
            ui.end_row();
            return;
        }
        match &mut self.presentation {
            WfsOverlayPresentation::ShackHartmannWavefrontSensor(layers) => {
                measurement_checkboxes(
                    ui,
                    &mut layers.measurements,
                    ShackHartmannMeasurement::OPTIONS,
                );
            }
            WfsOverlayPresentation::PyramidWavefrontSensor(layers) => {
                layers.show_measurement_settings(ui);
            }
        }
    }

    pub(super) fn show_settings(
        &mut self,
        ui: &mut egui::Ui,
        snapshot: &crate::client::ClientSnapshot,
        view_id: &str,
    ) {
        let native = self.spec.has_native_layout();
        if !self.preview && !native {
            ui.weak("Live WFS layers unimplemented; these settings apply to preview only.");
        }
        match &mut self.presentation {
            WfsOverlayPresentation::ShackHartmannWavefrontSensor(layers) => {
                Section::new("Layers")
                    .keywords(
                        "Subapertures Slope vectors Subaperture flux Colour map Validity Opacity",
                    )
                    .id_salt(("wfs-overlay-layers", self.spec.id()))
                    .default_open(true)
                    .show(ui, |ui| {
                        show_settings_grid(ui, "wfs-overlay-layers-grid", |ui| {
                            if let Some(readout) = &self.readout {
                                products::selection_control(ui, readout);
                            }
                            settings_checkbox(ui, &mut layers.show_subapertures, "Subapertures");
                            settings_checkbox(ui, &mut layers.show_slope_vectors, "Slope vectors");
                            settings_checkbox(ui, &mut layers.show_flux, "Subaperture flux");
                            settings_checkbox(ui, &mut layers.show_validity, "Validity");
                            opacity_control(ui, &mut layers.overlay_opacity);
                        });
                    });
                {
                    Section::new("Slope vectors")
                        .keywords("Display scale")
                        .id_salt(("wfs-overlay-vectors", self.spec.id()))
                        .show(ui, |ui| {
                            show_settings_grid(ui, "wfs-overlay-vectors-grid", |ui| {
                                let label = ui.label("Display scale");
                                ui.add(egui::Slider::new(&mut layers.slope_scale, 0.1..=8.0))
                                    .labelled_by(label.id);
                                ui.end_row();
                            });
                        });
                }
            }
            WfsOverlayPresentation::PyramidWavefrontSensor(layers) => {
                layers.show_settings(ui, self.spec.id())
            }
        }
        if matches!(&self.presentation,WfsOverlayPresentation::ShackHartmannWavefrontSensor(layers) if layers.show_flux)
        {
            self.show_flux_settings(ui, snapshot, view_id);
        }
    }

    pub(super) fn flux_colorbar(&self, frame: &dyn ScalarFrame) -> Option<AdditionalScale<'_>> {
        let WfsOverlayPresentation::ShackHartmannWavefrontSensor(layers) = &self.presentation
        else {
            return None;
        };
        if !layers.show_flux {
            return None;
        }
        let (scale, units) = if frame.node_identity().is_some() {
            let native = self.native.as_ref()?;
            (
                native
                    .input(frame)
                    .and_then(|data| flux_scale(&data, &layers.flux)),
                native.units().map(|(_, flux)| flux),
            )
        } else {
            let WfsFixture::ShackHartmann(fixture) =
                self.registered_fixture([frame.columns(), frame.rows()])?
            else {
                return None;
            };
            (flux_scale(fixture, &layers.flux), None)
        };
        Some(Self::flux_bar(layers, &self.flux_drag_start, scale, units))
    }

    fn flux_bar<'a>(
        layers: &'a ShackHartmannPresentation,
        drag: &'a std::cell::Cell<Option<(f64, f64)>>,
        scale: Option<ShackHartmannFluxScale>,
        units: Option<&'a str>,
    ) -> AdditionalScale<'a> {
        AdditionalScale {
            automatic_levels: scale.map(ShackHartmannFluxScale::levels),
            settings: &layers.flux,
            drag_start: drag,
            gradient: ShackHartmannFluxScale::gradient,
            title: "Subaperture flux",
            units: match layers.flux.flux_normalization {
                crate::array_display::FluxNormalization::RelativeToMedian => Some("% of median"),
                crate::array_display::FluxNormalization::None => units,
            },
        }
    }

    pub(super) fn paint(
        &self,
        ui: &egui::Ui,
        response: &egui::Response,
        viewport: Viewport,
        dimensions: [u32; 2],
        frame: &dyn ScalarFrame,
    ) -> bool {
        if frame.node_identity().is_some() {
            if let (
                OverlaySpec::PyramidWavefrontSensor(spec),
                WfsOverlayPresentation::PyramidWavefrontSensor(layers),
            ) = (&self.spec, &self.presentation)
                && let Some(layout) = &spec.native_layout
                && [frame.columns(), frame.rows()] == dimensions
            {
                let flux = self
                    .native_pyramid
                    .as_ref()
                    .and_then(|native| native.values(frame).map(|values| (values, native.units())));
                return pyramid::paint_native(ui, response, viewport, layout, layers, frame, flux);
            }
            if let (Some(native), WfsOverlayPresentation::ShackHartmannWavefrontSensor(layers)) =
                (&self.native, &self.presentation)
                && [frame.columns(), frame.rows()] == dimensions
                && let Some(input) = native.input(frame)
            {
                paint_overlays(ui.painter(), response.rect, viewport, &input, layers);
                let hovered = hover_subaperture(
                    response,
                    viewport,
                    &input,
                    layers,
                    self.readout.as_ref(),
                    Some(frame),
                );
                if let Some(readout) = &self.readout {
                    products::select_and_outline(ui, response, viewport, &input, readout);
                }
                return hovered;
            }
            return false;
        }
        if [frame.columns(), frame.rows()] != dimensions {
            return false;
        }
        let Some(fixture) = self.registered_fixture(dimensions) else {
            return false;
        };
        match (fixture, &self.presentation) {
            (
                WfsFixture::ShackHartmann(fixture),
                WfsOverlayPresentation::ShackHartmannWavefrontSensor(layers),
            ) => {
                paint_overlays(ui.painter(), response.rect, viewport, fixture, layers);
                hover_subaperture(response, viewport, fixture, layers, None, Some(frame))
            }
            (
                WfsFixture::Pyramid(fixture),
                WfsOverlayPresentation::PyramidWavefrontSensor(layers),
            ) => {
                pyramid::paint(ui, response, viewport, fixture, layers, frame);
                false
            }
            _ => false,
        }
    }

    pub(super) fn update(
        &mut self,
        snapshot: &crate::client::ClientSnapshot,
        view_id: &str,
        detector: Option<crate::client::NodeIdentity>,
    ) {
        if let Some(native) = &mut self.native {
            native.update(snapshot, view_id, detector);
        }
        if let Some(native) = &mut self.native_pyramid {
            native.update(snapshot, view_id, detector);
        }
    }
    pub(super) fn request_observations(
        &self,
        view_id: &str,
        intents: &mut Vec<crate::client::ClientIntent>,
    ) {
        if let Some(native) = &self.native {
            native.request_observations(view_id, intents);
        }
        if let Some(native) = &self.native_pyramid {
            native.request_observations(view_id, intents);
        }
    }
    pub(super) fn hide(&mut self, view_id: &str, intents: &mut Vec<crate::client::ClientIntent>) {
        self.flux_drag_start.set(None);
        *self.meters.get_mut() = Default::default();
        if let Some(native) = &mut self.native {
            native.hide(view_id, intents);
        }
        if let Some(native) = &mut self.native_pyramid {
            native.hide(view_id, intents);
        }
    }
    pub(super) fn summary_labels(&self) -> Vec<&'static str> {
        match &self.presentation {
            WfsOverlayPresentation::ShackHartmannWavefrontSensor(layers) => {
                ShackHartmannMeasurement::OPTIONS
                    .iter()
                    .filter(|(measurement, _, _)| layers.measurements.contains(measurement))
                    .map(|(_, label, _)| *label)
                    .collect()
            }
            WfsOverlayPresentation::PyramidWavefrontSensor(layers) => {
                if (self.spec.has_native_layout() || self.spec.instrument().is_some())
                    && self.native_pyramid.is_none()
                {
                    Vec::new()
                } else {
                    layers.measurement_labels().collect()
                }
            }
        }
    }

    pub(super) fn summary_size(&self, ui: &egui::Ui, width: f32) -> (f32, usize) {
        let labels = self.summary_labels();
        match &self.presentation {
            WfsOverlayPresentation::PyramidWavefrontSensor(_) => (
                super::layout::readout_block_height_with_lines(ui, width, labels, 2),
                0,
            ),
            WfsOverlayPresentation::ShackHartmannWavefrontSensor(layers) => {
                let selected = self
                    .readout
                    .as_ref()
                    .map_or(0.0, |_| products::compact_height(ui));
                let channels = layers
                    .measurements
                    .iter()
                    .filter(|m| m.meter().is_some())
                    .count();
                (meters::height(ui, width, labels.len()) + selected, channels)
            }
        }
    }

    pub(super) fn show_summary(
        &self,
        ui: &mut egui::Ui,
        frame: &dyn ScalarFrame,
        strip: Option<meters::Strip>,
    ) {
        if let (Some(native), WfsOverlayPresentation::PyramidWavefrontSensor(layers)) =
            (&self.native_pyramid, &self.presentation)
        {
            pyramid::show_native_summary(
                ui,
                self.spec.id(),
                layers,
                native.summary_values(frame),
                native.units(),
            );
            return;
        }
        if let Some(native) = &self.native {
            if let Some(input) = native.input(frame) {
                self.show_shack_hartmann_summary(ui, frame, strip, input.statistics());
                if let (
                    Some(readout),
                    WfsOverlayPresentation::ShackHartmannWavefrontSensor(layers),
                ) = (&self.readout, &self.presentation)
                {
                    products::show_compact(ui, readout, &input, layers);
                }
            } else {
                self.show_shack_hartmann_summary(ui, frame, strip, None);
            }
            return;
        }
        match self.fixture() {
            Some(WfsFixture::ShackHartmann(fixture)) => {
                self.show_shack_hartmann_summary(ui, frame, strip, fixture.statistics());
            }
            Some(WfsFixture::Pyramid(fixture)) => {
                if let WfsOverlayPresentation::PyramidWavefrontSensor(layers) = &self.presentation {
                    pyramid::show_summary(ui, self.spec.id(), fixture, layers);
                }
            }
            None => {}
        }
    }

    fn show_shack_hartmann_summary(
        &self,
        ui: &mut egui::Ui,
        frame: &dyn ScalarFrame,
        strip: Option<meters::Strip>,
        statistics: Option<super::shack_hartmann::input::SensorStatistics>,
    ) {
        let WfsOverlayPresentation::ShackHartmannWavefrontSensor(layers) = &self.presentation
        else {
            return;
        };
        let mut meters = self.meters.borrow_mut();
        let readings = meters.readings(ui.input(|i| i.time), frame, self.spec.id(), statistics);
        if meters.is_settling() {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(16));
        }
        let reading = |i: usize| readings[i].clone();
        let count = |n: Option<usize>| (n.map_or_else(|| "—".into(), |n| n.to_string()), None);
        use ShackHartmannMeasurement::*;
        let mut items = Vec::new();
        for (measurement, label, _) in ShackHartmannMeasurement::OPTIONS {
            if layers.measurements.contains(&measurement) {
                let (value, level) = match measurement {
                    Subapertures => count(statistics.map(|s| s.total)),
                    Valid => count(statistics.map(|s| s.valid)),
                    MeanFlux => reading(0),
                    SlopeRmsX => reading(1),
                    SlopeRmsY => reading(2),
                    RmsMagnitude => reading(3),
                };
                items.push((label, value, measurement.meter(), level));
            }
        }
        meters::show(ui, strip, items.into_iter());
    }
}

/// Product maps use detector geometry, but have no detector pixel samples.
fn hover_subaperture(
    response: &egui::Response,
    viewport: Viewport,
    data: &dyn ShackHartmannData,
    layers: &ShackHartmannPresentation,
    readout: Option<&readout::WfsReadout>,
    frame: Option<&dyn ScalarFrame>,
) -> bool {
    let Some(position) = response.hover_pos() else {
        return false;
    };
    let Some(index) = subaperture_at(data, response.rect, viewport, position) else {
        return false;
    };
    response.clone().on_hover_ui_at_pointer(|ui| {
        super::hover::show_title(ui, &format!("Subaperture {}", index + 1));
        if let Some(frame) = frame
            && let Some(canvas) = image_canvas(response.rect, viewport)
            && let Some([column, row]) = image_coordinate_at(
                canvas,
                position,
                [frame.columns() as usize, frame.rows() as usize],
            )
        {
            let value = frame.value(row * frame.columns() as usize + column);
            super::hover::show_pixel(ui, column, row, value, frame.integer_values());
        }
        show_lenslet(ui, index, data, readout, layers);
    });
    true
}

fn show_lenslet(
    ui: &mut egui::Ui,
    index: usize,
    data: &dyn ShackHartmannData,
    readout: Option<&readout::WfsReadout>,
    layers: &ShackHartmannPresentation,
) {
    use super::hover::{show_number, show_row};
    if let Some([row, column]) = readout.and_then(|r| r.origins().get(index)) {
        show_row(ui, "Origin", format!("({column}, {row})"));
    }
    let slope = data.slope(index);
    for (axis, label) in ["Slope X", "Slope Y"].into_iter().enumerate() {
        if let Some(value) = slope.map(|s| s[axis]).filter(|v| v.is_finite()) {
            let units = match readout.and_then(readout::WfsReadout::slope_units) {
                Some("detector pixel" | "pixel") => "px",
                other => other.unwrap_or_default(),
            };
            show_number(ui, label, value.into(), units);
        } else {
            show_row(ui, label, "—");
        }
    }
    let valid = data.validity(index);
    if let Some(flux) = data.flux(index).filter(|v| v.is_finite()) {
        let units = match readout.map(readout::WfsReadout::flux_units) {
            Some("calibrated ADU per exposure" | crate::units::ADU_PER_EXPOSURE) => "ADU",
            other => other.unwrap_or_default(),
        };
        show_number(ui, "Flux", flux.into(), units);
        if valid == Some(true)
            && layers.flux.flux_normalization
                == crate::array_display::FluxNormalization::RelativeToMedian
            && let Some(scale) = flux_scale(data, &layers.flux)
        {
            show_number(ui, "Relative flux", scale.display_flux(flux), "% of median");
        }
    } else {
        show_row(ui, "Flux", "—");
    }
    show_row(
        ui,
        "Validity",
        match valid {
            Some(true) => "Valid",
            Some(false) => "Invalid",
            None => "—",
        },
    );
}

fn opacity_control(ui: &mut egui::Ui, opacity: &mut f32) {
    let label = ui.label("Overlay opacity");
    ui.add(egui::Slider::new(opacity, 0.05..=1.0))
        .labelled_by(label.id);
    ui.end_row();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operator_view::{PreviewBinding, ShackHartmannWavefrontSensorOverlay};
    use crate::test_ui::HeadlessContext as _;

    fn output_has_text(output: &egui::FullOutput, expected: &str) -> bool {
        fn contains(shape: &egui::Shape, expected: &str) -> bool {
            match shape {
                egui::Shape::Text(text) => text.galley.text().contains(expected),
                egui::Shape::Vec(shapes) => shapes.iter().any(|shape| contains(shape, expected)),
                _ => false,
            }
        }
        output
            .shapes
            .iter()
            .any(|shape| contains(&shape.shape, expected))
    }

    #[test]
    fn aperture_hover_wins_over_pixel_hover_and_pixels_remain_available_outside_apertures() {
        use crate::array_display::ArrayDisplay;
        use crate::operator_view::ScalarColormap;

        let mut overlay = WfsOverlay::new(spec(), Rc::new(OnceCell::new()));
        overlay.set_preview(true);
        let frame = overlay.frame(false).unwrap();
        let WfsFixture::ShackHartmann(fixture) = overlay.fixture().unwrap() else {
            unreachable!()
        };
        let mut display = ArrayDisplay::new(ScalarColormap::Grayscale);
        let context = egui::Context::default();
        context.global_style_mut(|style| style.interaction.tooltip_delay = 0.0);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(640.0, 480.0));
        let render = |display: &mut ArrayDisplay, pointer: egui::Pos2| {
            let input = egui::RawInput {
                screen_rect: Some(screen),
                events: vec![egui::Event::PointerMoved(pointer)],
                ..Default::default()
            };
            context.run_test_ui(input, |ui| {
                let image = display.show(ui, frame, false).unwrap().unwrap();
                if !overlay.paint(ui, &image.response, image.viewport, image.dimensions, frame) {
                    display.show_image_hover(&image, frame);
                }
            })
        };

        let mut image_rect = None;
        let _ = context.run_test_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ui| {
                let image = display.show(ui, frame, false).unwrap().unwrap();
                image_rect = Some(image.response.rect);
            },
        );
        let image_rect = image_rect.unwrap();
        let aperture = fixture.subapertures[0].center;
        let inside = egui::pos2(
            egui::lerp(image_rect.left()..=image_rect.right(), aperture[0]),
            egui::lerp(image_rect.top()..=image_rect.bottom(), aperture[1]),
        );
        let _ = render(&mut display, inside);
        let aperture_output = render(&mut display, inside);
        assert!(output_has_text(&aperture_output, "Subaperture 1"));
        assert!(output_has_text(&aperture_output, "Slope X"));
        assert!(output_has_text(&aperture_output, "Slope Y"));
        assert!(output_has_text(&aperture_output, "Flux"));
        assert!(output_has_text(&aperture_output, "("));
        assert!(!output_has_text(&aperture_output, "subaperture flux"));
        assert!(!output_has_text(&aperture_output, "Left / middle-drag"));

        let outside = egui::pos2(image_rect.right() - 2.0, image_rect.bottom() - 2.0);
        let _ = render(&mut display, outside);
        let image_output = render(&mut display, outside);
        assert!(output_has_text(&image_output, "("));
        assert!(!output_has_text(&image_output, "Left / middle-drag"));
    }

    fn spec() -> OverlaySpec {
        let binding = PreviewBinding {
            component: "preview-only".to_owned(),
            product: "preview-only".to_owned(),
        };
        OverlaySpec::ShackHartmannWavefrontSensor(ShackHartmannWavefrontSensorOverlay {
            instrument: None,
            id: "wfs".to_owned(),
            native_layout: None,
            native_products: None,
            layout: Some(binding.clone()),
            slopes: Some(binding.clone()),
            flux: Some(binding.clone()),
            validity: Some(binding),
            egui: None,
        })
    }

    #[test]
    fn unresolved_instrument_overlay_cannot_allocate_or_display_preview_geometry() {
        let mut specification = spec();
        let OverlaySpec::ShackHartmannWavefrontSensor(view) = &mut specification else {
            unreachable!()
        };
        view.instrument = Some("shwfs".into());
        view.layout = None;
        view.slopes = None;
        view.flux = None;
        view.validity = None;
        let pyramid = OverlaySpec::PyramidWavefrontSensor(
            crate::operator_view::PyramidWavefrontSensorOverlay {
                native_flux: None,
                id: "pwfs".into(),
                instrument: Some("pwfs".into()),
                native_layout: None,
                regions: None,
                flux: None,
                egui: None,
            },
        );
        for specification in [specification, pyramid] {
            let mut overlay = WfsOverlay::new(specification, Rc::new(OnceCell::new()));
            overlay.set_preview(true);
            assert!(overlay.frame(false).is_none());
            assert!(overlay.native.is_none());
            assert!(overlay.model.get().is_none());
        }
    }

    #[test]
    fn shack_hartmann_measurements_filter_summaries_and_release_empty_space() {
        let mut overlay = WfsOverlay::new(spec(), Rc::new(OnceCell::new()));
        overlay.set_preview(true);
        let context = egui::Context::default();
        for measurements in [
            ShackHartmannMeasurement::OPTIONS
                .map(|(measurement, _, _)| measurement)
                .to_vec(),
            vec![ShackHartmannMeasurement::MeanFlux],
            vec![],
        ] {
            let WfsOverlayPresentation::ShackHartmannWavefrontSensor(layers) =
                &mut overlay.presentation
            else {
                unreachable!()
            };
            layers.measurements = measurements.clone();
            let mut reserved = 0.0;
            let output = context.run_test_ui(egui::RawInput::default(), |ui| {
                reserved = overlay.summary_size(ui, ui.available_width()).0;
                overlay.show_summary(ui, overlay.frame(false).unwrap(), None);
            });
            assert_eq!(reserved == 0.0, measurements.is_empty());
            for (measurement, label, _) in ShackHartmannMeasurement::OPTIONS {
                assert_eq!(
                    output_has_text(&output, label),
                    measurements.contains(&measurement),
                    "{label}"
                );
            }
        }
    }

    #[test]
    fn overlay_measurement_selection_round_trips_and_missing_selection_defaults() {
        let mut layers = ShackHartmannPresentation::new(true);
        for measurements in [vec![ShackHartmannMeasurement::MeanFlux], vec![]] {
            layers.measurements = measurements;
            let presentation = WfsOverlayPresentation::ShackHartmannWavefrontSensor(layers.clone());
            let encoded = serde_yaml_ng::to_string(&presentation).unwrap();
            assert_eq!(
                serde_yaml_ng::from_str::<WfsOverlayPresentation>(&encoded).unwrap(),
                presentation
            );
        }
        let encoded = serde_yaml_ng::to_string(&layers).unwrap();
        let mut without_measurements: serde_yaml_ng::Value =
            serde_yaml_ng::from_str(&encoded).unwrap();
        without_measurements
            .as_mapping_mut()
            .unwrap()
            .remove(serde_yaml_ng::Value::String("measurements".into()));
        let restored: ShackHartmannPresentation =
            serde_yaml_ng::from_value(without_measurements).unwrap();
        assert_eq!(
            restored.measurements,
            ShackHartmannPresentation::new(true).measurements
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn overlay_measurement_selection_round_trips_in_workspace_ron() {
        #[derive(Default)]
        struct Storage(String);
        impl eframe::Storage for Storage {
            fn get_string(&self, _: &str) -> Option<String> {
                Some(self.0.clone())
            }
            fn set_string(&mut self, _: &str, value: String) {
                self.0 = value;
            }
            fn remove_string(&mut self, _: &str) {
                self.0.clear();
            }
            fn flush(&mut self) {}
        }
        let mut storage = Storage::default();
        let mut shack_hartmann = ShackHartmannPresentation::new(true);
        shack_hartmann.measurements = vec![ShackHartmannMeasurement::MeanFlux];
        shack_hartmann
            .flux
            .levels
            .set(Some(crate::array_display::DisplayLevels {
                black: 4.0,
                white: 10.0,
            }));
        let mut pyramid = pyramid::PyramidPresentation::new(None);
        pyramid.measurements.clear();
        for presentation in [
            WfsOverlayPresentation::ShackHartmannWavefrontSensor(shack_hartmann),
            WfsOverlayPresentation::PyramidWavefrontSensor(pyramid),
        ] {
            eframe::set_value(&mut storage, "overlay", &presentation);
            assert_eq!(
                eframe::get_value::<WfsOverlayPresentation>(&storage, "overlay").unwrap(),
                presentation
            );
        }
        storage.0 = "(show_subapertures:true,show_slope_vectors:true,show_flux:false,show_validity:true,overlay_opacity:0.85,slope_scale:1.0)".into();
        assert_eq!(
            eframe::get_value::<ShackHartmannPresentation>(&storage, "overlay").unwrap(),
            ShackHartmannPresentation::new(true)
        );
        storage.0 = "(show_subapertures:true,show_slope_vectors:true,show_flux:true,show_validity:true,overlay_opacity:0.85,slope_scale:1.0,flux_scale:0.25)".into();
        let migrated = eframe::get_value::<ShackHartmannPresentation>(&storage, "overlay")
            .unwrap()
            .normalized();
        let mut expected = ShackHartmannPresentation::new(true);
        expected.show_flux = true;
        assert_eq!(migrated, expected);
        storage.0 = "(show_regions:true,show_region_centers:true,overlay_opacity:0.85)".into();
        assert_eq!(
            eframe::get_value::<pyramid::PyramidPresentation>(&storage, "overlay").unwrap(),
            pyramid::PyramidPresentation::new(None)
        );
    }

    #[test]
    fn disabled_preview_never_exposes_fixture_frames() {
        let model = Rc::new(OnceCell::new());
        let mut overlay = WfsOverlay::new(spec(), model.clone());
        assert!(overlay.frame(false).is_none());
        assert!(model.get().is_none());
        overlay.set_preview(true);
        let frame = overlay.frame(false).unwrap();
        assert_eq!(frame.node_identity(), None);
        assert_eq!([frame.columns(), frame.rows()], [192, 192]);
        overlay.set_preview(false);
        assert!(overlay.frame(false).is_none());
        assert!(overlay.registered_fixture([192, 192]).is_none());
    }

    #[test]
    fn shared_preview_preserves_independent_panel_layers() {
        let model = Rc::new(OnceCell::new());
        let mut first = WfsOverlay::new(spec(), model.clone());
        let mut second = WfsOverlay::new(spec(), model);
        first.set_preview(true);
        second.set_preview(true);
        assert!(Rc::ptr_eq(&first.model, &second.model));
        assert!(std::ptr::eq(
            first.fixture().unwrap(),
            second.fixture().unwrap(),
        ));
        let mut presentation = first.presentation();
        let WfsOverlayPresentation::ShackHartmannWavefrontSensor(layers) = &mut presentation else {
            unreachable!()
        };
        layers.show_slope_vectors = false;
        layers.show_flux = true;
        layers.measurements.clear();
        first.restore(&presentation);
        assert_eq!(first.presentation(), presentation);
        assert_ne!(first.presentation(), second.presentation());
        first.set_preview(false);
        assert!(second.frame(false).is_some());
    }

    #[test]
    fn wrong_overlay_kind_cannot_restore_layers() {
        let mut overlay = WfsOverlay::new(spec(), Rc::new(OnceCell::new()));
        let before = overlay.presentation();
        overlay.restore(&WfsOverlayPresentation::PyramidWavefrontSensor(
            pyramid::PyramidPresentation::new(None),
        ));
        assert_eq!(overlay.presentation(), before);
        assert!(overlay.frame(false).is_none());
    }

    #[test]
    fn incompatible_pixel_dimensions_do_not_paint_overlays() {
        let mut overlay = WfsOverlay::new(spec(), Rc::new(OnceCell::new()));
        overlay.set_preview(true);
        assert!(overlay.registered_fixture([192, 192]).is_some());
        for dimensions in [[384, 192], [192, 384], [0, 192]] {
            assert!(overlay.registered_fixture(dimensions).is_none());
        }
        let draw = |paint: bool| {
            let context = egui::Context::default();
            context.run_test_ui(egui::RawInput::default(), |ui| {
                let response = ui.allocate_response(egui::vec2(200.0, 200.0), egui::Sense::hover());
                if paint {
                    overlay.paint(
                        ui,
                        &response,
                        Viewport::FULL,
                        [384, 192],
                        overlay.frame(false).unwrap(),
                    );
                }
            })
        };
        assert_eq!(draw(false).shapes.len(), draw(true).shapes.len());
    }

    #[test]
    fn native_pixels_never_receive_fixture_layers() {
        use crate::client::{
            ConnectionGeneration, NodeIdentity, SampleBytes, VideoFrameSnapshot, VideoPixelFormat,
        };
        let pyramid = OverlaySpec::PyramidWavefrontSensor(
            crate::operator_view::PyramidWavefrontSensorOverlay {
                native_flux: None,
                id: "pwfs".into(),
                instrument: None,
                native_layout: None,
                regions: Some(crate::operator_view::PreviewBinding {
                    component: "preview".into(),
                    product: "regions".into(),
                }),
                flux: Some(crate::operator_view::PreviewBinding {
                    component: "preview".into(),
                    product: "flux".into(),
                }),
                egui: None,
            },
        );
        for (spec, extent) in [(spec(), 192), (pyramid, 224)] {
            let mut overlay = WfsOverlay::new(spec, Rc::new(OnceCell::new()));
            overlay.set_preview(true);
            let frame = VideoFrameSnapshot {
                metadata_records: Vec::new(),
                trigger_classification: None,
                optical_classification: None,
                acquisition: None,
                source: NodeIdentity::new(ConnectionGeneration(1), 42),
                sample_revision: 0,
                header: None,
                width: extent,
                height: extent,
                format: VideoPixelFormat::Gray8,
                pixels: std::sync::Arc::new(SampleBytes::new(vec![0; (extent * extent) as usize])),
            };
            let draw = |paint: bool| {
                egui::Context::default().run_test_ui(egui::RawInput::default(), |ui| {
                    let response =
                        ui.allocate_response(egui::vec2(200.0, 200.0), egui::Sense::hover());
                    if paint {
                        overlay.paint(ui, &response, Viewport::FULL, [extent, extent], &frame);
                    }
                })
            };
            assert_eq!(draw(false).shapes.len(), draw(true).shapes.len());
        }
    }
    #[test]
    fn native_settings_preserve_all_layer_and_display_controls() {
        let mut declaration = spec();
        let OverlaySpec::ShackHartmannWavefrontSensor(spec) = &mut declaration else {
            unreachable!()
        };
        spec.layout = None;
        spec.slopes = None;
        spec.flux = None;
        spec.validity = None;
        spec.native_layout = Some(crate::operator_view::NativeShackHartmannLayout {
            expected_schema: "pixels".into(),
            detector_shape: [352, 352],
            subaperture_shape: [22, 22],
            subaperture_origins: vec![[0, 0]],
        });
        let mut overlay = WfsOverlay::new(declaration, Rc::new(OnceCell::new()));
        let mut expected = overlay.presentation();
        let WfsOverlayPresentation::ShackHartmannWavefrontSensor(layers) = &mut expected else {
            unreachable!()
        };
        layers.show_slope_vectors = true;
        layers.show_flux = true;
        layers.show_validity = true;
        layers.overlay_opacity = 0.4;
        layers.slope_scale = 2.0;
        overlay.restore(&expected);
        let context = egui::Context::default();
        let _ = context.run_test_ui(egui::RawInput::default(), |ui| {
            overlay.show_settings(ui, &Default::default(), "test")
        });
        assert_eq!(overlay.presentation(), expected);
        assert!(overlay.frame(false).is_none());
        assert!(overlay.model.get().is_none());
    }
}
