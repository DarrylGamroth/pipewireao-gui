//! Shared display-only transforms and query-region interaction for scalar arrays.

mod frame;
mod histogram;
#[cfg(test)]
mod measurement_tests;
mod measurements;
mod presentation;
mod range;
mod render;
mod scale;
mod textures;

use std::{cell::Cell, sync::Arc};

use egui;

pub(crate) use frame::{NdArrayPlane, ScalarFrame};
use measurements::StatisticsCache;
#[cfg(test)]
use measurements::region_statistics;
pub use measurements::{MeasurementScope, Measurements, RegionStatistic};
pub use presentation::{ArrayPresentation, DisplayLevels, QueryRegion, ScaleSettings, Viewport};
pub(crate) use range::range_controls;
pub use range::{DetectorMonitor, DetectorScale, DisplayRange, FluxNormalization};
pub use render::{DEFAULT_SCALE_PERCENTILE, SCALE_PERCENTILE_RANGE};
pub(crate) use render::{format_level, percentile_bounds, select_quantile};

pub(crate) struct AdditionalScale<'a> {
    pub automatic_levels: Option<DisplayLevels>,
    pub settings: &'a ScaleSettings,
    pub drag_start: &'a Cell<Option<(f64, f64)>>,
    pub gradient: fn(f64) -> [u8; 3],
    pub title: &'a str,
    pub units: Option<&'a str>,
}

const COLORBAR_HELP: &str = "Left drag vertically for brightness and horizontally for contrast. Double-click to reset levels.";

impl AdditionalScale<'_> {
    pub(crate) fn show(&self, ui: &egui::Ui, rect: egui::Rect, id: egui::Id) {
        let title = match self.units {
            Some(units) => format!("{} ({units})", self.title),
            None => self.title.to_owned(),
        };
        let response = ui
            .interact(rect, id, egui::Sense::click_and_drag())
            .on_hover_text(format!("{title}\n{COLORBAR_HELP}"));
        let levels = self.update(&response);
        crate::scalar_viewport::paint_colorbar_with(
            ui,
            rect,
            levels.map(|levels| (levels.black, levels.white)),
            egui::Align::Min,
            self.settings.flux_normalization.suffix(),
            |value| {
                let [r, g, b] = self.settings.rgb(f64::from(value) / 255.0, self.gradient);
                egui::Color32::from_rgb(r, g, b)
            },
        );
    }

    fn update(&self, response: &egui::Response) -> Option<DisplayLevels> {
        if response.double_clicked_by(egui::PointerButton::Primary) {
            self.settings.reset_levels();
            self.drag_start.set(None);
        }
        if self.settings.flux_normalization == FluxNormalization::RelativeToMedian
            && self.automatic_levels.is_none()
        {
            self.drag_start.set(None);
            return None;
        }
        if let Some(levels) = self.settings.effective_levels(self.automatic_levels) {
            let mut start = self.drag_start.get();
            if let Some(((black, white), delta)) =
                colorbar_drag(response, (levels.black, levels.white), &mut start)
            {
                let (black, white) = dragged_levels(black, white, delta, response.rect.height());
                // Ignore drags outside the domain of the selected scale.
                let _ = self.settings.set_levels(DisplayLevels { black, white });
            }
            self.drag_start.set(start);
        }
        self.settings.effective_levels(self.automatic_levels)
    }
}

fn colorbar_drag(
    response: &egui::Response,
    levels: (f64, f64),
    start: &mut Option<(f64, f64)>,
) -> Option<((f64, f64), egui::Vec2)> {
    let primary = egui::PointerButton::Primary;
    if response.drag_started_by(primary) {
        *start = Some(levels);
    }
    let drag = if response.dragged_by(primary) {
        start.zip(response.total_drag_delta())
    } else {
        None
    };
    if response.drag_stopped_by(primary) {
        *start = None;
    }
    drag
}

use render::*;
pub use scale::{Normalization, POWER_EXPONENT_RANGE, Scale, default_power_exponent};
use scale::{automatic_threshold, valid_power_exponent};

use crate::operator_view::ScalarColormap;
use crate::settings_search::Section;
use crate::view_panel::layout::{
    measurement_checkboxes, settings_checkbox, settings_combo, show_settings_grid,
};
use crate::view_panel::meters;

const WHOLE_IMAGE_LABEL: &str = "Whole image";

#[derive(Clone, Debug, Eq, PartialEq)]
struct RenderKey {
    source: Option<crate::client::NodeIdentity>,
    sample_revision: u64,
    colormap: ScalarColormap,
    scale: Scale,
    linear_threshold: Option<u64>,
    power_exponent: u64,
    black: u64,
    white: u64,
}

/// Geometry of the image drawn in this UI frame, before input updates the view.
pub(crate) struct DisplayedImage {
    pub(crate) response: egui::Response,
    pub(crate) viewport: Viewport,
    pub(crate) dimensions: [u32; 2],
}

impl DisplayLevels {
    pub(crate) fn automatic(frame: &dyn ScalarFrame, scale: Scale, percentile: f64) -> Self {
        let (mut black, white) = scale_range(frame, percentile);
        if scale == Scale::Log && white > 0.0 && black <= 0.0 {
            let count = frame.validate().expect("validated scalar frame");
            if let Some(positive) = (0..count)
                .map(|index| frame.value(index))
                .filter(|value| value.is_finite() && *value > 0.0)
                .min_by(f64::total_cmp)
            {
                black = positive.min(white * 0.1).max(f64::MIN_POSITIVE);
            }
        }
        Self { black, white }
    }
}

pub(crate) struct ArrayDisplay {
    colormap: ScalarColormap,
    catalog: std::sync::Arc<crate::operator_view::ColormapCatalog>,
    scale: Scale,
    linear_threshold: Option<f64>,
    power_exponent: f64,
    show_overview: bool,
    pub(crate) spot_layers: crate::view_panel::SpotLayers,
    normalization: Option<Normalization>,
    black: f64,
    white: f64,
    pub(crate) detector: DetectorScale,
    monitor: DetectorMonitor,
    range: DisplayRange,
    levels_initialized: bool,
    levels_sample: Option<(Option<crate::client::NodeIdentity>, u64, Option<usize>)>,
    scale_percentile: f64,
    rendered: Option<RenderKey>,
    texture: Option<Arc<egui::TextureHandle>>,
    query_enabled: bool,
    measurements: Measurements,
    whole_statistics: StatisticsCache,
    query_statistics: StatisticsCache,
    meters: [meters::Meter; 2],
    query_region: Option<QueryRegion>,
    histogram_scope: Option<MeasurementScope>,
    histogram_log_scale: bool,
    histogram_bins: usize,
    histogram: histogram::HistogramCache,
    query_anchor: Option<[u32; 2]>,
    colorbar_drag_start: Option<(f64, f64)>,
    viewport: Viewport,
    viewport_dimensions: Option<[u32; 2]>,
}

