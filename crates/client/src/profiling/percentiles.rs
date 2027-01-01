//! Latency tails from disjoint WFS HDR intervals or recorded trace durations.
use super::{Heatmap, Monitor};
use egui::{Color32, Ui};
use egui_plot::{GridMark, HLine, HoverPosition, Line, Plot};
use hdrhistogram::Histogram;

pub(super) const COLORS: [(&str, Color32); 12] = [
    ("Orange", Color32::from_rgb(235, 146, 54)),
    ("Blue", Color32::from_rgb(68, 154, 228)),
    ("Mint", Color32::from_rgb(45, 197, 157)),
    ("Violet", Color32::from_rgb(190, 139, 252)),
    ("Rose", Color32::from_rgb(249, 111, 139)),
    ("Cyan", Color32::from_rgb(105, 196, 219)),
    ("Yellow", Color32::from_rgb(232, 208, 94)),
    ("Lilac", Color32::from_rgb(232, 163, 218)),
    ("Lime", Color32::from_rgb(158, 207, 88)),
    ("Coral", Color32::from_rgb(242, 134, 107)),
    ("Indigo", Color32::from_rgb(133, 144, 250)),
    ("Silver", Color32::from_rgb(169, 182, 195)),
];
pub(super) const WIDTHS: [(&str, f32); 3] = [("Thin", 1.8), ("Medium", 2.5), ("Thick", 3.5)];
const WINDOWS: [&str; 3] = ["10 s", "60 s", "Off"];

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum LineSetting {
    Measurement,
    Window,
    Color,
    Width,
}

#[derive(Default, Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
struct LineOptions {
    trace: Option<String>,
    window: usize,
    color: usize,
    width: usize,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub(super) struct Lines(Vec<LineOptions>);
impl Default for Lines {
    fn default() -> Self {
        Self(vec![
            LineOptions::default(),
            LineOptions {
                window: 1,
                color: 1,
                ..Default::default()
            },
        ])
    }
}
impl Lines {
    pub(super) fn valid(&self) -> bool {
        self.0
            .iter()
            .all(|l| l.window < WINDOWS.len() && l.color < COLORS.len() && l.width < WIDTHS.len())
    }
    pub(super) fn len(&self) -> usize {
        self.0.len()
    }
    pub(super) fn add(&mut self, name: &str) {
        let color = (0..COLORS.len())
            .find(|&c| self.0.iter().all(|l| l.color != c))
            .unwrap_or(self.len() % COLORS.len());
        self.0.push(LineOptions {
            trace: (name != "WFS to command").then(|| name.to_owned()),
            color,
            ..Default::default()
        });
    }
    pub(super) fn remove(&mut self, i: usize) {
        self.0.remove(i);
    }
    pub(super) fn measurements(monitor: &Monitor, profile: Option<&super::Profile>) -> Vec<String> {
        let mut names = vec!["WFS to command".to_owned()];
        if let Some(p) = profile {
            names.extend(monitor.trace_options(p).iter().map(|t| t.label.clone()));
        }
        names
    }

    pub(super) fn choices(
        &self,
        i: usize,
        field: LineSetting,
        monitor: &Monitor,
        profile: Option<&super::Profile>,
    ) -> (usize, Vec<String>) {
        let line = &self.0[i];
        match field {
            LineSetting::Measurement => {
                let mut names = Self::measurements(monitor, profile);
                let selected = line.trace.as_ref().map_or(0, |name| {
                    names.iter().position(|n| n == name).unwrap_or_else(|| {
                        names.push(name.clone());
                        names.len() - 1
                    })
                });
                (selected, names)
            }
            LineSetting::Window => (line.window, WINDOWS.map(str::to_owned).into()),
            LineSetting::Color => (
                line.color,
                COLORS.iter().map(|(n, _)| n.to_string()).collect(),
            ),
            LineSetting::Width => (
                line.width,
                WIDTHS.iter().map(|(n, _)| n.to_string()).collect(),
            ),
        }
    }
    pub(super) fn apply(&mut self, i: usize, field: LineSetting, index: usize, name: &str) {
        let line = &mut self.0[i];
        match field {
            LineSetting::Measurement => line.trace = (index != 0).then(|| name.to_owned()),
            LineSetting::Window => line.window = index,
            LineSetting::Color => line.color = index,
            LineSetting::Width => line.width = index,
        }
    }
}

#[derive(Clone, Debug)]
enum Measurement {
    Publication(u64),
    Receipt(u64),
    Scheduling,
    Stage,
    Replay,
    Algorithm(usize, usize),
}

#[derive(Clone, Debug)]
pub(super) struct Trace {
    pub(super) label: String,
    group: String,
    stage: String,
    measurement: Measurement,
    curves: std::sync::OnceLock<[PercentileCurve; 2]>,
}

impl Trace {
    pub(super) fn matches(&self, row: &super::Timing) -> bool {
        row.group == self.group
            && (matches!(self.measurement, Measurement::Scheduling) || row.name == self.stage)
    }
    pub(super) fn sample(&self, record: &super::TraceRecord) -> Option<(u64, u64)> {
        use super::TraceRecord::*;
        match (&self.measurement, record) {
            (Measurement::Publication(g), Frame(generation, e)) if generation == g => {
                Some((e.received, e.published - e.acquired))
            }
            (Measurement::Receipt(g), Frame(generation, e)) if generation == g => {
                Some((e.received, e.received - e.published))
            }
            (Measurement::Scheduling, Activation(_, _, [a, b])) => Some((*b, b - a)),
            (_, Stage(_, _, [a, b], gpu)) => {
                Some((*b, self.stage_duration(b - a, gpu.as_deref())?))
            }
            _ => None,
        }
    }

