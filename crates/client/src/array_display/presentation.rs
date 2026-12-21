use super::{DisplayRange, FluxNormalization};
use egui;
use serde::{Deserialize, Serialize};

use crate::operator_view::ScalarColormap;

#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct QueryRegion {
    pub min_x: u32,
    pub min_y: u32,
    pub max_x: u32,
    pub max_y: u32,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Viewport {
    pub min_x: f32,
    pub min_y: f32,
    pub max_x: f32,
    pub max_y: f32,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct DisplayLevels {
    pub black: f64,
    pub white: f64,
}

/// User choices only. Automatic levels are local to the live source.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct ScaleSettings {
    pub colormap: Option<ScalarColormap>,
    pub scale: super::Scale,
    pub percentile: f64,
    pub linear_threshold: Option<f64>,
    pub power_exponent: f64,
    // Older views have no mode. Their default depends on the product.
    range: std::cell::Cell<Option<DisplayRange>>,
    pub flux_normalization: FluxNormalization,
    pub levels: std::cell::Cell<Option<DisplayLevels>>,
}

impl Default for ScaleSettings {
    fn default() -> Self {
        Self {
            colormap: None,
            scale: Default::default(),
            percentile: super::DEFAULT_SCALE_PERCENTILE,
            linear_threshold: None,
            power_exponent: super::default_power_exponent(),
            range: Default::default(),
            flux_normalization: Default::default(),
            levels: Default::default(),
        }
    }
}

impl ScaleSettings {
    /// Preserve the full valid range used by the original flux maps.
    pub fn flux() -> Self {
        Self {
            percentile: 100.0,
            ..Self::default()
        }
    }

    pub fn resolve(&mut self, catalog: &crate::operator_view::ColormapCatalog) {
        self.colormap = self
            .colormap
            .as_ref()
            .and_then(|map| catalog.resolve(map.id()));
        self.power_exponent = super::valid_power_exponent(self.power_exponent);
        self.linear_threshold = self.linear_threshold.filter(|v| v.is_finite() && *v > 0.0);
        if !super::SCALE_PERCENTILE_RANGE.contains(&self.percentile) {
            self.percentile = 100.0;
        }
        let mode = self.range(DisplayRange::Auto);
        let levels = self
            .levels
            .get()
            .filter(|levels| self.normalize(*levels).is_some());
        if mode == DisplayRange::Symmetric && self.scale == super::Scale::Log
            || matches!(mode, DisplayRange::Symmetric | DisplayRange::Custom) && levels.is_none()
        {
            self.reset_levels();
        } else if self.range.get().is_some() || levels.is_some() {
            self.set_range(mode, levels);
        }
    }

    pub fn normalize(&self, levels: DisplayLevels) -> Option<super::Normalization> {
        super::Normalization::new(
            self.scale,
            levels.black,
            levels.white,
            self.linear_threshold,
            self.power_exponent,
        )
    }

    pub fn range(&self, default: DisplayRange) -> DisplayRange {
        self.range.get().unwrap_or_else(|| {
            if self.levels.get().is_some() {
                DisplayRange::Custom
            } else {
                default
            }
        })
    }

    pub fn set_range(&self, mode: DisplayRange, current: Option<DisplayLevels>) {
        self.levels.set(mode.initial(current, self.scale));
        self.range.set(Some(mode));
    }

    pub fn reset_levels(&self) {
        self.range.set(None);
        self.levels.set(None);
    }

    pub fn effective_levels(&self, automatic: Option<DisplayLevels>) -> Option<DisplayLevels> {
        if self.range.get() == Some(DisplayRange::Hold) && self.levels.get().is_none() {
            self.set_range(DisplayRange::Hold, automatic);
        }
        self.levels.get().or(automatic)
    }

    pub fn set_flux_normalization(&mut self, mode: FluxNormalization) {
        if self.flux_normalization == mode {
            return;
        }
        self.flux_normalization = mode;
        // Neither manual limits nor a threshold in ADU can carry over to percent.
        self.linear_threshold = None;
        self.reset_levels();
        if mode == FluxNormalization::RelativeToMedian {
            self.set_range(
                DisplayRange::Custom,
                Some(DisplayLevels {
                    black: if self.scale == super::Scale::Log {
                        1.
                    } else {
                        0.
                    },
                    white: 150.,
                }),
            );
        }
    }