/// Shared detector and lenslet controls. A new stretch or percentile needs
/// fresh automatic bounds, while editing an exponent keeps the current limits.
pub(crate) fn scale_controls(
    ui: &mut egui::Ui,
    scale: &mut Scale,
    linear_threshold: &mut Option<f64>,
    power_exponent: &mut f64,
    scale_percentile: &mut f64,
    limits: DisplayLevels,
) -> bool {
    let label = ui.label("Scale");
    let previous_scale = *scale;
    egui::ComboBox::from_id_salt("array-scale-mode")
        .selected_text(scale.label())
        .show_ui(ui, |ui| {
            for choice_mode in Scale::ALL {
                let choice = ui.selectable_value(scale, choice_mode, choice_mode.label());
                if choice_mode == Scale::Log {
                    choice.on_hover_text("Positive values only");
                }
            }
        })
        .response
        .labelled_by(label.id);
    ui.end_row();
    if matches!(*scale, Scale::SymmetricLog | Scale::Asinh) {
        let label = ui.label("Linear threshold");
        let mut threshold =
            linear_threshold.unwrap_or_else(|| automatic_threshold(limits.black, limits.white));
        let speed = threshold * 0.01;
        ui.horizontal(|ui| {
            if ui
                .add(
                    egui::DragValue::new(&mut threshold)
                        .range(f64::MIN_POSITIVE..=f64::MAX)
                        .speed(speed)
                        .custom_formatter(|value, _| format!("{value:.3e}")),
                )
                .labelled_by(label.id)
                .changed()
            {
                *linear_threshold = Some(threshold);
                ui.ctx().request_repaint();
            }
            if ui
                .small_button("↺")
                .on_hover_text("Auto: 1% of the display range magnitude")
                .clicked()
            {
                *linear_threshold = None;
                ui.ctx().request_repaint();
            }
        });
        ui.end_row();
    }

    if *scale == Scale::Power {
        let label = ui.label("Exponent");
        ui.add(
            egui::DragValue::new(power_exponent)
                .range(POWER_EXPONENT_RANGE)
                .speed(0.01),
        )
        .labelled_by(label.id);
        ui.end_row();
    }

    let label = ui.label("Percentile");
    let previous = *scale_percentile;
    let mut percentile = previous;
    let escape = ui.input(|input| input.key_pressed(egui::Key::Escape));
    let response = ui
        .add(
            egui::DragValue::new(&mut percentile)
                .range(SCALE_PERCENTILE_RANGE)
                .speed(0.01)
                .max_decimals(2)
                .suffix("%")
                .update_while_editing(false),
        )
        .labelled_by(label.id)
        .on_hover_text("Black: 100 − p · White: p");
    let cancel_id = response.id.with("cancelled-percentile-edit");
    let cancelled = ui
        .data_mut(|data| data.remove_temp::<bool>(cancel_id))
        .unwrap_or(false);
    if escape && response.lost_focus() {
        // egui 0.37 retains DragValue's text until the following focus-loss
        // pass. Discard that delayed commit as well as the Escape frame.
        ui.data_mut(|data| data.insert_temp(cancel_id, true));
    } else if !cancelled {
        *scale_percentile = percentile;
    }
    ui.end_row();
    *scale != previous_scale || *scale_percentile != previous
}

impl ArrayDisplay {
    pub(crate) fn new(colormap: ScalarColormap) -> Self {
        Self {
            colormap,
            catalog: Default::default(),
            scale: Scale::Linear,
            linear_threshold: None,
            power_exponent: default_power_exponent(),
            show_overview: true,
            spot_layers: Default::default(),
            normalization: None,
            black: 0.0,
            white: 1.0,
            detector: Default::default(),
            monitor: Default::default(),
            range: DisplayRange::Hold,
            levels_initialized: false,
            levels_sample: None,
            scale_percentile: DEFAULT_SCALE_PERCENTILE,
            rendered: None,
            texture: None,
            query_enabled: false,
            measurements: Measurements::default(),
            whole_statistics: StatisticsCache::default(),
            query_statistics: StatisticsCache::default(),
            meters: Default::default(),
            query_region: None,
            histogram_scope: None,
            histogram_log_scale: false,
            histogram_bins: histogram::DEFAULT_BINS,
            histogram: Default::default(),
            query_anchor: None,
            colorbar_drag_start: None,
            viewport: Viewport::FULL,
            viewport_dimensions: None,
        }
    }

    pub(crate) fn copy_with_settings(&self, saved: &ArrayPresentation) -> Self {
        let mut display = Self::new(self.colormap.clone());
        display.set_colormaps(self.catalog.clone());
        display.restore_presentation(saved);
        display
    }

    pub(crate) fn set_colormaps(
        &mut self,
        catalog: std::sync::Arc<crate::operator_view::ColormapCatalog>,
    ) {
        self.colormap = catalog
            .resolve(self.colormap.id())
            .unwrap_or(ScalarColormap::Grayscale);
        self.catalog = catalog;
        self.rendered = None;
    }

    pub(crate) fn invalidate_source_frame(&mut self) {
        self.rendered = None;
        self.levels_sample = None;
        self.meters = Default::default();
        self.whole_statistics.clear();
        self.query_statistics.clear();
        self.histogram.clear();
        self.normalization = None;
        self.texture = None;
        self.query_anchor = None;
        self.colorbar_drag_start = None;
    }

    pub(crate) fn set_detector(&mut self, detector: DetectorScale) {
        if detector == self.detector {
            return;
        }
        let range = detector.rebind(self.detector, self.range, self.scale);
        self.detector = detector;
        if self.range != range {
            self.range = range;
            self.colorbar_drag_start = None;
            self.levels_initialized = false;
            if let Some(bounds) = range.initial(None, self.scale) {
                self.black = bounds.black;
                self.white = bounds.white;
                self.levels_initialized = true;
            }
        }
    }

    pub(crate) fn reset_for_source_change(&mut self) {
        self.scale = Scale::Linear;
        self.linear_threshold = None;
        self.power_exponent = default_power_exponent();
        self.black = 0.0;
        self.white = 1.0;
        self.levels_initialized = false;
        self.range = DisplayRange::Hold;
        self.scale_percentile = DEFAULT_SCALE_PERCENTILE;
        self.query_region = None;
        self.query_enabled = false;
        self.viewport = Viewport::FULL;
        self.viewport_dimensions = None;
        self.invalidate_source_frame();
    }