    fn stage_duration(&self, elapsed: u64, gpu: Option<&super::Replay>) -> Option<u64> {
        match self.measurement {
            Measurement::Stage => Some(elapsed),
            Measurement::Replay => Some(gpu?.ns),
            Measurement::Algorithm(first, limit) => {
                let span = gpu?
                    .algorithms
                    .iter()
                    .find(|a| a.first == first && a.limit == limit)?;
                Some(span.end - span.start)
            }
            _ => None,
        }
    }

    // Only use stages and activations accepted by the waterfall's correlation checks.
    pub(super) fn captured_duration(&self, row: &super::Timing) -> Option<u64> {
        if !self.matches(row) {
            return None;
        }
        match row.role {
            super::Role::Stage => self.stage_duration(row.end - row.start, row.gpu.as_ref()),
            super::Role::Follower if matches!(self.measurement, Measurement::Scheduling) => {
                Some(row.start - row.signal)
            }
            _ => None,
        }
    }

    // Build only the selected series, once per observer update. Match dictionary
    // entries once per batch. Never interpolate between published quantiles.
    fn curves(&self, monitor: &Monitor, now: u64) -> &[PercentileCurve; 2] {
        self.curves.get_or_init(|| {
            let mut histograms = [10, 60].map(|seconds| {
                (
                    seconds,
                    Histogram::<u64>::new_with_bounds(1, 10_000_000_000, 3).unwrap(),
                    false,
                )
            });
            for batch in &monitor.history.batches {
                let mut matches = [false; super::MAX_ROWS];
                for (slot, row) in matches.iter_mut().zip(&batch.rows) {
                    *slot = self.matches(row);
                }
                for (i, record) in &batch.records {
                    if !matches.get(*i).copied().unwrap_or(false) {
                        continue;
                    }
                    let Some((end, ns)) = self.sample(record) else {
                        continue;
                    };
                    for (seconds, hist, gaps) in &mut histograms {
                        if now.saturating_sub(end) < *seconds * 1_000_000_000
                            && hist.record(ns).is_err()
                        {
                            *gaps = true;
                        }
                    }
                }
            }
            histograms
                .map(|(seconds, hist, gaps)| PercentileCurve::from_histogram(hist, seconds, gaps))
        })
    }
}

pub struct PercentileLine<'a> {
    pub name: &'a str,
    pub color: Color32,
    pub width: f32,
    pub curve: Option<&'a PercentileCurve>,
}

