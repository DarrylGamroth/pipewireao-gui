//! Display normalization in source units; source pixels remain unchanged.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Scale {
    #[default]
    Linear,
    Log,
    SymmetricLog,
    Asinh,
    Power,
}

impl Scale {
    pub const ALL: [Self; 5] = [
        Self::Linear,
        Self::Log,
        Self::SymmetricLog,
        Self::Asinh,
        Self::Power,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Linear => "Linear",
            Self::Log => "Log",
            Self::SymmetricLog => "Symmetric log",
            Self::Asinh => "ASINH",
            Self::Power => "Power",
        }
    }
}

pub const POWER_EXPONENT_RANGE: std::ops::RangeInclusive<f64> = 0.1..=10.0;

pub fn default_power_exponent() -> f64 {
    0.5
}

pub(super) fn valid_power_exponent(value: f64) -> f64 {
    if POWER_EXPONENT_RANGE.contains(&value) {
        value
    } else {
        default_power_exponent()
    }
}

pub(super) fn automatic_threshold(black: f64, white: f64) -> f64 {
    (black.abs().max(white.abs()) * 0.01).max(f64::MIN_POSITIVE)
}

/// Base-10 symmetric log with Matplotlib's default linscale = 1.
/// Dividing the transform by linthresh leaves normalized colours unchanged.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Normalization {
    scale: Scale,
    threshold: f64,
    log_threshold: f64,
    power_exponent: f64,
    linear_factor: f64,
    pub(super) black: f64,
    pub(super) white: f64,
    pub(super) transformed_black: f64,
    pub(super) transformed_white: f64,
}

impl Normalization {
    pub fn new(
        scale: Scale,
        black: f64,
        white: f64,
        threshold: Option<f64>,
        power_exponent: f64,
    ) -> Option<Self> {
        if !black.is_finite()
            || !white.is_finite()
            || black >= white
            || (scale == Scale::Log && black <= 0.0)
        {
            return None;
        }
        let mut normalization = Self {
            scale,
            threshold: threshold
                .filter(|value| value.is_finite() && *value > 0.0)
                .unwrap_or_else(|| automatic_threshold(black, white)),
            log_threshold: 0.0,
            power_exponent: valid_power_exponent(power_exponent),
            // Two finite endpoints can be farther apart than f64::MAX.
            linear_factor: if (white - black).is_infinite() {
                0.5
            } else {
                1.0
            },
            black,
            white,
            transformed_black: 0.0,
            transformed_white: 0.0,
        };
        normalization.log_threshold = normalization.threshold.ln();
        normalization.transformed_black = normalization.transform(black);
        normalization.transformed_white = normalization.transform(white);
        let span = normalization.transformed_white - normalization.transformed_black;
        (span.is_finite() && span > 0.0).then_some(normalization)
    }

    fn transform(self, value: f64) -> f64 {
        match self.scale {
            Scale::Linear | Scale::Power => value * self.linear_factor,
            Scale::Log => value.ln(),
            Scale::Asinh => {
                let scaled = value / self.threshold;
                if scaled.is_finite() {
                    scaled.asinh()
                } else {
                    // asinh(x) approaches ln(2x) before x can overflow here.
                    value.signum()
                        * (value.abs().ln() - self.log_threshold + std::f64::consts::LN_2)
                }
            }
            Scale::SymmetricLog => {
                let magnitude = value.abs();
                if magnitude <= self.threshold {
                    value / self.threshold * (10.0 / 9.0)
                } else {
                    value.signum()
                        * (10.0 / 9.0
                            + (magnitude.ln() - self.log_threshold) / std::f64::consts::LN_10)
                }
            }
        }
    }

    pub(super) fn inverse(self, value: f64) -> f64 {
        match self.scale {
            Scale::Linear | Scale::Power => value / self.linear_factor,
            Scale::Log => value.exp(),
            Scale::Asinh if value.abs() < 20.0 => self.threshold * value.sinh(),
            Scale::Asinh => {
                value.signum() * (self.log_threshold + value.abs() - std::f64::consts::LN_2).exp()
            }
            Scale::SymmetricLog if value.abs() <= 10.0 / 9.0 => {
                value / (10.0 / 9.0) * self.threshold
            }
            Scale::SymmetricLog => {
                value.signum()
                    * (self.log_threshold + (value.abs() - 10.0 / 9.0) * std::f64::consts::LN_10)
                        .exp()
            }
        }
    }

    pub fn labels(self) -> (String, String) {
        (
            super::format_level(self.black),
            super::format_level(self.white),
        )
    }