    pub(crate) fn presentation(&self) -> ArrayPresentation {
        ArrayPresentation {
            colormap: self.colormap.clone(),
            scale: self.scale,
            linear_threshold: self.linear_threshold,
            power_exponent: self.power_exponent,
            show_overview: self.show_overview,
            spot_layers: self.spot_layers,
            range: self.range,
            percentile: self.scale_percentile,
            levels: (self.levels_initialized && self.range != DisplayRange::Auto).then_some(
                DisplayLevels {
                    black: self.black,
                    white: self.white,
                },
            ),
            query_region: self.query_region,
            show_query_statistics: self.measurements.scope == MeasurementScope::QueryRegion
                && !self.measurements.selected.is_empty()
                && self.query_region.is_some(),
            measurements: self.measurements.clone(),
            histogram_scope: self.histogram_scope,
            histogram_log_scale: self.histogram_log_scale,
            histogram_bins: (self.histogram_bins != histogram::DEFAULT_BINS)
                .then_some(self.histogram_bins),
            viewport: self.viewport,
            viewport_dimensions: self.viewport_dimensions,
        }
    }

    pub(crate) fn restore_presentation(&mut self, presentation: &ArrayPresentation) {
        if let Some(colormap) = self.catalog.resolve(presentation.colormap.id()) {
            self.colormap = colormap;
        }
        self.scale = presentation.scale;
        self.scale_percentile = presentation.percentile;
        self.range = self.detector.resolve(presentation.range, self.scale);
        self.levels_sample = None;
        self.power_exponent = valid_power_exponent(presentation.power_exponent);
        self.show_overview = presentation.show_overview;
        self.spot_layers = presentation.spot_layers;
        self.linear_threshold = presentation
            .linear_threshold
            .filter(|value| value.is_finite() && *value > 0.0);
        // A changed declaration takes precedence over saved bounds.
        let saved = match (presentation.range, self.range) {
            (DisplayRange::Detector(_), _) => self.range.initial(None, self.scale),
            _ => presentation.levels,
        };
        if let Some(levels) = saved
            .filter(|_| self.range != DisplayRange::Auto)
            .filter(|levels| self.range != DisplayRange::Symmetric || levels.black == -levels.white)
            .filter(|levels| levels.black.is_finite() && levels.white.is_finite())
            .filter(|levels| levels.black < levels.white)
            .filter(|levels| self.scale != Scale::Log || levels.black > 0.0)
        {
            self.black = levels.black;
            self.white = levels.white;
            self.levels_initialized = true;
        } else {
            if self.range != DisplayRange::Auto {
                self.range = DisplayRange::Hold;
            }
            self.black = 0.0;
            self.white = 1.0;
            self.levels_initialized = false;
        }

        self.query_region = presentation.query_region.filter(|region| region.is_valid());
        self.query_enabled = self.query_region.is_some();
        self.measurements = presentation.measurements.clone();
        self.measurements.normalize();
        self.histogram_scope = presentation.histogram_scope;
        self.histogram_log_scale = presentation.histogram_log_scale;
        self.histogram_bins = presentation
            .histogram_bins
            .filter(|bins| histogram::BIN_PRESETS.contains(bins))
            .unwrap_or(histogram::DEFAULT_BINS);

        let dimensions = presentation
            .viewport_dimensions
            .filter(|[width, height]| *width > 0 && *height > 0);
        if dimensions.is_some() && presentation.viewport.is_valid() {
            self.viewport = presentation.viewport;
            self.viewport_dimensions = dimensions;
        } else {
            self.viewport = Viewport::FULL;
            self.viewport_dimensions = None;
        }
        self.invalidate_source_frame();
    }

    pub(crate) fn show(
        &mut self,
        ui: &mut egui::Ui,
        frame: &dyn ScalarFrame,
        preserve_square_pixels: bool,
    ) -> Result<Option<DisplayedImage>, String> {
        self.show_with_readouts(
            ui,
            frame,
            preserve_square_pixels,
            |_, _| (0.0, 0),
            None,
            |_, _| {},
        )
    }

    pub(crate) fn show_with_readouts(
        &mut self,
        ui: &mut egui::Ui,
        frame: &dyn ScalarFrame,
        preserve_square_pixels: bool,
        additional_size: impl Fn(&egui::Ui, f32) -> (f32, usize),
        scale: Option<AdditionalScale<'_>>,
        show_additional: impl FnOnce(&mut egui::Ui, Option<meters::Strip>),
    ) -> Result<Option<DisplayedImage>, String> {
        let max_side = ui.input(|input| input.max_texture_side);
        if frame.columns() as usize > max_side || frame.rows() as usize > max_side {
            return Err(format!(
                "Image exceeds the renderer's {max_side}-pixel texture side limit"
            ));
        }
        frame.validate()?;
        self.query_region = self
            .query_region
            .and_then(|region| region.within(frame.columns(), frame.rows()));
        self.prepare_viewport(frame.columns(), frame.rows());
        self.initialize_levels(frame);

        self.normalize_levels();

        self.update_texture(ui, frame)?;

        let Some(texture) = self.texture.clone() else {
            return Ok(None);
        };
        let full_frame = egui::vec2(frame.columns() as f32, frame.rows() as f32);
        let cropped_frame = full_frame * self.viewport.uv_rect().size();
        let vector = frame.is_vector();
        let preserve_aspect = preserve_square_pixels && !vector;
        let has_readouts = !self.measurements.selected.is_empty();
        let overview = self.show_overview;
        // Use the full frame for placement so zoom limits cannot switch the readout layout.
        let side_overview = (overview && !vector)
            .then(|| {
                overview_size(
                    full_frame,
                    egui::vec2(
                        crate::view_panel::layout::readout_width(ui).min(128.0),
                        96.0,
                    ),
                )
            })
            .flatten();
        let mut available = ui.available_size_before_wrap();
        let histogram_height = self.histogram_height(available);
        available.y -= histogram_height;
        let channels = self
            .measurements
            .selected
            .iter()
            .filter(|s| s.meter().is_some())
            .count();
        let mut layout = crate::scalar_viewport::ReadoutLayout::allocate(
            ui,
            available,
            full_frame,
            preserve_aspect,
            side_overview,
            scale.is_some(),
            |ui, width| {
                let own = self.measurement_footer_height(ui, width);
                let (additional, extra_channels) = additional_size(ui, width);
                let gap = if own > 0.0 && additional > 0.0 {
                    ui.spacing().item_spacing.y
                } else {
                    0.0
                };
                (own + additional + gap, channels + extra_channels)
            },
        );
        let (image, canvas) = layout.show_canvas(ui, |ui, available| {
            let canvas = ui.max_rect().intersect(ui.clip_rect());
            self.show_pixels(
                ui,
                frame,
                &texture,
                (available, cropped_frame),
                preserve_aspect,
                scale,
            )
            .map(|image| (image, canvas))
        })?;
        layout.align_overview_to(image.response.rect.top());
        if overview
            && image.viewport != Viewport::FULL
            && let Some(rect) = layout
                .overview
                .or_else(|| floating_overview(full_frame, image.response.rect, canvas, vector))
            && let Some(viewport) =
                show_image_overview(ui, image.response.id, &texture, image.viewport, rect)
            && viewport != self.viewport
        {
            self.viewport = viewport;
            ui.ctx().request_repaint();
        }
        let statistics = if has_readouts {
            self.measurement_statistics(frame, Some(ui.ctx()))?
        } else {
            None
        };
        layout.show_readouts(ui, |ui| {
            let (own, additional) = match layout.meters {
                Some(strip) if channels > 0 => {
                    let (a, b) = strip.split(channels);
                    (Some(a), Some(b))
                }
                strip => (None, strip),
            };
            if has_readouts {
                self.show_measurement_readouts(ui, Some(frame), statistics, own);
            } else {
                self.meters = Default::default();
            }
            show_additional(ui, additional);
        });
        if histogram_height > 0.0 {
            self.show_histogram(
                ui,
                frame,
                image.response.rect,
                layout.footer_bottom(),
                histogram_height,
            );
        }
        Ok(Some(image))
    }

