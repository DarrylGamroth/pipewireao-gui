//! Display-only Shack-Hartmann layers shared by configured pixel panels.

pub(super) mod fixture;
pub(super) mod input;
pub(super) mod render;

use serde::{Deserialize, Serialize};

use crate::array_display::{DisplayLevels, Scale, ScaleSettings, percentile_bounds};
use crate::operator_view::{ColormapCatalog, ScalarColormap};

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

    pub const DEFAULT_PALETTE: &str = "Blue–cyan";

    pub fn palettes(
        catalog: &ColormapCatalog,
    ) -> impl Iterator<Item = Option<ScalarColormap>> + '_ {
        std::iter::once(None).chain(catalog.choices().map(Some))
    }

    pub fn palette_name(map: Option<&ScalarColormap>) -> &str {
        map.map_or(Self::DEFAULT_PALETTE, ScalarColormap::name)
    }

    /// Flux is already calibrated. Ignore rejected lenslets before computing
    /// quantiles, and never round fractional measurements to detector counts.
    pub fn automatic(settings: &ScaleSettings, values: impl Iterator<Item = f32>) -> Option<Self> {
        let values = values.filter(|v| v.is_finite() && (settings.scale != Scale::Log || *v > 0.0));
        if settings.percentile == 100.0 {
            return Self::new(values);
        }
        let mut values: Vec<_> = values.map(f64::from).collect();
        if values.is_empty() {
            return None;
        }
        let (low, high) = percentile_bounds(&mut values, settings.percentile);
        Some(Self { low, high })
    }

    pub fn from_samples(
        settings: &ScaleSettings,
        samples: &[super::SubapertureMeasurement],
    ) -> Option<Self> {
        Self::automatic(
            settings,
            samples.iter().filter(|s| s.valid).filter_map(|s| s.flux),
        )
    }

    pub fn levels(self) -> DisplayLevels {
        DisplayLevels {
            black: self.low,
            white: self.high,
        }
    }

    pub fn effective(settings: &ScaleSettings, automatic: Option<Self>) -> Option<Self> {
        settings
            .levels
            .get()
            .map(|l| Self {
                low: l.black,
                high: l.white,
            })
            .or(automatic)
    }

    /// Build the nonlinear transform once per map. A uniform field retains
    /// its midpoint colour without inventing a nonzero measured range.
    pub fn colors(self, settings: &ScaleSettings) -> impl Fn(f32) -> [u8; 3] + '_ {
        let normalization = settings.normalize(self.levels());
        move |flux| {
            let fraction = if settings.scale == Scale::Log && flux <= 0.0 {
                0.0
            } else {
                normalization.map_or(0.5, |n| n.fraction(f64::from(flux)))
            };
            settings.rgb(fraction, Self::gradient)
        }
    }

    pub fn color(self, flux: f32) -> [u8; 3] {
        self.colors(&ScaleSettings::flux())(flux)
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
    #[serde(default = "ScaleSettings::flux")]
    pub(super) flux: ScaleSettings,
    #[serde(default, rename = "flux_levels", skip_serializing)]
    legacy_flux_levels: Option<DisplayLevels>,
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
            flux: ScaleSettings::flux(),
            legacy_flux_levels: None,
            legacy_flux_scale: 0.0,
            measurements: ShackHartmannMeasurement::all(),
        }
    }

    pub(super) fn normalized(mut self) -> Self {
        self.overlay_opacity = finite_or(self.overlay_opacity, 0.85).clamp(0.05, 1.0);
        self.slope_scale = finite_or(self.slope_scale, 1.0).clamp(0.1, 8.0);
        if self.flux.levels.get().is_none() {
            self.flux.levels.set(self.legacy_flux_levels.take());
        }
        self.legacy_flux_scale = 0.0;
        self
    }
}

fn finite_or(value: f32, fallback: f32) -> f32 {
    if value.is_finite() { value } else { fallback }
}

#[cfg(test)]
mod tests {
    use super::{ShackHartmannFluxScale as Flux, *};
    use crate::view_panel::SubapertureMeasurement;

    #[test]
    fn flux_percentiles_ignore_invalid_and_missing_samples_without_rounding() {
        let sample = |flux, valid| SubapertureMeasurement {
            slope: None,
            flux,
            valid,
        };
        let samples = [
            sample(Some(3.), true),
            sample(Some(1000.), false),
            sample(None, true),
            sample(Some(2.), true),
            sample(Some(f32::NAN), true),
            sample(Some(1.), true),
        ];
        let mut settings = ScaleSettings::flux();
        let full = Flux::from_samples(&settings, &samples).unwrap();
        assert_eq!((full.low, full.high), (1., 3.));
        assert_eq!(full.colors(&settings)(2.), Flux::gradient(0.5));
        settings.percentile = 75.;
        let clipped = Flux::from_samples(&settings, &samples).unwrap();
        assert_eq!((clipped.low, clipped.high), (1.5, 2.5));
        assert_eq!(clipped.colors(&settings)(1.), Flux::gradient(0.));
        assert!(Flux::from_samples(&settings, &samples[1..3]).is_none());
    }

    #[test]
    fn log_flux_uses_positive_limits_and_manual_levels_override_only_the_range() {
        let mut settings = ScaleSettings::flux();
        settings.scale = Scale::Log;
        assert!(Flux::automatic(&settings, [-1., 0.].into_iter()).is_none());
        let flat = Flux::automatic(&settings, [-1., 0., 10.].into_iter()).unwrap();
        assert_eq!((flat.low, flat.high), (10., 10.));
        assert_eq!(flat.colors(&settings)(0.), Flux::gradient(0.));
        assert_eq!(flat.colors(&settings)(10.), Flux::gradient(0.5));
        settings
            .set_levels(DisplayLevels {
                black: 1.,
                white: 100.,
            })
            .unwrap();
        assert!(
            settings
                .set_levels(DisplayLevels {
                    black: 0.,
                    white: 100.
                })
                .is_err()
        );
        let manual = Flux::effective(&settings, Some(flat)).unwrap();
        assert_eq!(manual.colors(&settings)(10.), Flux::gradient(0.5));
        settings.colormap = Some(ScalarColormap::Viridis);
        assert_eq!(manual.colors(&settings)(0.), [68, 1, 84]);
        assert_eq!(manual.colors(&settings)(150.), [253, 231, 37]);
    }

    #[test]
    fn saved_flux_levels_from_older_overlays_keep_their_palette_and_range() {
        let mut old = serde_json::to_value(ShackHartmannPresentation::new(true)).unwrap();
        old.as_object_mut().unwrap().remove("flux");
        old["flux_levels"] = serde_json::json!({"black":4.25,"white":10.5});
        let restored = serde_json::from_value::<ShackHartmannPresentation>(old)
            .unwrap()
            .normalized();
        let expected = ScaleSettings::flux();
        expected
            .set_levels(DisplayLevels {
                black: 4.25,
                white: 10.5,
            })
            .unwrap();
        assert_eq!(restored.flux, expected);
        assert!(
            serde_json::to_value(restored)
                .unwrap()
                .get("flux_levels")
                .is_none()
        );
    }
}
