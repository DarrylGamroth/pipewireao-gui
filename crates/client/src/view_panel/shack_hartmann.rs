//! Display-only Shack-Hartmann layers shared by configured pixel panels.

pub(super) mod fixture;
pub(super) mod input;
pub(super) mod render;

use serde::{Deserialize, Serialize};

/// Existing Shack–Hartmann summary measurements available in each pixel panel.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ShackHartmannMeasurement {
    /// Number of declared subapertures.
    Subapertures,
    /// Number of valid subapertures.
    Valid,
    /// Mean flux over valid subapertures.
    MeanFlux,
    /// Root mean square of valid X slopes.
    SlopeRmsX,
    /// Root mean square of valid Y slopes.
    SlopeRmsY,
    /// Magnitude of the displayed X and Y RMS slopes.
    RmsMagnitude,
}

impl ShackHartmannMeasurement {
    pub(super) const OPTIONS: [(Self, &'static str, &'static str); 6] = [
        (
            Self::Subapertures,
            "Subapertures",
            "Number of declared subapertures.",
        ),
        (
            Self::Valid,
            "Valid",
            "Number of valid subapertures in the displayed sample.",
        ),
        (
            Self::MeanFlux,
            "Mean flux",
            "Mean flux over valid subapertures, using the existing display envelope.",
        ),
        (
            Self::SlopeRmsX,
            "Slope RMS X",
            "RMS of valid X slopes, using the existing display envelope.",
        ),
        (
            Self::SlopeRmsY,
            "Slope RMS Y",
            "RMS of valid Y slopes, using the existing display envelope.",
        ),
        (
            Self::RmsMagnitude,
            "RMS magnitude",
            "Magnitude of the displayed X and Y RMS slopes.",
        ),
    ];

    fn all() -> Vec<Self> {
        Self::OPTIONS
            .map(|(measurement, _, _)| measurement)
            .to_vec()
    }
}

/// Each pixel panel owns its layer visibility and display scales.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ShackHartmannPresentation {
    pub show_subapertures: bool,
    pub show_slope_vectors: bool,
    pub show_flux: bool,
    pub show_validity: bool,
    pub overlay_opacity: f32,
    pub slope_scale: f32,
    #[serde(default = "ShackHartmannPresentation::default_flux_scale")]
    pub flux_scale: f32,
    /// Summary measurements selected independently for this pixel panel.
    #[serde(default = "ShackHartmannMeasurement::all")]
    pub measurements: Vec<ShackHartmannMeasurement>,
}

impl ShackHartmannPresentation {
    pub(super) const FLUX_SCALE_RANGE: std::ops::RangeInclusive<f32> = 0.01..=8.0;

    fn default_flux_scale() -> f32 {
        1.0
    }

    pub(super) fn new(show_slope_vectors: bool) -> Self {
        Self {
            show_subapertures: true,
            show_slope_vectors,
            show_flux: false,
            show_validity: true,
            overlay_opacity: 0.85,
            slope_scale: 1.0,
            flux_scale: Self::default_flux_scale(),
            measurements: ShackHartmannMeasurement::all(),
        }
    }

    pub(super) fn normalized(mut self) -> Self {
        self.overlay_opacity = finite_or(self.overlay_opacity, 0.85).clamp(0.05, 1.0);
        self.slope_scale = finite_or(self.slope_scale, 1.0).clamp(0.1, 8.0);
        self.flux_scale = finite_or(self.flux_scale, Self::default_flux_scale()).clamp(
            *Self::FLUX_SCALE_RANGE.start(),
            *Self::FLUX_SCALE_RANGE.end(),
        );
        self
    }
}

fn finite_or(value: f32, fallback: f32) -> f32 {
    if value.is_finite() { value } else { fallback }
}