    fn show_pixels(
        &mut self,
        ui: &mut egui::Ui,
        frame: &dyn ScalarFrame,
        texture: &egui::TextureHandle,
        (available, native): (egui::Vec2, egui::Vec2),
        preserve_aspect: bool,
        scale: Option<AdditionalScale<'_>>,
    ) -> Result<DisplayedImage, String> {
        let vector = frame.is_vector();
        let mut layout = crate::scalar_viewport::allocate(
            ui,
            available,
            native,
            preserve_aspect,
            scale.is_some(),
        );
        if vector {
            // Horizontal zoom changes the visible samples, so the strip only
            // needs to get shorter when the panel itself runs out of height.
            let height = 64.0_f32.min(layout.canvas.height());
            layout.canvas = egui::Rect::from_center_size(
                layout.canvas.center(),
                egui::vec2(layout.canvas.width(), height),
            );
            layout.colorbar = egui::Rect::from_center_size(
                layout.colorbar.center(),
                egui::vec2(layout.colorbar.width(), height),
            );
        }
        // The canvas already uses the cropped viewport's aspect ratio.
        let response = ui.place(
            layout.canvas,
            egui::Image::new(texture)
                .maintain_aspect_ratio(false)
                .uv(self.viewport.uv_rect())
                .fit_to_exact_size(layout.canvas.size())
                .sense(egui::Sense::click_and_drag()),
        );
        let colorbar_response = ui
            .interact(
                layout.colorbar,
                response.id.with("colorbar"),
                egui::Sense::click_and_drag(),
            )
            .on_hover_text(COLORBAR_HELP);
        let align = if layout.secondary_colorbar.is_some() {
            egui::Align::Max
        } else {
            egui::Align::Min
        };
        crate::scalar_viewport::paint_colorbar_with(
            ui,
            layout.colorbar,
            self.normalization.map(|scale| (scale.black, scale.white)),
            align,
            "",
            |level| crate::colormap::sample(level, &self.colormap),
        );

        if let (Some(rect), Some(scale)) = (layout.secondary_colorbar, scale) {
            scale.show(ui, rect, response.id.with("additional-scale"));
        }

        if let Some(message) = self.monitor.warning(frame, self.detector.limit(self.range)) {
            let badge = ui.painter().layout_no_wrap(
                message,
                egui::TextStyle::Body.resolve(ui.style()),
                egui::Color32::WHITE,
            );
            let rect =
                egui::Rect::from_min_size(layout.canvas.min + egui::vec2(3., 3.), badge.size());
            let painter = ui.painter().with_clip_rect(layout.canvas);
            painter.rect_filled(rect.expand(3.), 2., egui::Color32::DARK_RED);
            painter.galley(rect.min, badge, egui::Color32::WHITE);
        }
        if self.update_colorbar(&colorbar_response, frame) {
            self.normalize_levels();
            self.update_texture(ui, frame)?;
            ui.ctx().request_repaint();
        }
        let displayed_viewport = self.viewport;
        self.update_query_region(&response, displayed_viewport, frame.columns(), frame.rows());
        self.update_viewport(
            ui,
            &response,
            frame.columns(),
            frame.rows(),
            preserve_aspect.then_some(layout.image_capacity),
        );
        response.context_menu(|ui| self.show_context_menu(ui, frame));
        if let Some(region) = self.query_region {
            paint_query_region(
                ui,
                response.rect,
                displayed_viewport,
                region,
                frame.columns(),
                frame.rows(),
            );
        }

        Ok(DisplayedImage {
            response,
            viewport: displayed_viewport,
            dimensions: [frame.columns(), frame.rows()],
        })
    }

    pub(crate) fn show_image_hover(&self, image: &DisplayedImage, frame: &dyn ScalarFrame) {
        let Some(position) = image.response.hover_pos() else {
            return;
        };
        let [column, row] = image_point(
            image.response.rect,
            position,
            image.viewport,
            frame.columns(),
            frame.rows(),
        );
        let value = frame.value(row as usize * frame.columns() as usize + column as usize);
        image.response.clone().on_hover_ui_at_pointer(|ui| {
            crate::view_panel::hover::show_title(ui, "Pixel");
            crate::view_panel::hover::show_pixel(
                ui,
                column as usize,
                row as usize,
                value,
                frame.integer_values(),
            );
        });
    }

    pub(crate) fn show_controls_help(&self, ui: &mut egui::Ui) {
        let mut rows = vec![
            (
                "Pan",
                if self.query_enabled {
                    "Middle-drag"
                } else {
                    "Left / middle-drag"
                },
            ),
            ("Zoom", "Scroll / right-drag"),
            ("Brightness / contrast", "Drag colour bar"),
            ("Reset levels", "Double-click colour bar"),
            ("Range", "Settings → Colour scale → Range"),
            ("Panel settings", "Right-click"),
        ];
        if self.query_enabled {
            rows.push(("Query region", "Left-drag"));
        } else {
            rows.push(("Reset view", "Double-click image"));
        }
        crate::view_panel::help::show_controls(ui, &rows);
    }