impl Monitor {
    pub(super) fn trace_options(&self, p: &super::Profile) -> &[Trace] {
        self.trace_options.get_or_init(|| {
            use super::Role;
            let mut options = Vec::new();
            for r in p.ordered() {
                let mut add = |measurement: Measurement, title: String| {
                    let label = format!("{title} · {}", r.source_name());
                    if !options.iter().any(|t: &Trace| t.label == label) {
                        options.push(Trace {
                            label,
                            group: r.group.clone(),
                            stage: r.name.clone(),
                            measurement,
                            curves: Default::default(),
                        });
                    }
                };
                if let Some(f) = r.frame.as_ref().filter(|f| !f.cumulative) {
                    add(
                        Measurement::Publication(f.generation),
                        "Frame ready to WFS publication".into(),
                    );
                    add(
                        Measurement::Receipt(f.generation),
                        "WFS publication to command receipt".into(),
                    );
                } else if r.role == Role::Stage {
                    add(Measurement::Scheduling, "Scheduling delay".into());
                    let title = super::WaterfallSpan {
                        phase: None,
                        row: r,
                        wake: false,
                        parent: None,
                        gpu: None,
                        algorithm: None,
                    }
                    .name();
                    add(Measurement::Stage, title.clone());
                    if let Some(gpu) = &r.gpu {
                        add(Measurement::Replay, format!("GPU replay · {title}"));
                        for alg in &gpu.algorithms {
                            add(
                                Measurement::Algorithm(alg.first, alg.limit),
                                format!("GPU · {}", alg.name(r)),
                            );
                        }
                    }
                }
            }
            options
        })
    }

    pub fn percentile_lines<'a>(
        &'a self,
        p: &super::Profile,
        h: Option<&'a Heatmap>,
        inspection: &'a super::Inspection,
    ) -> Vec<PercentileLine<'a>> {
        let now = p
            .rows
            .iter()
            .filter(|r| matches!(r.role, super::Role::Frame | super::Role::Stage))
            .map(|r| r.end)
            .max()
            .unwrap_or_default();
        inspection
            .lines
            .0
            .iter()
            .filter(|l| l.window < 2)
            .map(|line| {
                let curves = if let Some(name) = &line.trace {
                    self.trace_options(p)
                        .iter()
                        .find(|t| &t.label == name)
                        .map(|t| t.curves(self, now))
                } else {
                    h.and_then(Heatmap::percentiles)
                };
                PercentileLine {
                    name: line.trace.as_deref().unwrap_or("WFS to command"),
                    color: COLORS[line.color].1,
                    width: WIDTHS[line.width].1,
                    curve: curves.map(|c| &c[line.window]),
                }
            })
            .collect()
    }
}

#[derive(Clone, Debug)]
pub struct PercentileCurve {
    pub seconds: u64,
    pub samples: u64,
    pub gaps: bool,
    /// x = -log10(1 - quantile), y = latency in µs.
    pub points: Vec<(f64, f64)>,
}

impl PercentileCurve {
    fn new(h: &Heatmap, seconds: u64) -> Self {
        let mut hist = Histogram::<u64>::new_with_bounds(1, 10_000_000_000, 3).unwrap();
        let mut gaps = false;
        let cutoff = h
            .columns
            .back()
            .map_or(0, |c| c.end.saturating_sub(seconds * 1_000_000_000));
        for col in h.columns.iter().filter(|c| c.end > cutoff) {
            if let Some(buckets) = col.buckets() {
                for &(ns, n) in buckets {
                    // Validated at the native and browser snapshot boundaries.
                    hist.record_n(ns, n).expect("validated HDR range");
                }
            } else {
                gaps = true;
            }
        }
        Self::from_histogram(hist, seconds, gaps)
    }
    fn from_histogram(hist: Histogram<u64>, seconds: u64, gaps: bool) -> Self {
        let samples = hist.len();
        // Stop where one frame remains in the tail. Never extrapolate p99.99
        // from a few hundred observations.
        let end = (samples.max(1) as f64).log10().min(4.);
        let x = (0..=(end * 64.).floor() as usize).map(|i| i as f64 / 64.);
        let points = if samples < 2 {
            Vec::new()
        } else {
            x.clone()
                .zip(hist.value_at_quantiles(x.map(quantile)))
                .map(|(x, ns)| (x, ns.min(10_000_000_000) as f64 / 1000.))
                .collect()
        };
        Self {
            seconds,
            samples,
            gaps,
            points,
        }
    }
    pub fn label(&self) -> String {
        format!(
            "{} s · n {}{}",
            self.seconds,
            self.samples,
            if self.gaps { " · gaps" } else { "" }
        )
    }
}

fn quantile(x: f64) -> f64 {
    1. - 10f64.powf(-x)
}

impl Heatmap {
    pub fn percentiles(&self) -> Option<&[PercentileCurve; 2]> {
        self.has_intervals().then(|| {
            self.curves
                .get_or_init(|| [10, 60].map(|s| PercentileCurve::new(self, s)))
        })
    }
}

