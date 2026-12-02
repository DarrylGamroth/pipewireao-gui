//! Real Zernike polynomials with explicit radial and azimuthal orders.
use super::{ShapeBasis, ShapeMode};
use serde::{Deserialize, Serialize};

/// Owner-named mode; positive m uses cosine, negative m uses sine.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ZernikeMode {
    pub name: String,
    pub n: u8,
    pub m: i8,
}

/// Owner-declared normalized source coordinates in physical command order.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ZernikeControlBinding {
    pub positions: Vec<[f64; 2]>,
    pub modes: Vec<ZernikeMode>,
}

impl ZernikeControlBinding {
    pub(super) fn validate(&self, count: usize) -> Result<(), String> {
        super::basis::validate_positions(self.positions.iter().copied(), count, 1.0)?;
        if self.modes.is_empty() || self.modes.len() > 64 {
            return Err("Invalid owner Zernike modes".into());
        }
        let mut names = std::collections::BTreeSet::new();
        let mut orders = std::collections::BTreeSet::new();
        for mode in &self.modes {
            let m = mode.m.unsigned_abs();
            if mode.name.trim().is_empty()
                || mode.name.len() > 128
                || mode.n > 12
                || m > mode.n
                || (mode.n - m) % 2 != 0
                || !names.insert(&mode.name)
                || !orders.insert((mode.n, mode.m))
            {
                return Err("Invalid Zernike mode name or orders".into());
            }
            ZernikeShape {
                positions: &self.positions,
                mode,
            }
            .peak()?;
        }
        Ok(())
    }

    /// Prepare once on configuration admission; render and edit paths use the
    /// existing sampled-mode interface and do not evaluate radial polynomials.
    pub(super) fn prepare(&self, count: usize) -> Result<Vec<ShapeMode>, String> {
        self.validate(count)?;
        self.modes
            .iter()
            .map(|mode| {
                let mut values = vec![0.0; self.positions.len()];
                ZernikeShape {
                    positions: &self.positions,
                    mode,
                }
                .accumulate(1.0, &mut values)?;
                Ok(ShapeMode {
                    name: mode.name.clone(),
                    values,
                })
            })
            .collect()
    }
}

struct ZernikeShape<'a> {
    positions: &'a [[f64; 2]],
    mode: &'a ZernikeMode,
}

impl ZernikeShape<'_> {
    fn sample(&self, [x, y]: [f64; 2]) -> f32 {
        let n = i32::from(self.mode.n);
        let m = i32::from(self.mode.m.unsigned_abs());
        let r = (x * x + y * y).sqrt();
        let theta = y.atan2(x);
        let mut radial = 0.0;
        // Standard radial polynomial, matching AOS zernike_radial. Orders are
        // bounded at admission; all factorials through 12 are exactly representable.
        for k in 0..=(n - m) / 2 {
            let numerator = if k % 2 == 0 { 1.0 } else { -1.0 } * factorial(n - k);
            let denominator =
                factorial(k) * factorial((n + m) / 2 - k) * factorial((n - m) / 2 - k);
            radial += numerator / denominator * r.powi(n - 2 * k);
        }
        let angle = f64::from(m) * theta;
        let angular = if self.mode.m >= 0 {
            angle.cos()
        } else {
            angle.sin()
        };
        // AOS stores raw samples as Float32 before sampled-peak normalization.
        (radial * angular) as f32
    }

    fn peak(&self) -> Result<f32, String> {
        let mut peak = 0.0_f32;
        for &position in self.positions {
            let value = self.sample(position);
            if !value.is_finite() {
                return Err("Non-finite Zernike sample".into());
            }
            peak = peak.max(value.abs());
        }
        if peak <= 1e-6 {
            return Err("Degenerate sampled Zernike mode".into());
        }
        Ok(peak)
    }
}

impl ShapeBasis for ZernikeShape<'_> {
    fn accumulate(&self, amplitude: f32, destination: &mut [f32]) -> Result<(), String> {
        if !amplitude.is_finite() || destination.len() != self.positions.len() {
            return Err("Invalid Zernike composition".into());
        }
        let peak = self.peak()?;
        for (value, &position) in destination.iter_mut().zip(self.positions) {
            *value += amplitude * (self.sample(position) / peak);
        }
        Ok(())
    }
}

fn factorial(n: i32) -> f64 {
    (1..=n).map(f64::from).product()
}