    pub(crate) fn show_waiting(&mut self, ui: &mut egui::Ui, status: &str) {
        let has_readouts = !self.measurements.selected.is_empty();
        let footer_height =
            has_readouts.then(|| self.measurement_footer_height(ui, ui.available_width()));
        let canvas_size = display_canvas_size(ui, footer_height);
        let (canvas, _) = ui.allocate_exact_size(canvas_size, egui::Sense::hover());
        crate::view_panel::layout::paint_data_status(ui, canvas, 0.0, status);
        if has_readouts {
            self.show_measurement_readouts(ui, None, None, None);
        }
    }

    /// Display controls shared by native samples and local file inspection.
    pub(crate) fn show_display_settings(
        &mut self,
        ui: &mut egui::Ui,
        frame: Option<&dyn ScalarFrame>,
    ) {
        let frame = frame.filter(|frame| frame.validate().is_ok());
        if let Some(frame) = frame {
            self.initialize_levels(frame);
        }
        let (width, height) = frame.map_or((0, 0), |frame| (frame.columns(), frame.rows()));
        Section::new("Viewport")
            .keywords("Fit zoom pan reset square pixels Whole image Custom view Query region Image overview mini preview")
            .id_salt("array-view")
            .show(ui, |ui| {
                ui.add_enabled_ui(frame.is_some(), |ui| {
                    self.show_view_settings(ui, width, height)
                });
                show_settings_grid(ui, "array-overview-settings", |ui| {
                    settings_checkbox(ui, &mut self.show_overview, "Image overview").on_hover_text(
                        "Show the full frame while zoomed. Click to recenter or drag the outline to pan.",
                    );
                });
            });
        Section::new("Colour scale")
            .keywords("Scale Exponent Linear threshold Percentile Range Auto Hold Custom Symmetric Limit Black White Minimum Maximum levels reset")
            .matching_child(crate::settings_search::matches_any(
                ui,
                Scale::ALL.map(Scale::label),
            ))
            .id_salt("array-scale")
            .show(ui, |ui| {
                self.show_scale_settings(ui, frame);
            });
        Section::new("Colormap")
            .matching_child(crate::colormap::matches_settings(ui, &self.catalog))
            .id_salt("array-colour")
            .show(ui, |ui| self.show_colour_settings(ui));
        Section::new("Query region")
            .keywords("Show region")
            .id_salt("array-query-region")
            .show(ui, |ui| {
                ui.add_enabled_ui(frame.is_some(), |ui| {
                    show_settings_grid(ui, "array-query-region-grid", |ui| {
                        let mut enabled = self.query_enabled;
                        if settings_checkbox(ui, &mut enabled, "Show region").changed() {
                            self.set_query_enabled(enabled, width, height);
                        }
                    });
                });
            });
        self.normalize_levels();
    }

    pub(crate) fn show_export_settings(&self, ui: &mut egui::Ui, frame: Option<&dyn ScalarFrame>) {
        let frame = frame.filter(|frame| frame.validate().is_ok());
        Section::new("Export").keywords("Save FITS Download Copy image")
            .id_salt("array-export")
            .show(ui, |ui| {
                if crate::export::button(ui, frame.is_some()).clicked()
                    && let Some(frame) = frame
                {
                    let request = frame.fits_export().map(|mut request| {
                        request.properties["presentation"] = serde_json::json!({"colormap":self.colormap.id(),"scale":self.scale,"linear_threshold":self.linear_threshold,"power_exponent":self.power_exponent,"black":self.black,"white":self.white,"viewport":self.viewport,"query_region":self.query_region});
                        request
                    });
                    crate::export::queue(ui.ctx(), "image", request);
                }
                crate::export::show_status(ui);
            });
    }

    pub(crate) fn show_metadata(
        &self,
        ui: &mut egui::Ui,
        frame: Option<&dyn ScalarFrame>,
        metadata_row: Option<(&str, &str)>,
    ) {
        let frame = frame.filter(|frame| frame.validate().is_ok());
        Section::new("Metadata").keywords("Dimensions Type Array schema Node ID Sequence Timestamp Clock Exposure duration Details")
            .matching_child(crate::settings_search::matches_any(ui, metadata_row.map(|(label, _)| label)))
            .id_salt("array-metadata")
            .show(ui, |ui| {
                if let Some(frame) = frame {
                    crate::view_panel::metadata::SampleMetadata {
                        dimensions: &format!("{} × {}", frame.columns(), frame.rows()),
                        format: &frame.format_label(),
                        schema: frame.ndarray_schema(),
                        source: frame.node_identity(),
                        header: frame.sample_header(),
                        records: frame.metadata_records(),
                    }
                    .show(ui, metadata_row);
                } else if let Some((label, value)) = metadata_row {
                    crate::view_panel::layout::show_settings_grid(ui, "sample-metadata", |ui| {
                        ui.label(label);
                        crate::view_panel::layout::settings_value(ui, value);
                        ui.end_row();
                    });
                } else {
                    ui.weak("—");
                }
            });
    }

    fn measurement_footer_height(&self, ui: &egui::Ui, width: f32) -> f32 {
        meters::height(ui, width, self.measurements.selected.len())
    }

    /// Image statistics and any component-specific measurement choices in one grid.
    pub(crate) fn show_measurements(
        &mut self,
        ui: &mut egui::Ui,
        matching_additional: bool,
        additional: impl FnOnce(&mut egui::Ui),
    ) {
        Section::new("Measurements")
            .keywords("Scope Whole image Query region Standard deviation")
            .matching_child(
                matching_additional
                    || crate::settings_search::matches_any(
                        ui,
                        RegionStatistic::ALL.map(RegionStatistic::label),
                    ),
            )
            .id_salt("array-measurements")
            .show(ui, |ui| {
                show_settings_grid(ui, "array-measurements-grid", |ui| {
                    ui.label("Scope");
                    settings_combo(
                        ui,
                        egui::ComboBox::from_id_salt("array-measurement-scope")
                            .selected_text(self.measurements.scope.label()),
                        |ui| {
                            for scope in MeasurementScope::ALL {
                                ui.selectable_value(
                                    &mut self.measurements.scope,
                                    scope,
                                    scope.label(),
                                );
                            }
                        },
                    );
                    ui.end_row();
                    measurement_checkboxes(
                        ui,
                        &mut self.measurements.selected,
                        RegionStatistic::ALL.map(|statistic| {
                            (statistic, statistic.label(), statistic.description())
                        }),
                    );
                    additional(ui);
                });
            });
    }

