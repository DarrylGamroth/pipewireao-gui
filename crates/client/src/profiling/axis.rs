//! Common heatmap coordinates for egui and character cells.
use super::{BinWidth, Heatmap, histogram};

/// Smallest divisor of half the history span that leaves room between labels.
pub fn history_tick_seconds(max_intervals: usize) -> usize {
    [1, 2, 5, 10, 15, 30]
        .into_iter()
        .find(|s| 60 / s <= max_intervals)
        .unwrap_or(60)
}

/// Bin boundaries are independent of the axis scale. A wide range
/// switches to log coordinates to keep the central band readable.
pub struct LatencyAxis {
    width: Option<BinWidth>,
    min: f64,
    max: f64,
    pub logarithmic: bool,
}

impl Heatmap {
    pub fn axis(&self, width: BinWidth) -> LatencyAxis {
        self.scaled_axis(width, 0, true)
    }
    pub(super) fn scaled_axis(
        &self,
        width: BinWidth,
        scale: usize,
        include_period: bool,
    ) -> LatencyAxis {
        if self.has_intervals() {
            let step = width.micros() as f64;
            let period = self.current.period as f64 / 1000.;
            let mut min = if include_period {
                (period * 0.3 / step).floor() * step
            } else {
                f64::INFINITY
            };
            let mut max = if include_period {
                (period * 1.1 / step).ceil() * step
            } else {
                0.
            };
            for c in self.columns.iter().filter(|c| !c.is_gap()) {
                if let Some(b) = c.buckets()
                    && let (Some(first), Some(last)) = (b.first(), b.last())
                {
                    let ns = width.micros() * 1000;
                    min = min.min((first.0 / ns) as f64 * step);
                    max = max.max((last.0 / ns + 1) as f64 * step);
                }
            }
            if !min.is_finite() {
                min = 0.;
            }
            max = max.max(min + step);
            let logarithmic = scale == 2 || scale == 0 && max > 6. * min.max(step);
            if logarithmic {
                min = min.max(step / 2.);
            }
            return LatencyAxis {
                width: Some(width),
                min,
                max,
                logarithmic,
            };
        }
        let (lo, hi) = self.range();
        let min = histogram::micros(lo as f64);
        let max = histogram::micros(hi as f64);
        LatencyAxis {
            width: None,
            min,
            max,
            logarithmic: scale == 2 || scale == 0 && max > 6. * min,
        }
    }
}

impl LatencyAxis {
    /// Fraction down from the top of the plot.
    pub fn position(&self, us: f64) -> f64 {
        if self.logarithmic {
            (self.max / us.max(self.min)).ln() / (self.max / self.min).ln()
        } else {
            (self.max - us) / (self.max - self.min)
        }
    }

    pub fn edge(&self, bin: usize) -> f64 {
        self.position(self.micros(bin).max(self.min)).clamp(0., 1.)
    }

    fn micros(&self, bin: usize) -> f64 {
        self.width.map_or_else(
            || histogram::micros(bin as f64),
            |w| bin as f64 * w.micros() as f64,
        )
    }

    pub(super) fn label(&self, bin: usize) -> String {
        histogram::label(self.micros(bin))
    }

    /// A terminal row can contain several adjacent bins.
    pub fn band(&self, low: usize, high: usize) -> String {
        format!(
            "{}–{} µs",
            self.label(low),
            self.label(high.saturating_add(1))
        )
    }

    pub(super) fn bin_at(&self, pos: f64) -> usize {
        let us = if self.logarithmic {
            self.max * (self.min / self.max).powf(pos)
        } else {
            self.max - pos * (self.max - self.min)
        };
        self.width.map_or_else(
            || histogram::coordinate((us * 1000.) as u64) as usize,
            |w| (us / w.micros() as f64) as usize,
        )
    }

    pub fn ticks(&self, capacity: usize) -> Vec<(f64, String)> {
        let limit = capacity.max(1) as f64;
        let mut ticks = Vec::new();
        if self.logarithmic {
            let decades = (self.max / self.min).log10();
            let stride = (decades / limit).ceil() as usize;
            let factors: &[f64] = if limit >= 10. * decades {
                &[1., 1.25, 1.6, 2., 2.5, 3.2, 4., 5., 6.3, 8.]
            } else if limit >= 6. * decades {
                &[1., 1.5, 2., 3., 5., 7.]
            } else if limit >= 4. * decades {
                &[1., 2., 5.]
            } else if limit >= 2. * decades {
                &[1., 3.]
            } else {
                &[1.]
            };
            for e in
                (self.min.log10().floor() as i32..=self.max.log10().ceil() as i32).step_by(stride)
            {
                for factor in factors {
                    let us = 10f64.powi(e) * factor;
                    if (self.min..=self.max).contains(&us) {
                        ticks.push((self.position(us), histogram::label(us)));
                    }
                }
            }
        } else {
            let raw = (self.max - self.min) / limit;
            let base = 10f64.powf(raw.log10().floor());
            let step = [1., 2., 2.5, 5., 10.]
                .into_iter()
                .map(|n| n * base)
                .find(|n| *n >= raw)
                .unwrap_or(raw);
            for i in (self.min / step).ceil() as usize..=(self.max / step).floor() as usize {
                let us = i as f64 * step;
                ticks.push((self.position(us), histogram::label(us)));
            }
        }
        ticks
    }
}

/// Log-count scale starting at half a frame to keep singletons visible.
pub struct CountAxis(f64);
impl CountAxis {
    pub fn new(max: u64) -> Self {
        Self((2. * max.max(10) as f64).log10())
    }
    pub fn fraction(&self, n: u64) -> f64 {
        (2. * n as f64).log10().clamp(0., self.0) / self.0
    }
    pub fn ticks(&self) -> impl Iterator<Item = u64> {
        (0..=19)
            .map(|e| 10u64.pow(e))
            .take_while(|&n| (2. * n as f64).log10() <= self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ticks_fit_each_display_and_mark_round_elapsed_times() {
        for capacity in 1..=100 {
            let step = history_tick_seconds(capacity);
            assert_eq!(60 % step, 0);
            assert!(60 / step <= capacity);
        }
        let mut axis = LatencyAxis {
            width: None,
            min: 600.,
            max: 2200.,
            logarithmic: false,
        };
        let ticks = axis.ticks(8);
        assert_eq!(ticks[2], (0.75, "1000".into()));
        assert_eq!(axis.position(2000.), 0.125);
        axis.logarithmic = true;
        axis.max = 4900.;
        assert!(axis.ticks(10).len() >= 8);
        axis.max = 100_000.;
        let ticks = axis.ticks(10);
        assert!(ticks.iter().any(|(_, s)| s == "1000"));
        assert!(ticks.windows(2).all(|w| w[0].0 > w[1].0));
        assert!((axis.position(1000.) - axis.position(10_000.) * 2.).abs() < 1e-10);
    }
}
