//! Basic statistics of finite raw samples. All quantities remain in source units.

use std::{
    collections::VecDeque,
    sync::{Arc, Weak},
};

use serde::{Deserialize, Serialize};

use super::{QueryRegion, ScalarFrame};

/// A mathematical readout computed from finite raw image samples.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RegionStatistic {
    FiniteSampleCount,
    Minimum,
    Maximum,
    Mean,
    /// Population standard deviation: √(Σ(x − mean)² / n).
    StandardDeviation,
    Sum,
    /// Root mean square: √(Σx² / n).
    RootMeanSquare,
}

impl RegionStatistic {
    pub(super) fn meter(self) -> Option<crate::view_panel::meters::Channel> {
        match self {
            Self::RootMeanSquare => Some(crate::view_panel::meters::Channel::Rms),
            Self::StandardDeviation => Some(crate::view_panel::meters::Channel::Deviation),
            _ => None,
        }
    }

    pub const ALL: [Self; 7] = [
        Self::FiniteSampleCount,
        Self::Minimum,
        Self::Maximum,
        Self::Mean,
        Self::StandardDeviation,
        Self::Sum,
        Self::RootMeanSquare,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::FiniteSampleCount => "Finite samples",
            Self::Minimum => "Minimum",
            Self::Maximum => "Maximum",
            Self::Mean => "Mean",
            Self::StandardDeviation => "Std deviation",
            Self::Sum => "Sum",
            Self::RootMeanSquare => "RMS",
        }
    }

    pub(super) fn description(self) -> &'static str {
        match self {
            Self::FiniteSampleCount => {
                "Number of finite raw samples; NaN and infinity are excluded."
            }
            Self::StandardDeviation => {
                "Population standard deviation of finite raw samples (divisor n)."
            }
            Self::RootMeanSquare => "Root mean square of finite raw samples, in source units.",
            _ => {
                "Computed from finite raw samples in source units; display levels and scale have no effect."
            }
        }
    }
}

/// Raw sample domain used for image measurements.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MeasurementScope {
    #[default]
    WholeImage,
    QueryRegion,
}

impl MeasurementScope {
    pub(super) const ALL: [Self; 2] = [Self::WholeImage, Self::QueryRegion];

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::WholeImage => super::WHOLE_IMAGE_LABEL,
            Self::QueryRegion => "Query region",
        }
    }
}

/// Ordered, distinct selection of at most seven mathematical readouts.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Measurements {
    pub scope: MeasurementScope,
    pub selected: Vec<RegionStatistic>,
}

impl Measurements {
    pub(super) fn normalize(&mut self) {
        let mut selected = Vec::with_capacity(RegionStatistic::ALL.len());
        for statistic in self.selected.iter().copied() {
            if !selected.contains(&statistic) {
                selected.push(statistic);
            }
        }
        self.selected = selected;
    }