    fn measurement_statistics(
        &mut self,
        frame: &dyn ScalarFrame,
        shared: Option<&egui::Context>,
    ) -> Result<Option<measurements::RegionStatistics>, String> {
        match self.measurements.scope {
            MeasurementScope::WholeImage => self.whole_statistics.get(
                frame,
                QueryRegion {
                    min_x: 0,
                    min_y: 0,
                    max_x: frame.columns(),
                    max_y: frame.rows(),
                },
                &self.measurements.selected,
                shared,
            ),
            MeasurementScope::QueryRegion => match self.query_region {
                Some(region) => {
                    self.query_statistics
                        .get(frame, region, &self.measurements.selected, None)
                }
                None => Ok(None),
            },
        }
    }

    fn show_measurement_readouts(
        &mut self,
        ui: &mut egui::Ui,
        frame: Option<&dyn ScalarFrame>,
        statistics: Option<measurements::RegionStatistics>,
        strip: Option<meters::Strip>,
    ) {
        use RegionStatistic::{RootMeanSquare, StandardDeviation};
        let region = match self.measurements.scope {
            MeasurementScope::WholeImage => None,
            MeasurementScope::QueryRegion => self.query_region,
        };
        let selected = &self.measurements.selected;
        let mut levels = [None; 2];
        for (i, statistic) in [RootMeanSquare, StandardDeviation].into_iter().enumerate() {
            if selected.contains(&statistic)
                && let (Some(frame), Some(s)) = (frame, statistics)
            {
                let target = if statistic == RootMeanSquare {
                    s.root_mean_square
                } else {
                    s.standard_deviation
                };
                levels[i] = self.meters[i].update(ui, frame, region, target);
            } else {
                self.meters[i] = Default::default();
            }
        }
        meters::show(
            ui,
            strip,
            selected.iter().map(|statistic| {
                (
                    statistic.label(),
                    statistics.map_or_else(|| "—".into(), |s| s.readout(*statistic)),
                    statistic.meter(),
                    match statistic {
                        RootMeanSquare => levels[0],
                        StandardDeviation => levels[1],
                        _ => None,
                    },
                )
            }),
        );
    }

