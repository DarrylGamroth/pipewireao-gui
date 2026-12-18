pub(crate) const ADU_PER_EXPOSURE: &str = "ADU per exposure";

/// Use the same detector-unit labels for configured and published values.
pub(crate) fn display_units(units: &str) -> &str {
    match units {
        "ADC" | "ADC counts" | "adu" => "ADU",
        "ADC counts per exposure" => ADU_PER_EXPOSURE,
        _ => units,
    }
}

/// Abbreviate pixel measurements at the display boundary. Preserve the
/// original source units for configuration, channel matching and export.
pub fn compact_units(units: &str) -> &str {
    match units.trim() {
        "pixel"
        | "pixels"
        | "Pixel"
        | "Pixels"
        | "detector pixel"
        | "detector pixels"
        | "pixel centroid offset"
        | "detector pixel; reference-subtracted centroid" => "px",
        "pixel per native command" => "px per native command",
        "normalized pixel per micrometre OPD" => "normalized px/µm OPD",
        "pixel / controller-coordinate micrometre surface OPD" => {
            "px / controller-coordinate µm surface OPD"
        }
        "ADU/pixel" => "ADU/px",
        "electrons/pixel" => "electrons/px",
        "pixel/s" | "pixels/s" => "px/s",
        "pixel per actuator pitch" => "px per actuator pitch",
        "pixel RMS per component across exposures" => "px RMS per component across exposures",
        _ => units,
    }
}

/// Conversion used at the presentation boundary. Observations and stored limits
/// stay in their declared units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DisplayUnit<'a> {
    label: &'a str,
    factor: f64,
}

macro_rules! metric_family {
    ($unit:literal) => {
        &[
            (-15, concat!("f", $unit)),
            (-12, concat!("p", $unit)),
            (-9, concat!("n", $unit)),
            (-6, concat!("µ", $unit)),
            (-3, concat!("m", $unit)),
            (0, $unit),
            (3, concat!("k", $unit)),
            (6, concat!("M", $unit)),
            (9, concat!("G", $unit)),
            (12, concat!("T", $unit)),
        ]
    };
}

type Family = &'static [(i32, &'static str)];
const LENGTH: Family = metric_family!("m");
const OPD: Family = metric_family!("m OPD");
const TIME: Family = metric_family!("s");
const FREQUENCY: Family = metric_family!("Hz");
const VOLTAGE: Family = metric_family!("V");
const CURRENT: Family = metric_family!("A");
const POWER: Family = metric_family!("W");

fn metric(units: &str) -> Option<(Family, i32)> {
    let (prefix, family) = ["m OPD", "Hz", "s", "V", "A", "W", "m"]
        .into_iter()
        .zip([OPD, FREQUENCY, TIME, VOLTAGE, CURRENT, POWER, LENGTH])
        .find_map(|(base, family)| units.strip_suffix(base).map(|prefix| (prefix, family)))?;
    let exponent = match prefix {
        "f" => -15,
        "p" => -12,
        "n" => -9,
        "µ" | "μ" | "u" => -6,
        "m" => -3,
        "c" => -2,
        "" => 0,
        "k" => 3,
        "M" => 6,
        "G" => 9,
        "T" => 12,
        _ => return None,
    };
    Some((family, exponent))
}

fn magnitude_order(magnitude: f64, exponent: i32) -> Option<f64> {
    (magnitude.is_finite() && magnitude != 0.0)
        .then(|| magnitude.abs().log10() + f64::from(exponent))
}

impl<'a> DisplayUnit<'a> {
    /// Pick a common unit for a whole range, so its signs and relative sizes stay legible.
    pub fn for_range(units: &'a str, magnitude: f64) -> Self {
        let Some((family, exponent)) = metric(units) else {
            return Self {
                label: compact_units(display_units(units)),
                factor: 1.0,
            };
        };
        Self::from_order(
            units,
            family,
            exponent,
            magnitude_order(magnitude, exponent),
        )
    }

    /// Compatible axes use the same prefix, including axes authored with different prefixes.
    pub fn for_pair(units: [&'a str; 2], magnitudes: [f64; 2]) -> [Self; 2] {
        if let [Some((a, x)), Some((b, y))] = units.map(metric)
            && a == b
        {
            let order = magnitude_order(magnitudes[0], x)
                .into_iter()
                .chain(magnitude_order(magnitudes[1], y))
                .reduce(f64::max);
            // For a zero-only pair use the first axis's chosen unit for both.
            let first = Self::from_order(units[0], a, x, order);
            let second = Self {
                label: first.label,
                factor: 10f64.powi(y - x) * first.factor,
            };
            return [first, second];
        }
        std::array::from_fn(|i| Self::for_range(units[i], magnitudes[i]))
    }

    fn from_order(units: &'a str, family: Family, native: i32, order: Option<f64>) -> Self {
        // Submicron optical excursions are commonly specified in µm and nm.
        let target = match order {
            Some(order) if family == OPD && (-7.0..-3.0).contains(&order) => -6,
            Some(order) if family == OPD && order < -7.0 => -9,
            Some(order) => ((order / 3.0).floor().clamp(-5.0, 4.0) as i32) * 3,
            None if family == OPD && native == 0 => -6,
            None => native,
        };
        let label = family
            .iter()
            .find(|(exp, _)| *exp == target)
            .map_or(units, |(_, label)| *label);
        Self {
            label,
            factor: 10f64.powi(native - target),
        }
    }

    pub fn label(self) -> &'a str {
        self.label
    }
    pub fn factor(self) -> f64 {
        self.factor
    }
    pub fn to_display(self, native: f64) -> f64 {
        native * self.factor
    }
    pub fn to_native(self, display: f64) -> f64 {
        display / self.factor
    }