impl Monitor {
    pub(crate) fn show_percentiles(
        &self,
        ui: &mut Ui,
        profile: &super::Profile,
        inspection: &super::Inspection,
    ) {
        let height = (ui.available_height() - 84.).max(170.);
        egui::ScrollArea::vertical().show(ui, |ui| {
            for i in 0..self.sources.len().max(1) {
                let h = self.sources.get(i);
                let lines = self.percentile_lines(profile, h, inspection);
                if lines.is_empty() {
                    ui.label("Add a trace or enable a window in Settings.");
                    return;
                }
                let period = h.map_or(0., |h| h.current.period as f64 / 1000.);
                let show_period = !inspection.hide_period && period > 0.;
                let wfs = lines.iter().all(|l| l.name == "WFS to command");
                if i > 0 && lines.iter().all(|l| l.name != "WFS to command") {
                    break;
                }
                if wfs && h.is_none() {
                    ui.label("Waiting for WFS latency intervals");
                    return;
                }
                if let Some(h) = h {
                    super::overview::field(
                        ui,
                        egui::RichText::new(h.current.source_name()).strong(),
                    );
                }
                if wfs && lines.iter().all(|l| l.curve.is_none()) {
                    ui.label("Percentile curves require HDR intervals from the WFS producer.");
                    continue;
                }
                let samples = lines
                    .iter()
                    .filter_map(|l| l.curve)
                    .map(|c| c.samples)
                    .max()
                    .unwrap_or_default();
                if wfs {
                    super::overview::field(ui, "WFS to command · µs · observed intervals");
                } else {
                    super::overview::field(ui, "Latency · µs · retained observations");
                }
                let columns = ((ui.available_width() / if wfs { 175. } else { 300. }) as usize)
                    .clamp(1, lines.len());
                for row in lines.chunks(columns) {
                    ui.columns(columns, |cols| {
                        for (col, l) in cols.iter_mut().zip(row) {
                            if !wfs {
                                super::overview::field(
                                    col,
                                    egui::RichText::new(l.name).color(l.color),
                                )
                                .on_hover_text(l.name);
                            }
                            let label = l
                                .curve
                                .map_or_else(|| "Waiting for trace".to_owned(), |c| c.label());
                            super::overview::field(
                                col,
                                egui::RichText::new(label).monospace().color(l.color),
                            );
                        }
                    });
                }
                if samples < 2 {
                    ui.label(if wfs {
                        "Waiting for timed frames"
                    } else {
                        "Waiting for traced samples. Enable detailed tracing."
                    });
                    continue;
                }
                let plot = Plot::new(
                    ui.scope_id()
                        .with((i, lines.iter().map(|l| l.name).collect::<Vec<_>>())),
                )
                .height(
                    (height
                        - (lines.len().div_ceil(columns) - 1) as f32 * if wfs { 22. } else { 44. })
                    .max(170.),
                )
                .y_axis_min_width(58.)
                .allow_scroll(false)
                .allow_zoom(false)
                .allow_drag(false)
                .include_x(0.)
                .include_x((samples as f64).log10().clamp(2., 4.))
                .x_grid_spacer(|_| {
                    [0., 0.5f64.log10().abs(), 1., 2., 3., 4.]
                        .into_iter()
                        .map(|value| GridMark {
                            value,
                            step_size: if value < 1. { 0.3 } else { 1. },
                        })
                        .collect()
                })
                .x_axis_formatter(|mark, _| {
                    format!("p{}", (quantile(mark.value) * 10000.).round() / 100.)
                })
                .label_formatter(|position| {
                    let point = match position {
                        HoverPosition::NearDataPoint { position, .. }
                        | HoverPosition::Elsewhere { position } => position,
                    };
                    Some(format!(
                        "p{:.3} · {:.3} µs",
                        quantile(point.x) * 100.,
                        point.y
                    ))
                });
                let plot = if show_period {
                    plot.include_y(period)
                } else {
                    plot
                };
                plot.show(ui, |plot| {
                    if show_period {
                        plot.hline(HLine::new("WFS period", period).color(Color32::LIGHT_RED));
                    }
                    for (i, line) in lines.iter().enumerate().rev() {
                        let Some(curve) = line.curve else { continue };
                        let points: Vec<[f64; 2]> =
                            curve.points.iter().map(|&(x, y)| [x, y]).collect();
                        plot.line(
                            Line::new(format!("{} · {}", i + 1, line.name), points)
                                .color(line.color)
                                .width(line.width),
                        );
                    }
                });
            }
        });
    }
}
