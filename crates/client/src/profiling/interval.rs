//! Producer windows carry full-resolution HDR statistics alongside the plot bins.
use super::{Distribution, FrameSummary, Profile, Timing};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum LatencyWindow {
    #[default]
    SinceReset,
    TenSeconds,
    SixtySeconds,
}

impl LatencyWindow {
    pub const ALL: [Self; 3] = [Self::SinceReset, Self::TenSeconds, Self::SixtySeconds];

    pub fn label(self) -> &'static str {
        match self {
            Self::SinceReset => "Since reset",
            Self::TenSeconds => "10 s",
            Self::SixtySeconds => "60 s",
        }
    }

    pub fn next_window(self) -> Self {
        match self {
            Self::SinceReset => Self::TenSeconds,
            Self::TenSeconds => Self::SixtySeconds,
            Self::SixtySeconds => Self::SinceReset,
        }
    }
}

/// Calculated once on receipt, shared across renders and retained by Freeze.
#[derive(Clone, Debug, Default)]
pub struct LatencyWindows {
    recent: Option<[Arc<Profile>; 2]>,
}

impl LatencyWindows {
    pub fn available(&self) -> bool {
        self.recent.is_some()
    }

    pub fn select<'a>(&'a self, profile: &'a Profile, window: LatencyWindow) -> &'a Profile {
        match (&self.recent, window) {
            (Some(recent), LatencyWindow::TenSeconds) => &recent[0],
            (Some(recent), LatencyWindow::SixtySeconds) => &recent[1],
            _ => profile,
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct LatencyInterval {
    pub duration_ns: u64,
    pub late: u64,
    pub missing: u64,
    pub elapsed: Distribution,
    pub bins: Vec<u64>,
}

impl FrameSummary {
    pub fn valid_windows(&self, row: &Timing) -> bool {
        let Some(windows) = &self.windows else {
            return true;
        };
        if !self.cumulative || windows[0].duration_ns > windows[1].duration_ns {
            return false;
        }
        let (mut bins, mut late, mut missing, mut outer) =
            (&row.elapsed_bins, self.late, self.missing, row.elapsed);
        for (w, limit) in windows.iter().zip([10_000_000_000, 60_000_000_000]).rev() {
            let d = w.elapsed;
            if w.duration_ns > limit
                || d.p50 > d.p99
                || d.p99 > d.p999
                || d.p999 > d.max
                || (d.n == 0 && d.max != 0)
                || d.max > outer.max
                || d.n > outer.n
                || d.overflow > outer.overflow
                || w.late > late
                || w.missing > missing
                || d.n.checked_add(d.overflow).is_none_or(|n| w.late > n)
                || (d.n != 0 && w.bins.is_empty())
                || !super::histogram::valid_total(&w.bins, d.n)
                || w.bins.len() > bins.len()
                || w.bins.iter().zip(bins).any(|(n, m)| n > m)
            {
                return false;
            }
            (bins, late, missing, outer) = (&w.bins, w.late, w.missing, d);
        }
        true
    }
}

impl LatencyWindows {
    pub(crate) fn from_profile(profile: &Profile) -> Self {
        let mut sources = profile
            .rows
            .iter()
            .filter_map(|r| r.frame.as_ref())
            .filter(|f| f.cumulative)
            .peekable();
        // Do not present a cumulative-only source as a rolling distribution.
        if sources.peek().is_none() || sources.any(|f| f.windows.is_none()) {
            return Self::default();
        }
        let recent = std::array::from_fn(|index| {
            let mut view = profile.clone();
            for row in &mut view.rows {
                let Some(frame) = &mut row.frame else {
                    continue;
                };
                let Some(windows) = frame.windows.take() else {
                    continue;
                };
                let window = &windows[index];
                frame.received = window.elapsed.n + window.elapsed.overflow;
                frame.late = window.late;
                frame.missing = window.missing;
                row.elapsed = window.elapsed;
                row.elapsed_bins.clone_from(&window.bins);
                row.display_name = Some(format!(
                    "WFS to command · {:.1} s",
                    window.duration_ns as f64 / 1e9
                ));
            }
            Arc::new(view)
        });
        Self {
            recent: Some(recent),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profiling::{Role, elapsed_counts};

    #[test]
    fn first_snapshot_contains_exact_rolling_percentiles_and_legacy_is_cumulative_only() {
        let summary = |n, p99| Distribution {
            n,
            p50: 999_935,
            p99,
            p999: 1_040_383,
            max: 1_040_471,
            overflow: 0,
        };
        let interval = |duration_ns, n, p99| LatencyInterval {
            duration_ns,
            elapsed: summary(n, p99),
            bins: elapsed_counts(std::iter::repeat_n(p99, n as usize)),
            ..Default::default()
        };
        let mut profile = Profile {
            rows: vec![Timing {
                name: "WFS to command".into(),
                role: Role::Frame,
                group: "Latency · wfs · 12".into(),
                node_id: Some(7),
                signal: 100,
                start: 100,
                end: 1_000_100,
                period: 2_000_000,
                cycle: 3000,
                nodes: Default::default(),
                display_name: None,
                gpu: None,
                xruns: 0,
                status: String::new(),
                elapsed: summary(3000, 1_038_335),
                elapsed_bins: elapsed_counts(std::iter::repeat_n(1_000_000, 3000)),
                frame: Some(FrameSummary {
                    generation: 1,
                    received: 3000,
                    cumulative: true,
                    ..Default::default()
                }),
                wait: Default::default(),
            }],
            ..Default::default()
        };
        let decode = |p: &Profile| Profile::decode(&serde_json::to_vec(p).unwrap());
        assert!(!LatencyWindows::from_profile(&decode(&profile).unwrap()).available());
        profile.rows[0].frame.as_mut().unwrap().windows = Some(Box::new([
            interval(10_000_000_000, 100, 1_000_447),
            interval(60_000_000_000, 600, 1_027_071),
        ]));
        let mut profile = decode(&profile).unwrap();
        let windows = LatencyWindows::from_profile(&profile);
        assert!(windows.available());
        for (scope, expected) in LatencyWindow::ALL
            .into_iter()
            .zip(["1038.335", "1000.447", "1027.071"])
        {
            let view = windows.select(&profile, scope);
            assert!(view.histogram_lines().join(" ").contains(expected));
            assert!(view.rows[0].frame_stats().contains(expected));
            let mut harness = egui_kittest::Harness::builder()
                .with_size(egui::vec2(1000., 500.))
                .build_ui(|ui| view.show_histogram(ui, scope, true));
            harness.run_steps(2);
        }
        profile.rows[0]
            .frame
            .as_mut()
            .unwrap()
            .windows
            .as_mut()
            .unwrap()[0]
            .bins
            .clear();
        assert!(decode(&profile).is_err());
    }
}