    fn show_context_menu(&mut self, ui: &mut egui::Ui, frame: &dyn ScalarFrame) {
        ui.menu_button("Viewport", |ui| {
            self.show_view_choices(ui, frame.columns(), frame.rows())
        });
        // Keep numeric editing open; clicking outside dismisses the submenu.
        egui::containers::menu::SubMenuButton::new("Colour scale")
            .config(
                egui::containers::menu::MenuConfig::new()
                    .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside),
            )
            .ui(ui, |ui| self.show_scale_settings(ui, Some(frame)));
        ui.menu_button("Colormap", |ui| {
            crate::colormap::show_choices(ui, &mut self.colormap, &self.catalog)
        });
        ui.menu_button("Query region", |ui| {
            self.show_query_region_menu(ui, frame.columns(), frame.rows());
        });
    }

    fn show_view_settings(&mut self, ui: &mut egui::Ui, width: u32, height: u32) {
        let query_viewport = self
            .query_region
            .map(|region| viewport_for_region(region, width, height));
        let selection = if self.viewport == Viewport::FULL {
            ViewSelection::Full
        } else if query_viewport == Some(self.viewport) {
            ViewSelection::QueryRegion
        } else {
            ViewSelection::Custom
        };
        show_settings_grid(ui, "array-view-grid", |ui| {
            ui.label("Viewport");
            settings_combo(
                ui,
                egui::ComboBox::from_id_salt("array-view-selection")
                    .selected_text(selection.label()),
                |ui| self.show_view_choices(ui, width, height),
            );
            ui.end_row();
        });
    }

    fn show_view_choices(&mut self, ui: &mut egui::Ui, width: u32, height: u32) {
        if ui
            .selectable_label(self.viewport == Viewport::FULL, ViewSelection::Full.label())
            .clicked()
        {
            self.viewport = Viewport::FULL;
            if ui.stack().contained_in(egui::UiKind::Menu) {
                ui.close_kind(egui::UiKind::Menu);
            }
        }
        ui.add_enabled_ui(self.query_region.is_some(), |ui| {
            let viewport = self
                .query_region
                .map(|region| viewport_for_region(region, width, height));
            if ui
                .selectable_label(
                    viewport == Some(self.viewport),
                    ViewSelection::QueryRegion.label(),
                )
                .clicked()
                && let Some(viewport) = viewport
            {
                self.viewport = viewport;
                if ui.stack().contained_in(egui::UiKind::Menu) {
                    ui.close_kind(egui::UiKind::Menu);
                }
            }
        });
    }

    fn show_scale_settings(&mut self, ui: &mut egui::Ui, frame: Option<&dyn ScalarFrame>) {
        show_settings_grid(ui, "array-scale-grid", |ui| {
            let limits = DisplayLevels {
                black: self.black,
                white: self.white,
            };
            if scale_controls(
                ui,
                &mut self.scale,
                &mut self.linear_threshold,
                &mut self.power_exponent,
                &mut self.scale_percentile,
                limits,
            ) {
                if !matches!(self.range, DisplayRange::Detector(_)) || self.scale == Scale::Log {
                    self.refresh_levels(frame);
                }
                return;
            }
            if let Some((mode, bounds)) = range_controls(
                ui,
                self.range,
                self.scale,
                self.levels_initialized.then_some(limits),
                "",
                self.detector,
            ) {
                self.range = mode;
                self.colorbar_drag_start = None;
                if let Some(bounds) = bounds {
                    self.black = bounds.black;
                    self.white = bounds.white;
                    self.levels_initialized = true;
                } else {
                    self.refresh_levels(frame);
                }
            }
            ui.label("");
            if ui.button("Reset levels").clicked() {
                self.refresh_levels(frame);
            }
            ui.end_row();
            if self.scale == Scale::Log
                && self.levels_initialized
                && (self.black <= 0.0 || self.white <= 0.0)
            {
                ui.weak("No positive display range");
                ui.end_row();
            }
        });
    }

    fn show_colour_settings(&mut self, ui: &mut egui::Ui) {
        show_settings_grid(ui, "array-colour-grid", |ui| {
            ui.label("Colormap");
            crate::colormap::show_selector(
                ui,
                "array-colour-selection",
                &mut self.colormap,
                &self.catalog,
            );
            ui.end_row();
        });
    }

    fn show_query_region_menu(&mut self, ui: &mut egui::Ui, width: u32, height: u32) {
        let mut enabled = self.query_enabled;
        if ui.checkbox(&mut enabled, "Show region").changed() {
            self.set_query_enabled(enabled, width, height);
        }
    }

    fn set_query_enabled(&mut self, enabled: bool, width: u32, height: u32) {
        self.query_enabled = enabled;
        self.query_anchor = None;
        if enabled {
            self.query_region
                .get_or_insert_with(|| centered_query_region(width, height));
        } else {
            self.query_region = None;
            self.query_statistics.clear();
        }
    }

    fn normalize_levels(&mut self) {
        if !self.black.is_finite() || !self.white.is_finite() {
            (self.black, self.white) = (0.0, 1.0);
        } else if self.white <= self.black {
            self.white = self.black + minimum_level_span(self.black);
        }
    }

    fn initialize_levels(&mut self, frame: &dyn ScalarFrame) {
        if !self.levels_initialized
            || (self.range == DisplayRange::Auto
                && self.levels_sample != Some(Self::sample_key(frame)))
        {
            self.reset_levels(frame);
        }
    }

    fn sample_key(
        frame: &dyn ScalarFrame,
    ) -> (Option<crate::client::NodeIdentity>, u64, Option<usize>) {
        (
            frame.node_identity(),
            frame.sample_revision(),
            frame.shared_sample().and_then(|(_, plane)| plane),
        )
    }

    fn refresh_levels(&mut self, frame: Option<&dyn ScalarFrame>) {
        if self.range != DisplayRange::Auto {
            self.range = DisplayRange::Hold;
        }
        self.colorbar_drag_start = None;
        self.levels_initialized = false;
        if let Some(frame) = frame {
            self.reset_levels(frame);
        }
    }

    fn prepare_viewport(&mut self, width: u32, height: u32) {
        let dimensions = [width, height];
        if self.viewport_dimensions != Some(dimensions) {
            self.viewport = Viewport::FULL;
            self.viewport_dimensions = Some(dimensions);
        }
    }

    fn update_texture(&mut self, ui: &egui::Ui, frame: &dyn ScalarFrame) -> Result<(), String> {
        let key = RenderKey {
            source: frame.node_identity(),
            sample_revision: frame.sample_revision(),
            colormap: self.colormap.clone(),
            scale: self.scale,
            linear_threshold: self.linear_threshold.map(f64::to_bits),
            power_exponent: self.power_exponent.to_bits(),
            black: self.black.to_bits(),
            white: self.white.to_bits(),
        };
        if self.rendered.as_ref() == Some(&key) {
            return Ok(());
        }
        self.normalization = Normalization::new(
            self.scale,
            self.black,
            self.white,
            self.linear_threshold,
            self.power_exponent,
        );
        let render = || {
            let image = scalar_image(frame, &self.colormap, self.normalization)?;
            if let Some(mut texture) = self.texture.take()
                && Arc::strong_count(&texture) == 1
            {
                // Detach the old cache's weak identity before changing its pixels.
                Arc::make_mut(&mut texture).set(image, egui::TextureOptions::NEAREST);
                return Ok(texture);
            }
            Ok(Arc::new(ui.ctx().load_texture(
                "pipewire-video-source",
                image,
                egui::TextureOptions::NEAREST,
            )))
        };
        self.texture = Some(textures::shared_texture(ui.ctx(), frame, &key, render)?);
        self.rendered = Some(key);
        Ok(())
    }

    fn update_colorbar(&mut self, response: &egui::Response, frame: &dyn ScalarFrame) -> bool {
        let previous = (self.black, self.white);
        if response.double_clicked_by(egui::PointerButton::Primary) {
            self.refresh_levels(Some(frame));
        }
        if let Some(((black, white), total_delta)) = colorbar_drag(
            response,
            (self.black, self.white),
            &mut self.colorbar_drag_start,
        ) && let Some(normalization) = Normalization::new(
            self.scale,
            black,
            white,
            self.linear_threshold,
            self.power_exponent,
        ) {
            let (black, white) = dragged_levels(
                normalization.transformed_black,
                normalization.transformed_white,
                total_delta,
                response.rect.height(),
            );
            let (black, white) = (normalization.inverse(black), normalization.inverse(white));
            if black.is_finite() && white.is_finite() && black < white {
                self.range = DisplayRange::Custom;
                (self.black, self.white) = (black, white);
            }
        }
        previous != (self.black, self.white)
    }

    fn reset_levels(&mut self, frame: &dyn ScalarFrame) {
        self.levels_sample = Some(Self::sample_key(frame));
        let levels = DisplayLevels::automatic(frame, self.scale, self.scale_percentile);
        (self.black, self.white) = (levels.black, levels.white);
        self.levels_initialized = true;
        self.colorbar_drag_start = None;
    }

    fn update_viewport(
        &mut self,
        ui: &egui::Ui,
        response: &egui::Response,
        width: u32,
        height: u32,
        image_capacity: Option<egui::Vec2>,
    ) {
        let minimum_size = egui::vec2(1.0 / width as f32, 1.0 / height as f32);
        let previous = self.viewport;
        let zoom = |viewport: Viewport, scale, anchor| {
            let Some(capacity) = image_capacity else {
                return viewport.zoom(scale, anchor, minimum_size);
            };
            // Convert the full display area to source fractions at the requested magnification.
            let fraction_per_point = viewport.uv_rect().size() / response.rect.size();
            viewport.zoom_to(capacity * fraction_per_point * scale, anchor, minimum_size)
        };
        if (!self.query_enabled && response.dragged_by(egui::PointerButton::Primary))
            || response.dragged_by(egui::PointerButton::Middle)
        {
            self.viewport = self
                .viewport
                .pan(response.drag_delta(), response.rect.size());
        }

        if response.dragged_by(egui::PointerButton::Secondary) {
            let anchor = response
                .interact_pointer_pos()
                .map_or(self.viewport.uv_rect().center(), |position| {
                    viewport_point(response.rect, position, self.viewport)
                });
            let scale = (response.drag_delta().y * 0.01).exp().clamp(0.1, 10.0);
            self.viewport = zoom(self.viewport, scale, anchor);
        }

        if response.hovered() {
            // Consume vertical wheel input before the enclosing scroll area sees it.
            let (scroll, zoom_delta, pointer) = ui.input_mut(|input| {
                (
                    std::mem::take(&mut input.smooth_scroll_delta.y),
                    input.zoom_delta(),
                    input.pointer.latest_pos(),
                )
            });
            let scale = if zoom_delta != 1.0 {
                1.0 / zoom_delta
            } else {
                (-scroll * 0.01).exp()
            };
            if scale != 1.0 {
                let anchor = pointer.map_or(self.viewport.uv_rect().center(), |position| {
                    viewport_point(response.rect, position, self.viewport)
                });
                self.viewport = zoom(self.viewport, scale.clamp(0.1, 10.0), anchor);
            }
        }

        if !self.query_enabled && response.double_clicked_by(egui::PointerButton::Primary) {
            self.viewport = Viewport::FULL;
        }
        if self.viewport != previous {
            ui.ctx().request_repaint();
        }
    }

    fn update_query_region(
        &mut self,
        response: &egui::Response,
        viewport: Viewport,
        width: u32,
        height: u32,
    ) {
        if !self.query_enabled || width == 0 || height == 0 {
            return;
        }
        if response.drag_started_by(egui::PointerButton::Primary)
            && let Some(position) = response.interact_pointer_pos()
        {
            let point = image_point(response.rect, position, viewport, width, height);
            self.query_anchor = Some(point);
            self.query_region = Some(QueryRegion::between(point, point));
        }
        if response.dragged_by(egui::PointerButton::Primary)
            && let (Some(anchor), Some(position)) =
                (self.query_anchor, response.interact_pointer_pos())
        {
            let point = image_point(response.rect, position, viewport, width, height);
            self.query_region = Some(QueryRegion::between(anchor, point));
        }
        if response.drag_stopped_by(egui::PointerButton::Primary) {
            self.query_anchor = None;
        }
    }
}

