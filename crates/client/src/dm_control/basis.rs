//! Sampled and analytic engineering shapes in declared physical command order.
use serde::{Deserialize, Serialize};

/// Add a scaled basis contribution to an existing engineering offset.
/// Implementations preserve their declared normalization and command order.
pub trait ShapeBasis {
    fn accumulate(&self, amplitude: f32, destination: &mut [f32]) -> Result<(), String>;
}

pub(super) fn validate_positions(
    positions: impl ExactSizeIterator<Item = [f64; 2]>,
    count: usize,
    bound: f64,
) -> Result<(), String> {
    if count == 0 || positions.len() != count {
        return Err("Invalid shape coordinate count".into());
    }
    let mut occupied = std::collections::BTreeSet::new();
    for [x, y] in positions {
        if !x.is_finite() || !y.is_finite() || x.abs() > bound || y.abs() > bound {
            return Err("Invalid shape coordinates".into());
        }
        // Positive and negative zero denote the same coordinate.
        let bits = |value: f64| if value == 0.0 { 0 } else { value.to_bits() };
        if !occupied.insert([bits(x), bits(y)]) {
            return Err("Duplicate shape command positions".into());
        }
    }
    Ok(())
}

impl ShapeBasis for super::ShapeMode {
    fn accumulate(&self, amplitude: f32, destination: &mut [f32]) -> Result<(), String> {
        if !amplitude.is_finite() || destination.len() != self.values.len() {
            return Err("Invalid sampled shape composition".into());
        }
        for (value, &sample) in destination.iter_mut().zip(&self.values) {
            *value += amplitude * sample;
        }
        Ok(())
    }
}

/// Owner-declared Fourier coordinates and allowed integer wavevectors.
/// Coordinates are dimensionless source-axis positions, in physical command order.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct FourierControlBinding {
    pub axis_units: String,
    pub positions: Vec<[f32; 2]>,
    pub frequencies: Vec<[i32; 2]>,
}

impl FourierControlBinding {
    pub const X_LABEL: &str = "X cycles";
    pub const Y_LABEL: &str = "Y cycles";
    pub const PHASE_LABEL: &str = "Phase (°)";
    pub const AMPLITUDE_LABEL: &str = "Amplitude";

    /// Select a declared pair for a new X value, retaining Y when supported.
    pub fn frequency_with_x(&self, x: i32, y: i32) -> Option<[i32; 2]> {
        self.frequencies
            .iter()
            .copied()
            .filter(|pair| pair[0] == x)
            .min_by_key(|pair| pair[1] != y)
    }

    pub(super) fn validate(&self, count: usize) -> Result<(), String> {
        validate_positions(self.positions.iter().map(|p| p.map(f64::from)), count, 0.5)?;
        if self.axis_units.trim().is_empty()
            || self.axis_units.len() > 128
            || self.frequencies.is_empty()
            || self.frequencies.len() > 256
        {
            return Err("Invalid owner Fourier geometry".into());
        }
        let mut frequencies = std::collections::BTreeSet::new();
        for &frequency @ [x, y] in &self.frequencies {
            if x.unsigned_abs() > 64
                || !(0..=64).contains(&y)
                || (y == 0 && x <= 0)
                || !frequencies.insert(frequency)
            {
                return Err("Invalid Fourier wavevectors".into());
            }
            let (mut ss, mut cc, mut sc) = (0.0_f64, 0.0_f64, 0.0_f64);
            for &position in &self.positions {
                let (s, c) = quadratures(position, frequency);
                ss += s * s;
                cc += c * c;
                sc += s * c;
            }
            // Positive-definite sampled Gram matrix excludes degenerate phases.
            if ss * cc - sc * sc <= 1e-10 * (count as f64).powi(2) {
                return Err("Degenerate sampled Fourier phase".into());
            }
        }
        Ok(())
    }

    pub fn compose(
        &self,
        frequency: [i32; 2],
        phase_degrees: f32,
        amplitude: f32,
        destination: &mut [f32],
    ) -> Result<(), String> {
        self.compose_controlled(frequency, phase_degrees, amplitude, None, destination)
    }

    pub(crate) fn compose_controlled(
        &self,
        frequency: [i32; 2],
        phase_degrees: f32,
        amplitude: f32,
        controlled: Option<&[bool]>,
        destination: &mut [f32],
    ) -> Result<(), String> {
        if !self.frequencies.contains(&frequency) {
            return Err("Fourier wavevector is not declared by the owner".into());
        }
        FourierShape {
            positions: &self.positions,
            frequency,
            phase_degrees,
            controlled,
        }
        .accumulate(amplitude, destination)
    }
}

/// Evaluate the AOC spatial-sinusoidal convention from its declared Float32
/// coordinates. Exact quarter-cycle samples retain sinpi/cospi zeros.
fn quadratures([x, y]: [f32; 2], [kx, ky]: [i32; 2]) -> (f64, f64) {
    let phase = f64::from(2.0_f32 * (kx as f32 * x + ky as f32 * y));
    let quarters = phase * 2.0;
    if quarters.fract() == 0.0 {
        return match (quarters as i32).rem_euclid(4) {
            0 => (0.0, 1.0),
            1 => (1.0, 0.0),
            2 => (0.0, -1.0),
            _ => (-1.0, 0.0),
        };
    }
    let (s, c) = (std::f64::consts::PI * phase.rem_euclid(2.0)).sin_cos();
    (f64::from(s as f32), f64::from(c as f32))
}

struct FourierShape<'a> {
    positions: &'a [[f32; 2]],
    frequency: [i32; 2],
    phase_degrees: f32,
    controlled: Option<&'a [bool]>,
}

impl ShapeBasis for FourierShape<'_> {
    fn accumulate(&self, amplitude: f32, destination: &mut [f32]) -> Result<(), String> {
        if !self.phase_degrees.is_finite()
            || !amplitude.is_finite()
            || self.positions.is_empty()
            || destination.len() != self.positions.len()
            || self
                .controlled
                .is_some_and(|mask| mask.len() != destination.len())
        {
            return Err("Invalid Fourier composition".into());
        }
        let (s, c) = f64::from(self.phase_degrees).to_radians().sin_cos();
        let sample = |position| {
            let (a, b) = quadratures(position, self.frequency);
            c * a + s * b
        };
        let selected = |index: usize| self.controlled.is_none_or(|mask| mask[index]);
        let count = (0..destination.len())
            .filter(|&index| selected(index))
            .count();
        if count == 0 {
            return Err("Fourier shape has no controlled actuators".into());
        }
        let energy = self
            .positions
            .iter()
            .enumerate()
            .filter(|(index, _)| selected(*index))
            .map(|(_, &p)| sample(p).powi(2))
            .sum::<f64>();
        let rms = (energy / count as f64).sqrt();
        if !rms.is_finite() || rms < 1e-6 {
            return Err("Degenerate sampled Fourier phase".into());
        }
        if amplitude != 0.0 {
            for (index, (value, &position)) in
                destination.iter_mut().zip(self.positions).enumerate()
            {
                if selected(index) {
                    *value += (f64::from(amplitude) * sample(position) / rms) as f32;
                }
            }
        }
        Ok(())
    }
}