    pub fn set_levels(&self, levels: DisplayLevels) -> Result<(), &'static str> {
        if self.normalize(levels).is_none() {
            return Err(if self.scale == super::Scale::Log {
                "Log requires 0 < Black < White"
            } else {
                "Black must be below White"
            });
        }
        self.levels.set(Some(levels));
        self.range.set(Some(DisplayRange::Custom));
        Ok(())
    }

    pub fn rgb(&self, fraction: f64, fallback: fn(f64) -> [u8; 3]) -> [u8; 3] {
        match &self.colormap {
            Some(map) => map.rgb((fraction * 255.0).round() as u8),
            None => fallback(fraction),
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(from = "SavedArrayPresentation")]
pub struct ArrayPresentation {
    pub colormap: ScalarColormap,
    #[serde(default)]
    pub scale: super::Scale,
    #[serde(default)]
    pub linear_threshold: Option<f64>,
    pub power_exponent: f64,
    pub show_overview: bool,
    #[serde(skip_serializing_if = "crate::view_panel::SpotLayers::is_default")]
    pub spot_layers: crate::view_panel::SpotLayers,
    pub range: DisplayRange,
    pub percentile: f64,
    pub levels: Option<DisplayLevels>,
    pub query_region: Option<QueryRegion>,
    pub show_query_statistics: bool,
    pub measurements: super::Measurements,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub histogram_scope: Option<super::MeasurementScope>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub histogram_log_scale: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub histogram_bins: Option<usize>,
    pub viewport: Viewport,
    pub viewport_dimensions: Option<[u32; 2]>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedArrayPresentation {
    colormap: ScalarColormap,
    #[serde(default)]
    scale: super::Scale,
    #[serde(default)]
    linear_threshold: Option<f64>,
    #[serde(default = "super::scale::default_power_exponent")]
    power_exponent: f64,
    #[serde(default = "default_show_overview")]
    show_overview: bool,
    #[serde(default)]
    spot_layers: crate::view_panel::SpotLayers,
    #[serde(default)]
    range: DisplayRange,
    #[serde(default)]
    percentile: f64,
    levels: Option<DisplayLevels>,
    query_region: Option<QueryRegion>,
    #[serde(default)]
    show_query_statistics: bool,
    #[serde(default, deserialize_with = "deserialize_measurements")]
    measurements: Option<super::Measurements>,
    #[serde(default)]
    histogram_scope: Option<super::MeasurementScope>,
    #[serde(default)]
    histogram_log_scale: bool,
    #[serde(default)]
    histogram_bins: Option<usize>,
    viewport: Viewport,
    viewport_dimensions: Option<[u32; 2]>,
}

// The saved field is a plain Measurements struct in both JSON and eframe's
// RON. Option distinguishes a missing legacy field; it must not require a RON
// Some(...) wrapper around the current encoding.
fn deserialize_measurements<'de, D>(
    deserializer: D,
) -> Result<Option<super::Measurements>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    super::Measurements::deserialize(deserializer).map(Some)
}

fn default_show_overview() -> bool {
    true
}

impl From<SavedArrayPresentation> for ArrayPresentation {
    fn from(saved: SavedArrayPresentation) -> Self {
        let mut measurements = saved.measurements.unwrap_or_else(|| {
            if saved.show_query_statistics {
                super::Measurements::legacy_query_statistics()
            } else {
                super::Measurements::default()
            }
        });
        measurements.normalize();
        Self {
            colormap: saved.colormap,
            scale: saved.scale,
            linear_threshold: saved.linear_threshold,
            power_exponent: super::scale::valid_power_exponent(saved.power_exponent),
            show_overview: saved.show_overview,
            spot_layers: saved.spot_layers,
            range: saved.range,
            percentile: if super::SCALE_PERCENTILE_RANGE.contains(&saved.percentile) {
                saved.percentile
            } else {
                super::DEFAULT_SCALE_PERCENTILE
            },
            levels: saved.levels,
            query_region: saved.query_region,
            show_query_statistics: measurements.scope == super::MeasurementScope::QueryRegion
                && !measurements.selected.is_empty()
                && saved.query_region.is_some(),
            measurements,
            histogram_scope: saved.histogram_scope,
            histogram_log_scale: saved.histogram_log_scale,
            histogram_bins: saved.histogram_bins,
            viewport: saved.viewport,
            viewport_dimensions: saved.viewport_dimensions,
        }
    }
}