const MIN_OVERVIEW_SIDE: f32 = 20.0;
const OVERVIEW_GAP: f32 = 6.0;

fn overview_size(source: egui::Vec2, available: egui::Vec2) -> Option<egui::Vec2> {
    let minimum = egui::Vec2::splat(MIN_OVERVIEW_SIDE);
    if available.min_elem() < MIN_OVERVIEW_SIDE {
        return None;
    }
    let fitted = source * (available.x / source.x).min(available.y / source.y);
    // Give narrow spectra enough room for the viewport outline and pointer input.
    Some(fitted.max(minimum))
}

fn floating_overview(
    source: egui::Vec2,
    image: egui::Rect,
    canvas: egui::Rect,
    vector: bool,
) -> Option<egui::Rect> {
    let vector_size = egui::vec2((image.width() * 0.3).min(128.0), 24.0);
    if vector && vector_size.x < MIN_OVERVIEW_SIDE {
        return None;
    }
    let above_bottom = image.top() - OVERVIEW_GAP;
    let above_size = if vector {
        Some(vector_size)
    } else {
        // A wide image can use more width above the canvas to keep its aspect ratio
        // and still have enough height for the viewport outline.
        let width = (MIN_OVERVIEW_SIDE * source.x / source.y)
            .clamp(128.0, 256.0)
            .min(image.width());
        overview_size(
            source,
            egui::vec2(width, (above_bottom - canvas.top()).min(96.0)),
        )
    };
    if let Some(size) = above_size {
        let above = egui::Rect::from_min_size(
            egui::pos2(image.right() - size.x, above_bottom - size.y),
            size,
        );
        if canvas.contains_rect(above) {
            return Some(above);
        }
    }
    let inset = image.shrink(OVERVIEW_GAP);
    let size = if vector {
        vector_size
    } else {
        let maximum = (image.size() * 0.3)
            .max(egui::Vec2::splat(MIN_OVERVIEW_SIDE))
            .min(egui::vec2(128.0, 96.0))
            .min(inset.size());
        overview_size(source, maximum)?
    };
    let corner = inset.right_top();
    let rect = egui::Rect::from_min_size(corner - egui::vec2(size.x, 0.0), size);
    inset.contains_rect(rect).then_some(rect)
}

fn show_image_overview(
    ui: &egui::Ui,
    image_id: egui::Id,
    texture: &egui::TextureHandle,
    viewport: Viewport,
    rect: egui::Rect,
) -> Option<Viewport> {
    let mapping = egui::emath::RectTransform::from_to(Viewport::FULL.uv_rect(), rect);
    let painter = ui.painter();
    painter.image(
        texture.id(),
        rect,
        Viewport::FULL.uv_rect(),
        egui::Color32::WHITE,
    );
    let visible = mapping.transform_rect(viewport.uv_rect());
    // Keep a one-sample region visible even when it maps to less than a pixel.
    let padding = (egui::Vec2::splat(3.0) - visible.size()).max(egui::Vec2::ZERO) * 0.5;
    let outline = visible.expand2(padding).intersect(rect);
    for (min, max) in [
        (rect.min, egui::pos2(rect.right(), outline.top())),
        (egui::pos2(rect.left(), outline.bottom()), rect.max),
        (
            egui::pos2(rect.left(), outline.top()),
            egui::pos2(outline.left(), outline.bottom()),
        ),
        (
            egui::pos2(outline.right(), outline.top()),
            egui::pos2(rect.right(), outline.bottom()),
        ),
    ] {
        let outside = egui::Rect::from_min_max(min, max);
        if outside.is_positive() {
            painter.rect_filled(outside, 0.0, egui::Color32::from_black_alpha(180));
        }
    }
    for (bounds, width, color) in [
        (rect, 1.0, egui::Color32::WHITE),
        (
            outline.expand(1.0).intersect(rect),
            3.0,
            egui::Color32::BLACK,
        ),
        (outline, 1.0, egui::Color32::WHITE),
    ] {
        painter.rect_stroke(
            bounds,
            0.0,
            egui::Stroke::new(width, color),
            egui::StrokeKind::Inside,
        );
    }
    let overview = ui
        .interact(
            rect,
            image_id.with("overview"),
            egui::Sense::click_and_drag(),
        )
        .accessible_name("Image overview")
        .on_hover_cursor(egui::CursorIcon::Grab)
        .on_hover_text("Click to recenter or drag to pan the zoomed view");
    if overview.dragged_by(egui::PointerButton::Primary) {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        let delta = overview.drag_delta() / rect.size();
        (delta != egui::Vec2::ZERO)
            .then(|| viewport.centered_on(viewport.uv_rect().center() + delta))
    } else if overview.clicked_by(egui::PointerButton::Primary) {
        overview
            .interact_pointer_pos()
            .map(|point| viewport.centered_on(mapping.inverse().transform_pos(point)))
    } else {
        None
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum ViewSelection {
    Full,
    QueryRegion,
    Custom,
}

impl ViewSelection {
    fn label(self) -> &'static str {
        match self {
            Self::Full => WHOLE_IMAGE_LABEL,
            Self::QueryRegion => "Query region",
            Self::Custom => "Custom view",
        }
    }
}

#[cfg(test)]
mod tests;