    /// Format an editable value so accepting its displayed text preserves the native f32.
    pub fn format_f32(self, native: f32) -> String {
        let displayed = self.to_display(native.into());
        let short = (displayed as f32).to_string();
        if short
            .parse::<f64>()
            .is_ok_and(|parsed| (self.to_native(parsed) as f32).to_bits() == native.to_bits())
        {
            short
        } else {
            // Nine significant digits also preserve native f32 when the scaled
            // value falls between f32 steps in the display unit.
            format!("{displayed:.8e}")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metric_scales_preserve_identity_and_round_trip() {
        for (source, value, expected, reading) in [
            ("m OPD", -0.8e-6, "µm OPD", -0.8),
            ("um OPD", 0.025, "nm OPD", 25.0),
            ("μm", 3500.0, "mm", 3.5),
            ("cm", 0.25, "mm", 2.5),
            ("ms", 0.002, "µs", 2.0),
            ("Hz", 1200.0, "kHz", 1.2),
            ("ADU/pixel", 0.0003, "ADU/px", 0.0003),
            ("electrons/pixel", 1.0, "electrons/px", 1.0),
            ("pixel", 0.002, "px", 0.002),
            ("pixels", 1000.0, "px", 1000.0),
            ("detector pixels", 11.0, "px", 11.0),
            ("pixels/s", 2.0, "px/s", 2.0),
            (
                "pixel per actuator pitch",
                0.4,
                "px per actuator pitch",
                0.4,
            ),
            (
                "pixel RMS per component across exposures",
                0.5,
                "px RMS per component across exposures",
                0.5,
            ),
            (
                "pixel per native command",
                1.0,
                "px per native command",
                1.0,
            ),
            (
                "normalized pixel per micrometre OPD",
                1.0,
                "normalized px/µm OPD",
                1.0,
            ),
            (
                "pixel / controller-coordinate micrometre surface OPD",
                1.0,
                "px / controller-coordinate µm surface OPD",
                1.0,
            ),
            ("pixel centroid offset", 1.0, "px", 1.0),
            ("relative_pixel_power", 1.0, "relative_pixel_power", 1.0),
            ("subpixel", 1.0, "subpixel", 1.0),
        ] {
            let unit = DisplayUnit::for_range(source, value);
            assert_eq!(unit.label(), expected);
            assert!((unit.to_display(value) - reading).abs() < 1e-12);
            assert!((unit.to_native(reading) - value).abs() <= value.abs() * 1e-12);
        }
    }

    #[test]
    fn editable_text_round_trips_native_float_bits() {
        let unit = DisplayUnit::for_range("m OPD", 2e-6);
        assert_eq!(unit.format_f32(8e-7), "0.8");
        for value in [
            f32::MAX,
            f32::MIN_POSITIVE,
            f32::from_bits(1),
            -0.0_f32,
            f32::from_bits(0x3516_cb4d),
            -5.265432e-9,
        ] {
            let displayed = unit.format_f32(value).parse().unwrap();
            assert_eq!(
                (unit.to_native(displayed) as f32).to_bits(),
                value.to_bits()
            );
        }
    }

    #[test]
    fn compatible_axes_share_extent_and_unknown_units_remain_distinct() {
        let [x, y] = DisplayUnit::for_pair(["nm OPD", "m OPD"], [10.0, -0.8e-6]);
        assert_eq!([x.label(), y.label()], ["µm OPD"; 2]);
        assert!((x.to_display(800.0) - y.to_display(0.8e-6)).abs() < 1e-12);
        let [x, y] = DisplayUnit::for_pair(["nm", "ms"], [1.0, 2000.0]);
        assert_eq!([x.label(), y.label()], ["nm", "s"]);
        for value in [0.0, f64::NAN, f64::INFINITY] {
            assert_eq!(DisplayUnit::for_range("m OPD", value).label(), "µm OPD");
            assert_eq!(DisplayUnit::for_range("ADC counts", value).label(), "ADU");
        }
    }
}
