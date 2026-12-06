//! Display-only Shack-Hartmann layers shared by configured pixel panels.

pub(super) mod fixture;
pub(super) mod input;
pub(super) mod render;

use std::cell::Cell;

use serde::{Deserialize, Serialize};

use crate::array_display::DisplayLevels;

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

/// Range and palette for valid Shack–Hartmann subaperture fluxes.
#[derive(Clone, Copy)]
pub struct ShackHartmannFluxScale {
    pub low: f64,
    pub high: f64,
}

impl ShackHartmannFluxScale {
    pub const INVALID: [u8; 3] = [235, 64, 77];

    pub fn new(fluxes: impl Iterator<Item = f32>) -> Option<Self> {
        let [low, high] = fluxes
            .filter(|value| value.is_finite())
            .map(f64::from)
            .map(|flux| [flux, flux])
            .reduce(|[low, high], [flux, _]| [low.min(flux), high.max(flux)])?;
        Some(Self { low, high })
    }

    pub fn color(self, flux: f32) -> [u8; 3] {
        let fraction = if self.low == self.high {
            0.5
        } else {
            ((f64::from(flux) - self.low) / (self.high - self.low)).clamp(0.0, 1.0)
        };
        Self::gradient(fraction)
    }

    pub fn gradient(fraction: f64) -> [u8; 3] {
        let channel = |low: u8, high: u8| {
            (f64::from(low) + fraction * (f64::from(high) - f64::from(low))).round() as u8
        };
        [channel(42, 145), channel(63, 245), channel(153, 235)]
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
    #[serde(default, skip_serializing_if = "no_flux_levels")]
    pub(super) flux_levels: Cell<Option<DisplayLevels>>,
    // Older workspaces saved a radius multiplier for flux circles.
    #[serde(default, rename = "flux_scale", skip_serializing)]
    legacy_flux_scale: f32,
    /// Summary measurements selected independently for this pixel panel.
    #[serde(default = "ShackHartmannMeasurement::all")]
    pub measurements: Vec<ShackHartmannMeasurement>,
}

impl ShackHartmannPresentation {
    pub(super) fn new(show_slope_vectors: bool) -> Self {
        Self {
            show_subapertures: true,
            show_slope_vectors,
            show_flux: false,
            show_validity: true,
            overlay_opacity: 0.85,
            slope_scale: 1.0,
            flux_levels: Cell::new(None),
            legacy_flux_scale: 0.0,
            measurements: ShackHartmannMeasurement::all(),
        }
    }

    pub(super) fn normalized(mut self) -> Self {
        self.overlay_opacity = finite_or(self.overlay_opacity, 0.85).clamp(0.05, 1.0);
        self.slope_scale = finite_or(self.slope_scale, 1.0).clamp(0.1, 8.0);
        self.flux_levels
            .set(self.flux_levels.get().filter(|levels| {
                levels.black.is_finite() && levels.white.is_finite() && levels.black < levels.white
            }));
        self.legacy_flux_scale = 0.0;
        self
    }
}

fn finite_or(value: f32, fallback: f32) -> f32 {
    if value.is_finite() { value } else { fallback }
}

fn no_flux_levels(levels: &Cell<Option<DisplayLevels>>) -> bool {
    levels.get().is_none()
}