    /// Quantize after the stretch, identically for texture and terminal pixels.
    pub fn level(self, value: f64) -> u8 {
        (self.fraction(value) * 255.0).round() as u8
    }

    pub(crate) fn fraction(self, value: f64) -> f64 {
        if value.is_nan() || value <= self.black {
            return 0.0;
        }
        if value >= self.white {
            return 1.0;
        }
        let fraction = ((self.transform(value) - self.transformed_black)
            / (self.transformed_white - self.transformed_black))
            .clamp(0.0, 1.0);
        if self.scale == Scale::Power {
            fraction.powf(self.power_exponent)
        } else {
            fraction
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logarithmic_decades_are_even_and_nonpositive_values_are_under_range() {
        let scale =
            Normalization::new(Scale::Log, 1.0, 1000.0, None, default_power_exponent()).unwrap();
        for (value, expected) in [
            (-10.0, 0.0),
            (0.0, 0.0),
            (1.0, 0.0),
            (10.0, 1.0 / 3.0),
            (100.0, 2.0 / 3.0),
            (1000.0, 1.0),
        ] {
            assert!((scale.fraction(value) - expected).abs() < 1.0e-12);
        }
        assert_eq!(scale.fraction(f64::NAN), 0.0);
        assert_eq!(scale.fraction(f64::INFINITY), 1.0);
    }

    #[test]
    fn symmetric_log_preserves_sign_zero_and_a_linear_core() {
        let scale = Normalization::new(
            Scale::SymmetricLog,
            -100.0,
            100.0,
            Some(1.0),
            default_power_exponent(),
        )
        .unwrap();
        assert_eq!(scale.fraction(0.0), 0.5);
        assert!((scale.fraction(1.0) - 19.0 / 28.0).abs() < 1.0e-12);
        for value in [0.001, 0.1, 0.5, 1.0, 2.0, 10.0, 100.0] {
            assert!((scale.fraction(value) + scale.fraction(-value) - 1.0).abs() < 1.0e-12);
            assert!((scale.inverse(scale.transform(value)) - value).abs() <= value * 1.0e-12);
        }
        assert!((scale.transform(0.5) * 2.0 - scale.transform(1.0)).abs() < 1.0e-12);
    }

    #[test]
    fn asinh_preserves_signed_zero_and_round_trips_large_ratios() {
        let scale = Normalization::new(Scale::Asinh, -100.0, 100.0, Some(0.5), 1.0).unwrap();
        assert_eq!(scale.fraction(0.0), 0.5);
        assert!(scale.fraction(1.0) > 0.5 && scale.fraction(1.0) < scale.fraction(10.0));
        for value in [-100.0, -1.0, 0.0, 0.25, 1.0, 100.0] {
            assert!((scale.inverse(scale.transform(value)) - value).abs() < 1.0e-12);
        }
        let extreme =
            Normalization::new(Scale::Asinh, -1.0e200, 1.0e200, Some(1.0e-200), 1.0).unwrap();
        assert!((extreme.inverse(extreme.transform(-1.0e200)) / -1.0e200 - 1.0).abs() < 1.0e-12);
    }

    #[test]
    fn power_applies_exponent_after_normalizing_to_the_display_range() {
        for (exponent, expected) in [(0.5, 0.5), (1.0, 0.25), (2.0, 0.0625)] {
            let scale = Normalization::new(Scale::Power, -4.0, 4.0, None, exponent).unwrap();
            assert_eq!(scale.fraction(-2.0), expected);
            assert_eq!(scale.fraction(-5.0), 0.0);
            assert_eq!(scale.fraction(5.0), 1.0);
        }
        assert_eq!(valid_power_exponent(f64::NAN), default_power_exponent());
    }

    #[test]
    fn normalization_rejects_invalid_levels_and_covers_negative_only_ranges() {
        assert!(
            Normalization::new(Scale::Log, -1.0, 100.0, None, default_power_exponent()).is_none()
        );
        assert!(
            Normalization::new(Scale::Linear, 1.0, 1.0, None, default_power_exponent()).is_none()
        );
        assert!(
            Normalization::new(Scale::Linear, f64::NAN, 1.0, None, default_power_exponent())
                .is_none()
        );
        let scale = Normalization::new(
            Scale::SymmetricLog,
            -100.0,
            -1.0,
            Some(1.0),
            default_power_exponent(),
        )
        .unwrap();
        assert_eq!(scale.fraction(-100.0), 0.0);
        assert!((scale.fraction(-10.0) - 0.5).abs() < 1.0e-12);
        assert_eq!(scale.fraction(-1.0), 1.0);
    }
}