    pub(super) fn legacy_query_statistics() -> Self {
        Self {
            scope: MeasurementScope::QueryRegion,
            selected: vec![
                RegionStatistic::FiniteSampleCount,
                RegionStatistic::Minimum,
                RegionStatistic::Maximum,
                RegionStatistic::Mean,
                RegionStatistic::StandardDeviation,
            ],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct RegionStatistics {
    pub count: u64,
    pub minimum: f64,
    pub maximum: f64,
    pub mean: f64,
    pub standard_deviation: f64,
    pub sum: f64,
    pub root_mean_square: f64,
}

impl RegionStatistics {
    pub(super) fn readout(self, statistic: RegionStatistic) -> String {
        if statistic == RegionStatistic::FiniteSampleCount {
            return self.count.to_string();
        }
        let value = match statistic {
            RegionStatistic::FiniteSampleCount => unreachable!(),
            RegionStatistic::Minimum => self.minimum,
            RegionStatistic::Maximum => self.maximum,
            RegionStatistic::Mean => self.mean,
            RegionStatistic::StandardDeviation => self.standard_deviation,
            RegionStatistic::Sum => self.sum,
            RegionStatistic::RootMeanSquare => self.root_mean_square,
        };
        if value.is_finite() {
            format!("{value:.4e}")
        } else {
            "—".into()
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct StatisticsKey {
    source: Option<crate::client::NodeIdentity>,
    revision: u64,
    dimensions: [u32; 2],
    format: String,
    region: QueryRegion,
    selected: u8,
}

#[derive(Clone)]
struct SharedStatistics {
    sample: Weak<crate::client::SampleBytes>,
    plane: Option<usize>,
    key: StatisticsKey,
    statistics: Option<RegionStatistics>,
}

fn shared_statistics(
    context: &egui::Context,
    sample: &Arc<crate::client::SampleBytes>,
    plane: Option<usize>,
    key: &StatisticsKey,
    compute: impl FnOnce() -> Result<Option<RegionStatistics>, String>,
) -> Result<Option<RegionStatistics>, String> {
    // Keep only results and weak identities. The cache never leases frame bytes.
    const CAPACITY: usize = 64;
    let id = egui::Id::unique("whole-image-statistics");
    let sample = Arc::downgrade(sample);
    let cached = context.data_mut(|data| {
        let entries = data.get_temp_mut_or_default::<VecDeque<SharedStatistics>>(id);
        entries.retain(|entry| entry.sample.strong_count() != 0);
        entries
            .iter()
            .find(|entry| entry.sample.ptr_eq(&sample) && entry.plane == plane && entry.key == *key)
            .map(|entry| entry.statistics)
    });
    if let Some(statistics) = cached {
        return Ok(statistics);
    }
    let statistics = compute()?;
    context.data_mut(|data| {
        let entries = data.get_temp_mut_or_default::<VecDeque<SharedStatistics>>(id);
        if entries.len() == CAPACITY {
            entries.pop_front();
        }
        entries.push_back(SharedStatistics {
            sample,
            plane,
            key: key.clone(),
            statistics,
        });
    });
    Ok(statistics)
}

/// One entry per scope, keyed by the selected set independently of display order.
#[derive(Default)]
pub(super) struct StatisticsCache {
    entry: Option<(StatisticsKey, Option<RegionStatistics>)>,
}

impl StatisticsCache {
    pub(super) fn clear(&mut self) {
        self.entry = None;
    }

    pub(super) fn get(
        &mut self,
        frame: &dyn ScalarFrame,
        region: QueryRegion,
        selected: &[RegionStatistic],
        shared: Option<&egui::Context>,
    ) -> Result<Option<RegionStatistics>, String> {
        if selected.is_empty() {
            return Ok(None);
        }
        let key = StatisticsKey {
            source: frame.node_identity(),
            revision: frame.sample_revision(),
            dimensions: [frame.columns(), frame.rows()],
            format: frame.format_label(),
            region,
            selected: selected
                .iter()
                .fold(0, |mask, statistic| mask | (1 << *statistic as u8)),
        };
        if let Some((previous, statistics)) = &self.entry
            && *previous == key
        {
            return Ok(*statistics);
        }
        let compute = || region_statistics(frame, region, selected);
        let statistics = match (shared, frame.shared_sample()) {
            (Some(context), Some((sample, plane))) => {
                shared_statistics(context, sample, plane, &key, compute)?
            }
            _ => compute()?,
        };
        self.entry = Some((key, statistics));
        Ok(statistics)
    }
}

/// Neumaier compensated addition preserves small cancellation residuals.
#[derive(Default)]
struct Sum {
    total: f64,
    correction: f64,
}

impl Sum {
    fn add(&mut self, value: f64) {
        let next = self.total + value;
        self.correction += if self.total.abs() >= value.abs() {
            (self.total - next) + value
        } else {
            (value - next) + self.total
        };
        self.total = next;
    }

    fn value(&self) -> f64 {
        self.total + self.correction
    }
}

/// Iterate finite samples in a region already checked against the frame dimensions.
pub(super) fn finite_region_values(
    frame: &dyn ScalarFrame,
    region: QueryRegion,
) -> impl Iterator<Item = f64> {
    let columns = frame.columns() as usize;
    (region.min_y..region.max_y).flat_map(move |y| {
        let row = y as usize * columns;
        (row + region.min_x as usize..row + region.max_x as usize)
            .map(|index| frame.value(index))
            .filter(|value| value.is_finite())
    })
}

pub(super) fn region_statistics(
    frame: &dyn ScalarFrame,
    region: QueryRegion,
    selected: &[RegionStatistic],
) -> Result<Option<RegionStatistics>, String> {
    if selected.is_empty() {
        return Ok(None);
    }
    frame.validate()?;
    let Some(region) = region
        .within(frame.columns(), frame.rows())
        .filter(|r| r.is_valid())
    else {
        return Ok(None);
    };
    let visit = |f: &mut dyn FnMut(f64)| finite_region_values(frame, region).for_each(f);
    use RegionStatistic as Stat;

    let mean = selected.contains(&Stat::Mean);
    let sum = selected.contains(&Stat::Sum);
    let rms = selected.contains(&Stat::RootMeanSquare);
    let deviation = selected.contains(&Stat::StandardDeviation);
    let need_minimum = mean || selected.contains(&Stat::Minimum);
    let need_maximum = mean || selected.contains(&Stat::Maximum);
    let need_deltas = mean || deviation;
    let need_sum = mean || sum;
    let need_scale = need_deltas || need_sum || rms;
    let mut count = 0;
    let mut minimum = f64::INFINITY;
    let mut maximum = f64::NEG_INFINITY;
    let mut scale = 0.0_f64;
    let mut origin = 0.0;
    visit(&mut |value| {
        if need_deltas && count == 0 {
            origin = value;
        }
        count += 1;
        if need_minimum {
            minimum = minimum.min(value);
        }
        if need_maximum {
            maximum = maximum.max(value);
        }
        if need_scale {
            scale = scale.max(value.abs());
        }
    });
    let mut statistics = RegionStatistics {
        count,
        minimum: if count > 0 && selected.contains(&Stat::Minimum) {
            minimum
        } else {
            f64::NAN
        },
        maximum: if count > 0 && selected.contains(&Stat::Maximum) {
            maximum
        } else {
            f64::NAN
        },
        mean: f64::NAN,
        standard_deviation: f64::NAN,
        sum: f64::NAN,
        root_mean_square: f64::NAN,
    };
    if count == 0 || !need_scale {
        return Ok(Some(statistics));
    }
    if scale == 0.0 {
        if mean {
            statistics.mean = 0.0;
        }
        if deviation {
            statistics.standard_deviation = 0.0;
        }
        if sum {
            statistics.sum = 0.0;
        }
        if rms {
            statistics.root_mean_square = 0.0;
        }
        return Ok(Some(statistics));
    }
    // Taking the difference before scaling preserves small variance at large offsets.
    // Normalize first only when the finite endpoints' difference overflows.
    let delta = |value: f64| {
        let difference = value - origin;
        if difference.is_finite() {
            difference / scale
        } else {
            value / scale - origin / scale
        }
    };
    let mut deltas = Sum::default();
    let mut values = Sum::default();
    let mut squares = Sum::default();
    let mut raw_sum = Some(Sum::default());
    let mut normalization_loss = false;
    visit(&mut |value| {
        if need_deltas {
            deltas.add(delta(value));
        }
        if rms || need_sum {
            let normalized = value / scale;
            if rms {
                squares.add(normalized.powi(2));
            }
            if need_sum {
                values.add(normalized);
                // Unscaled compensation retains residuals that normalization would
                // quantize or erase. Stop trusting it after intermediate overflow.
                if let Some(sum) = &mut raw_sum {
                    sum.add(value);
                    if !sum.total.is_finite() || !sum.correction.is_finite() {
                        raw_sum = None;
                    }
                }
                normalization_loss |= value != 0.0 && normalized.abs() < f64::MIN_POSITIVE;
            }
        }
    });
    let mean_delta = if need_deltas {
        deltas.value() / count as f64
    } else {
        0.0
    };
    if need_sum {
        // If normalization lost a tiny contribution, cancellation could
        // expose it as the entire result. Do not use the scaled fallback.
        let total = raw_sum.as_ref().map_or_else(
            || {
                if normalization_loss {
                    f64::NAN
                } else {
                    values.value() * scale
                }
            },
            Sum::value,
        );
        if sum {
            statistics.sum = total;
        }
        if mean {
            statistics.mean = if (maximum - minimum).is_finite()
                && maximum - minimum <= scale
                && (mean_delta * scale).is_finite()
            {
                origin + mean_delta * scale
            } else if let Some(raw_sum) = &raw_sum {
                if total.is_finite() {
                    total / count as f64
                } else {
                    // A sum outside f64 can still have a representable mean.
                    raw_sum.total / count as f64 + raw_sum.correction / count as f64
                }
            } else if !normalization_loss {
                (values.value() / count as f64) * scale
            } else {
                f64::NAN
            };
        }
    }
    // Both population deviation and RMS are bounded by max |x|. Limit only
    // normalized roundoff so a representable result at f64::MAX stays finite.
    let root_mean_square =
        |squares: Sum| (squares.value().max(0.0) / count as f64).sqrt().min(1.0) * scale;
    if rms {
        statistics.root_mean_square = root_mean_square(squares);
    }
    if deviation {
        let mut variance = Sum::default();
        visit(&mut |value| variance.add((delta(value) - mean_delta).powi(2)));
        statistics.standard_deviation = root_mean_square(variance);
    }
    Ok(Some(statistics))
}