impl Viewport {
    pub const FULL: Self = Self {
        min_x: 0.0,
        min_y: 0.0,
        max_x: 1.0,
        max_y: 1.0,
    };

    pub(super) fn width(self) -> f32 {
        self.max_x - self.min_x
    }

    pub(super) fn height(self) -> f32 {
        self.max_y - self.min_y
    }

    pub(crate) fn uv_rect(self) -> egui::Rect {
        egui::Rect::from_min_max(
            egui::pos2(self.min_x, self.min_y),
            egui::pos2(self.max_x, self.max_y),
        )
    }

    pub(super) fn centered_on(self, point: egui::Pos2) -> Self {
        let half_width = self.width() * 0.5;
        let half_height = self.height() * 0.5;
        Self {
            min_x: point.x - half_width,
            min_y: point.y - half_height,
            max_x: point.x + half_width,
            max_y: point.y + half_height,
        }
        .clamped()
    }

    pub(super) fn pan(self, display_delta: egui::Vec2, display_size: egui::Vec2) -> Self {
        let dx = -display_delta.x / display_size.x.max(1.0) * self.width();
        let dy = -display_delta.y / display_size.y.max(1.0) * self.height();
        Self {
            min_x: self.min_x + dx,
            max_x: self.max_x + dx,
            min_y: self.min_y + dy,
            max_y: self.max_y + dy,
        }
        .clamped()
    }

    pub(super) fn zoom(self, scale: f32, anchor: egui::Pos2, minimum_size: egui::Vec2) -> Self {
        self.zoom_to(self.uv_rect().size() * scale, anchor, minimum_size)
    }

    pub(super) fn zoom_to(
        self,
        size: egui::Vec2,
        anchor: egui::Pos2,
        minimum_size: egui::Vec2,
    ) -> Self {
        let width = size.x.clamp(minimum_size.x, 1.0);
        let height = size.y.clamp(minimum_size.y, 1.0);
        let anchor_x = anchor.x.clamp(self.min_x, self.max_x);
        let anchor_y = anchor.y.clamp(self.min_y, self.max_y);
        let x_fraction = ((anchor_x - self.min_x) / self.width()).clamp(0.0, 1.0);
        let y_fraction = ((anchor_y - self.min_y) / self.height()).clamp(0.0, 1.0);
        let min_x = (anchor_x - width * x_fraction).clamp(0.0, 1.0 - width);
        let min_y = (anchor_y - height * y_fraction).clamp(0.0, 1.0 - height);
        Self {
            min_x,
            min_y,
            max_x: min_x + width,
            max_y: min_y + height,
        }
    }

    pub(super) fn clamped(self) -> Self {
        let width = self.width().clamp(f32::MIN_POSITIVE, 1.0);
        let height = self.height().clamp(f32::MIN_POSITIVE, 1.0);
        let min_x = self.min_x.clamp(0.0, 1.0 - width);
        let min_y = self.min_y.clamp(0.0, 1.0 - height);
        Self {
            min_x,
            min_y,
            max_x: min_x + width,
            max_y: min_y + height,
        }
    }

    pub(super) fn is_valid(self) -> bool {
        self.min_x.is_finite()
            && self.min_y.is_finite()
            && self.max_x.is_finite()
            && self.max_y.is_finite()
            && self.min_x >= 0.0
            && self.min_y >= 0.0
            && self.max_x <= 1.0
            && self.max_y <= 1.0
            && self.min_x < self.max_x
            && self.min_y < self.max_y
    }
}

impl QueryRegion {
    pub(super) fn between(first: [u32; 2], second: [u32; 2]) -> Self {
        Self {
            min_x: first[0].min(second[0]),
            min_y: first[1].min(second[1]),
            max_x: first[0].max(second[0]).saturating_add(1),
            max_y: first[1].max(second[1]).saturating_add(1),
        }
    }

    pub(super) fn within(self, width: u32, height: u32) -> Option<Self> {
        (self.min_x < width && self.min_y < height).then_some(Self {
            min_x: self.min_x,
            min_y: self.min_y,
            max_x: self.max_x.min(width),
            max_y: self.max_y.min(height),
        })
    }

    pub(super) fn is_valid(self) -> bool {
        self.min_x < self.max_x && self.min_y < self.max_y
    }
}
