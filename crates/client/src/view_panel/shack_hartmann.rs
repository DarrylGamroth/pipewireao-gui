//! Display-only Shack-Hartmann layers shared by configured pixel panels.

pub(super) mod fixture;
pub(super) mod input;
pub(super) mod render;

use serde::{Deserialize, Serialize};

use crate::array_display::{
    DisplayLevels, FluxNormalization, Scale, ScaleSettings, percentile_bounds, select_quantile,
};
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
    /// Root mean square of the slope vector magnitude over valid subapertures.
    RmsMagnitude,
}

impl ShackHartmannMeasurement {
    pub(super) fn meter(self) -> Option<super::meters::Channel> {
        match self {
            Self::Subapertures | Self::Valid => None,
            Self::MeanFlux => Some(super::meters::Channel::MeanFlux),
            Self::SlopeRmsX => Some(super::meters::Channel::SlopeX),
            Self::SlopeRmsY => Some(super::meters::Channel::SlopeY),
            Self::RmsMagnitude => Some(super::meters::Channel::Magnitude),
        }
    }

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
            "Mean flux over valid subapertures. The bar follows the displayed value with a short fade.",
        ),
        (
            Self::SlopeRmsX,
            "Slope RMS X",
            "RMS of valid X slopes. The bar follows the displayed value with a short fade.",
        ),
        (
            Self::SlopeRmsY,
            "Slope RMS Y",
            "RMS of valid Y slopes. The bar follows the displayed value with a short fade.",
        ),
        (
            Self::RmsMagnitude,
            "RMS magnitude",
            "Root mean square of the slope vector magnitude over valid subapertures.",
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
    multiplier: f64,
}

impl ShackHartmannFluxScale {
    pub const INVALID: [u8; 3] = [235, 64, 77];

    pub fn new(fluxes: impl Iterator<Item = f32>) -> Option<Self> {
        let [low, high] = fluxes
            .filter(|value| value.is_finite())
            .map(f64::from)
            .map(|flux| [flux, flux])
            .reduce(|[low, high], [flux, _]| [low.min(flux), high.max(flux)])?;
        Some(Self {
            low,
            high,
            multiplier: 1.0,
        })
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
        let relative = settings.flux_normalization == FluxNormalization::RelativeToMedian;
        if !relative && settings.percentile == 100.0 {
            return Self::new(values.filter(|v| settings.scale != Scale::Log || *v > 0.0));
        }
        let mut values: Vec<_> = values.filter(|v| v.is_finite()).map(f64::from).collect();
        if values.is_empty() {
            return None;
        }
        // The denominator describes the entire valid pupil, independent
        // of clipping and of which samples can be plotted logarithmically.
        let multiplier = if relative {
            let median = select_quantile(&mut values, 0.5);
            if median <= 0.0 {
                return None;
            }
            100.0 / median
        } else {
            1.0
        };
        if settings.scale == Scale::Log {
            values.retain(|v| *v > 0.);
            if values.is_empty() {
                return None;
            }
        }
        let (low, high) = percentile_bounds(&mut values, settings.percentile);
        Some(Self {
            low: low * multiplier,
            high: high * multiplier,
            multiplier,
        })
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
        let multiplier = match settings.flux_normalization {
            FluxNormalization::None => 1.0,
            FluxNormalization::RelativeToMedian => automatic?.multiplier,
        };
        let levels = settings.effective_levels(automatic.map(Self::levels))?;
        Some(Self {
            low: levels.black,
            high: levels.white,
            multiplier,
        })
    }

    pub(super) fn display_flux(self, flux: f32) -> f64 {
        f64::from(flux) * self.multiplier
    }

    /// Build the nonlinear transform once per map. A uniform field retains
    /// its midpoint colour without inventing a nonzero measured range.
    pub fn colors(self, settings: &ScaleSettings) -> impl Fn(f32) -> [u8; 3] + '_ {
        let normalization = settings.normalize(self.levels());
        move |flux| {
            let fraction = if settings.scale == Scale::Log && flux <= 0.0 {
                0.0
            } else {
                normalization.map_or(0.5, |n| n.fraction(self.display_flux(flux)))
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
        if self.flux.levels.get().is_none()
            && let Some(levels) = self.legacy_flux_levels.take()
        {
            let _ = self.flux.set_levels(levels);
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
    fn median_flux_uses_valid_lenslets_and_keeps_a_fixed_percent_range() {
        let mut settings = ScaleSettings::flux();
        settings.linear_threshold = Some(12.);
        settings.set_flux_normalization(FluxNormalization::RelativeToMedian);
        assert_eq!(settings.linear_threshold, None);
        let sample = |flux, valid| SubapertureMeasurement {
            flux,
            valid,
            slope: None,
        };
        let samples = [
            sample(Some(1000.), true),
            sample(Some(3000.), true),
            sample(Some(1.), false),
            sample(None, true),
            sample(Some(f32::INFINITY), true),
        ];
        let automatic = Flux::from_samples(&settings, &samples).unwrap();
        assert_eq!((automatic.low, automatic.high), (50., 150.));
        let selected = Flux::effective(&settings, Some(automatic)).unwrap();
        assert_eq!((selected.low, selected.high), (0., 150.));
        let mid = selected.colors(&settings)(2000.);
        assert_eq!(mid, Flux::gradient(2. / 3.));
        let brighter = Flux::automatic(&settings, [2000., 4000., 6000.].into_iter());
        assert_eq!(
            Flux::effective(&settings, brighter)
                .unwrap()
                .colors(&settings)(4000.),
            mid
        );
        assert_eq!(samples[0].flux, Some(1000.));
        for values in [[-1., 1.], [-3., -1.], [f32::NAN, 0.]] {
            assert!(
                Flux::effective(&settings, Flux::automatic(&settings, values.into_iter()))
                    .is_none()
            );
        }
        settings.set_flux_normalization(FluxNormalization::None);
        assert_eq!(settings, ScaleSettings::flux());
    }

    #[test]
    fn median_is_independent_of_log_filtering_and_percentile_clipping() {
        let mut settings = ScaleSettings::flux();
        settings.scale = Scale::Log;
        settings.percentile = 75.;
        settings.set_flux_normalization(FluxNormalization::RelativeToMedian);
        assert_eq!(settings.levels.get().unwrap().black, 1.);
        // The median is 2 including the zero. The positive quartiles are 2 and 6.
        let range = Flux::automatic(&settings, [0., 1., 3., 9.].into_iter()).unwrap();
        assert_eq!((range.low, range.high), (100., 300.));
        assert_eq!(range.colors(&settings)(0.), Flux::gradient(0.));
    }

    #[test]
    fn hold_on_a_uniform_flux_frame_centres_its_value_and_survives_the_next_frame() {
        let settings = ScaleSettings::flux();
        let flat = Flux::from_samples(
            &settings,
            &[SubapertureMeasurement {
                flux: Some(42.),
                valid: true,
                slope: None,
            }],
        )
        .unwrap();
        settings.set_range(
            crate::array_display::DisplayRange::Hold,
            Some(flat.levels()),
        );
        let brighter = Flux::new([70., 80.].into_iter());
        let held = Flux::effective(&settings, brighter).unwrap();
        assert_eq!(held.low.midpoint(held.high), 42.);
        assert!(held.low < held.high);
        assert_eq!(held.colors(&settings)(42.), Flux::gradient(0.5));
        assert_eq!(held.colors(&settings)(70.), Flux::gradient(1.0));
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
