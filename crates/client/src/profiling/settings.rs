//! Display preferences shared by the desktop, browser and terminal sidebars.
use super::{Inspection, LatencyWindow, LineSetting, Monitor, ProfileView, TraceKind};

const THRESHOLDS: [Option<u64>; 7] = [
    None,
    Some(0),
    Some(500_000),
    Some(750_000),
    Some(1_000_000),
    Some(1_500_000),
    Some(2_000_000),
];
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ProfileSetting {
    Heat(super::HeatSetting),
    Window,
    RangeView,
    Capture,
    Compare,
    Async,
    Trace,
    Source,
    Period,
    Line(usize, LineSetting),
    AddTrace,
    RemoveTrace(usize),
}

impl Inspection {
    pub fn settings(&self) -> Vec<ProfileSetting> {
        use LineSetting::{Color, Measurement, Width};
        use ProfileSetting::*;
        match self.view {
            ProfileView::Overview => [Window, Period, Capture, Compare]
                .into_iter()
                .chain(self.selection.is_some().then_some(RangeView))
                .chain(self.heat.settings().into_iter().map(Heat))
                .collect(),
            ProfileView::Histogram => vec![Window, Async],
            ProfileView::Scheduling => vec![Async],
            ProfileView::Trace => vec![Trace, Source, RangeView],
            ProfileView::Controller => vec![Source, RangeView],
            ProfileView::Percentiles => {
                let mut fields = vec![AddTrace, Period];
                for i in 0..self.lines.len() {
                    fields.extend([
                        Line(i, Measurement),
                        Line(i, LineSetting::Window),
                        Line(i, Color),
                        Line(i, Width),
                        RemoveTrace(i),
                    ]);
                }
                fields
            }
        }
    }
}

impl ProfileSetting {
    pub const SECTIONS: [&'static str; 3] = ["Display", "Heatmap traces", "Percentile overlays"];
    pub fn section(self) -> &'static str {
        use super::HeatSetting::*;
        match self {
            Self::Heat(AddTrace | Measurement(_) | Bins(_) | RemoveTrace(_)) => "Heatmap traces",
            Self::Heat(Add | Remove(_) | Statistic(_) | Window(_) | Color(_) | Width(_)) => {
                "Percentile overlays"
            }
            _ => "Display",
        }
    }
    pub fn removes_line(self) -> bool {
        matches!(
            self,
            Self::RemoveTrace(_)
                | Self::Heat(super::HeatSetting::Remove(_) | super::HeatSetting::RemoveTrace(_))
        )
    }
    pub fn adds_line(self) -> bool {
        matches!(
            self,
            Self::AddTrace | Self::Heat(super::HeatSetting::Add | super::HeatSetting::AddTrace)
        )
    }
    pub fn checkbox(self) -> bool {
        matches!(
            self,
            Self::Compare
                | Self::Period
                | Self::Async
                | Self::Heat(
                    super::HeatSetting::Rate
                        | super::HeatSetting::Side
                        | super::HeatSetting::Events
                        | super::HeatSetting::HidePercentiles
                )
        )
    }
    pub fn label(self) -> String {
        match self {
            Self::Heat(setting) => return setting.label(),
            Self::Capture => "Capture above",
            Self::Compare => "Compare with median frame",
            Self::Window => "WFS statistics",
            Self::RangeView => "Range view",
            Self::Async => "Previous async activations",
            Self::Trace => "Trace type",
            Self::Source => "Source",
            Self::Period => "Show WFS period",
            Self::AddTrace => "Add trace",
            Self::RemoveTrace(i) => return format!("Remove line {}", i + 1),
            Self::Line(i, setting) => {
                let field = match setting {
                    LineSetting::Measurement => "trace",
                    LineSetting::Window => "window",
                    LineSetting::Color => "color",
                    LineSetting::Width => "width",
                };
                return format!("Line {} {field}", i + 1);
            }
        }
        .into()
    }

    pub fn choices(
        self,
        display: &Inspection,
        window: LatencyWindow,
        monitor: &Monitor,
        profile: Option<&super::Profile>,
    ) -> (usize, Vec<String>) {
        fn options<T: Eq + Copy>(
            items: &[T],
            current: T,
            label: impl Fn(T) -> String,
        ) -> (usize, Vec<String>) {
            (
                items.iter().position(|&x| x == current).unwrap_or_default(),
                items.iter().copied().map(label).collect(),
            )
        }
        match self {
            Self::Heat(setting) => setting.choices(&display.heat, monitor, profile),
            Self::Capture => options(&THRESHOLDS, display.trigger.threshold, |n| match n {
                None => "Off".into(),
                Some(0) => "WFS period".into(),
                Some(ns) => format!("{} µs", ns / 1000),
            }),
            Self::Compare => (display.compare as usize, vec!["Off".into(), "On".into()]),
            Self::Window => options(&LatencyWindow::ALL, window, |w| w.label().into()),
            Self::RangeView => (
                display.show_breakdown as usize,
                vec!["Summary".into(), "Breakdown".into()],
            ),
            Self::Trace => options(
                TraceKind::available(profile.map(|p| p.mode).unwrap_or_default()),
                display.trace,
                |k| k.label().into(),
            ),
            Self::AddTrace => {
                let mut choices = super::percentiles::Lines::measurements(monitor, profile);
                choices.insert(0, "Select trace…".into());
                (0, choices)
            }
            Self::RemoveTrace(_) => (0, Vec::new()),
            Self::Line(i, setting) => display.lines.choices(i, setting, monitor, profile),
            Self::Source => {
                let names: Vec<_> = monitor
                    .traces(display.trace)
                    .map(|p| {
                        let row = &p.rows[0];
                        if display.trace == TraceKind::Cycle {
                            row.label()
                        } else {
                            row.source_name()
                        }
                    })
                    .collect();
                (display.source.min(names.len().saturating_sub(1)), names)
            }
            Self::Period | Self::Async => (
                (if self == Self::Period {
                    !display.hide_period
                } else {
                    display.show_async
                }) as usize,
                vec!["Off".into(), "On".into()],
            ),
        }
    }

    pub fn apply(
        self,
        index: usize,
        name: &str,
        display: &mut Inspection,
        window: &mut LatencyWindow,
    ) {
        if matches!(self, Self::Source | Self::Trace) && display.selection.is_some() {
            display.live();
        }
        match self {
            Self::Heat(setting) => {
                setting.apply(&mut display.heat, index, name);
                if matches!(setting, super::HeatSetting::History) {
                    display.heat_range = None;
                }
            }
            Self::Capture => display.trigger.arm(THRESHOLDS[index]),
            Self::Compare => display.compare = index != 0,
            Self::Window => *window = LatencyWindow::ALL[index],
            Self::RangeView => display.show_breakdown = index != 0,
            Self::Async => {
                display.show_async = index != 0;
                display.offset = 0;
            }
            Self::Trace => {
                display.trace = TraceKind::ALL[index];
                display.source = 0;
            }
            Self::Source => display.source = index,
            Self::AddTrace => {
                if index != 0 {
                    display.lines.add(name);
                }
            }
            Self::RemoveTrace(i) => display.lines.remove(i),
            Self::Line(i, setting) => display.lines.apply(i, setting, index, name),
            Self::Period => display.hide_period = index == 0,
        }
    }
}

/// Only operator display choices belong to a saved workspace. Never reconnect
/// a subscription, arm a trigger or restore an acquisition from disk.
pub type ProfilePreferences = std::collections::BTreeMap<ProfileView, SavedProfile>;
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SavedProfile {
    window: LatencyWindow,
    trace: TraceKind,
    show_async: bool,
    breakdown: bool,
    hide_period: bool,
    compare: bool,
    heat: Option<super::HeatOptions>,
    palette: String,
    lines: Option<super::percentiles::Lines>,
}
impl Inspection {
    pub fn save_display(&self, window: LatencyWindow) -> SavedProfile {
        SavedProfile {
            window,
            trace: self.trace,
            show_async: self.show_async,
            breakdown: self.show_breakdown,
            hide_period: self.hide_period,
            compare: self.compare,
            heat: (self.view == ProfileView::Overview).then(|| self.heat.clone()),
            palette: self.heat.palette.id().to_owned(),
            lines: (self.view == ProfileView::Percentiles).then(|| self.lines.clone()),
        }
    }
    pub fn restore_display(&mut self, saved: &SavedProfile) -> LatencyWindow {
        self.trace = saved.trace;
        self.show_async = saved.show_async;
        self.show_breakdown = saved.breakdown;
        self.hide_period = saved.hide_period;
        self.compare = saved.compare;
        if let Some(h) = &saved.heat {
            self.heat.restore(h, &saved.palette);
        }
        if let Some(lines) = &saved.lines
            && lines.valid()
        {
            self.lines = lines.clone();
        }
        saved.window
    }
}
