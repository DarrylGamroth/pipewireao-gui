//! Time-aligned latency distributions for all three clients.
use super::{
    BinWidth, Heatmap, Inspection, Monitor, Profile, TraceRecord,
    percentiles::{COLORS, Lines, Trace, WIDTHS},
};
use crate::{
    array_display::{Normalization, Scale, default_power_exponent},
    operator_view::{ColormapCatalog, ScalarColormap},
};
use hdrhistogram::Histogram;
use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, Mutex, OnceLock},
};

const END_TO_END: &str = "WFS to command";
const STATISTICS: [&str; 6] = ["p50", "p90", "p95", "p99", "p99.9", "Max"];
const WINDOWS: [&str; 5] = ["Interval", "1 s", "10 s", "60 s", "Off"];
const SECONDS: [u64; 4] = [0, 1, 10, 60];

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum HeatSetting {
    AddTrace,
    Measurement(usize),
    Bins(usize),
    RemoveTrace(usize),
    HidePercentiles,
    History,
    Axis,
    ColorScale,
    Palette,
    Side,
    Rate,
    Events,
    Add,
    Remove(usize),
    Statistic(usize),
    Window(usize),
    Color(usize),
    Width(usize),
}
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct Overlay {
    statistic: usize,
    window: usize,
    color: usize,
    width: usize,
}
// Graph-only sessions have no operator document to supply colormap_files.
fn bundled() -> &'static ColormapCatalog {
    static CATALOG: OnceLock<ColormapCatalog> = OnceLock::new();
    CATALOG.get_or_init(|| {
        let mut catalog = ColormapCatalog::default();
        catalog
            .append_yaml(include_str!("../../../../config/colormaps.example.yaml"))
            .expect("bundled colormap catalog");
        catalog
    })
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct HeatTrace {
    name: String,
    bin: BinWidth,
}

impl HeatTrace {
    fn new(name: &str) -> Self {
        Self {
            name: name.into(),
            bin: if name == END_TO_END {
                BinWidth::default()
            } else {
                BinWidth::ALL[2]
            },
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct HeatOptions {
    traces: Vec<HeatTrace>,
    hide_percentiles: bool,
    history: usize,
    pub axis: usize,
    pub share: bool,
    #[serde(skip)]
    catalog: ColormapCatalog,
    #[serde(skip)]
    pub palette: ScalarColormap,
    pub side: bool,
    pub rate: bool,
    pub events: bool,
    overlays: Vec<Overlay>,
}

impl Default for HeatOptions {
    fn default() -> Self {
        Self {
            traces: vec![HeatTrace::new(END_TO_END)],
            hide_percentiles: false,
            history: 2,
            axis: 0,
            share: false,
            catalog: Default::default(),
            palette: bundled().resolve("classic-blue").unwrap(),
            side: false,
            rate: true,
            events: true,
            overlays: vec![
                Overlay {
                    statistic: 0,
                    window: 0,
                    color: 11,
                    width: 0,
                },
                Overlay {
                    statistic: 3,
                    window: 0,
                    color: 0,
                    width: 0,
                },
            ],
        }
    }
}
impl HeatOptions {
    pub fn tick_step(&self, capacity: usize) -> usize {
        [1, 2, 5, 10, 15, 30, 60]
            .into_iter()
            .find(|&s| self.seconds().is_multiple_of(s) && self.seconds() / s <= capacity.max(1))
            .unwrap()
    }
    pub(super) fn restore(&mut self, saved: &Self, palette: &str) {
        if saved.history >= 3
            || saved.axis >= 3
            || saved.traces.iter().any(|t| !BinWidth::ALL.contains(&t.bin))
            || saved.overlays.iter().any(|l| {
                l.statistic >= STATISTICS.len()
                    || l.window >= WINDOWS.len()
                    || l.color >= COLORS.len()
                    || l.width >= WIDTHS.len()
            })
        {
            return;
        }
        let mut heat = saved.clone();
        heat.catalog = self.catalog.clone();
        heat.palette = self
            .palettes()
            .find(|p| p.id() == palette)
            .unwrap_or_else(|| self.palette.clone());
        *self = heat;
    }
    pub fn seconds(&self) -> usize {
        [10, 30, 60][self.history]
    }
    pub fn trace_count(&self) -> usize {
        self.traces.len()
    }
    fn palettes(&self) -> impl Iterator<Item = ScalarColormap> + '_ {
        self.catalog.choices().chain(
            bundled()
                .choices()
                .filter(|p| self.catalog.resolve(p.id()).is_none()),
        )
    }
    pub fn set_colormaps(&mut self, catalog: &ColormapCatalog) {
        if self.catalog != *catalog {
            self.palette = catalog
                .resolve(self.palette.id())
                .or_else(|| bundled().resolve(self.palette.id()))
                .or_else(|| catalog.resolve("classic-blue"))
                .unwrap_or_else(|| bundled().resolve("classic-blue").unwrap());
            self.catalog = catalog.clone();
        }
    }
    pub(super) fn settings(&self) -> Vec<HeatSetting> {
        use HeatSetting::*;
        let mut v = vec![
            History,
            Axis,
            ColorScale,
            Palette,
            Side,
            Rate,
            Events,
            HidePercentiles,
            AddTrace,
        ];
        for i in 0..self.traces.len() {
            v.extend([Measurement(i), Bins(i), RemoveTrace(i)]);
        }
        v.push(Add);
        for i in 0..self.overlays.len() {
            v.extend([Statistic(i), Window(i), Color(i), Width(i), Remove(i)]);
        }
        v
    }
}

impl HeatSetting {
    pub(super) fn label(self) -> String {
        use HeatSetting::*;
        match self {
            AddTrace => "Add trace",
            Measurement(i) => return format!("Trace {}", i + 1),
            Bins(i) => return format!("Bin width {}", i + 1),
            RemoveTrace(i) => return format!("Remove trace {}", i + 1),
            HidePercentiles => "Hide percentiles",
            History => "History",
            Axis => "Latency axis",
            ColorScale => "Color scale",
            Palette => "Colormap",
            Side => "Side histogram",
            Rate => "Frame rate",
            Events => "Event markers",
            Add => "Add overlay",
            Remove(i) => return format!("Remove overlay {}", i + 1),
            Statistic(i) => return format!("Overlay {}", i + 1),
            Window(i) => return format!("Overlay {} window", i + 1),
            Color(i) => return format!("Overlay {} color", i + 1),
            Width(i) => return format!("Overlay {} width", i + 1),
        }
        .into()
    }
    pub(super) fn choices(
        self,
        o: &HeatOptions,
        monitor: &Monitor,
        p: Option<&Profile>,
    ) -> (usize, Vec<String>) {
        use HeatSetting::*;
        match self {
            AddTrace => {
                let mut names = Lines::measurements(monitor, p);
                names.insert(0, "Select trace…".into());
                (0, names)
            }
            Measurement(i) => {
                let mut names = Lines::measurements(monitor, p);
                let current = &o.traces[i].name;
                let index = names.iter().position(|s| s == current).unwrap_or_else(|| {
                    names.push(current.clone());
                    names.len() - 1
                });
                (index, names)
            }
            Bins(i) => (
                BinWidth::ALL
                    .iter()
                    .position(|w| w == &o.traces[i].bin)
                    .unwrap(),
                BinWidth::ALL.map(|w| format!("{} µs", w.micros())).into(),
            ),
            History => (o.history, ["10 s", "30 s", "60 s"].map(String::from).into()),
            Axis => (o.axis, ["Auto", "Linear", "Log"].map(String::from).into()),
            ColorScale => (
                usize::from(o.share),
                ["Log count", "Interval share"].map(String::from).into(),
            ),
            Palette => {
                let entries: Vec<_> = o.palettes().collect();
                (
                    entries.iter().position(|p| p == &o.palette).unwrap_or(1),
                    entries.iter().map(|p| p.name().to_owned()).collect(),
                )
            }
            Side | Rate | Events | HidePercentiles => {
                let on = match self {
                    HidePercentiles => o.hide_percentiles,
                    Side => o.side,
                    Rate => o.rate,
                    _ => o.events,
                };
                (usize::from(on), vec!["Off".into(), "On".into()])
            }
            Add => (
                0,
                std::iter::once("Select…")
                    .chain(STATISTICS)
                    .map(String::from)
                    .collect(),
            ),
            Remove(_) | RemoveTrace(_) => (0, vec![]),
            Statistic(i) => (o.overlays[i].statistic, STATISTICS.map(String::from).into()),
            Window(i) => (o.overlays[i].window, WINDOWS.map(String::from).into()),
            Color(i) => (
                o.overlays[i].color,
                COLORS.iter().map(|c| c.0.into()).collect(),
            ),
            Width(i) => (
                o.overlays[i].width,
                WIDTHS.iter().map(|w| w.0.into()).collect(),
            ),
        }
    }
    pub(super) fn apply(self, o: &mut HeatOptions, index: usize, name: &str) {
        use HeatSetting::*;
        match self {
            AddTrace => {
                if index > 0 {
                    o.traces.push(HeatTrace::new(name));
                }
            }
            RemoveTrace(i) => {
                o.traces.remove(i);
            }
            Measurement(i) => o.traces[i].name = name.into(),
            Bins(i) => o.traces[i].bin = BinWidth::ALL[index],
            HidePercentiles => o.hide_percentiles = index > 0,
            History => o.history = index,
            Axis => o.axis = index,
            ColorScale => o.share = index > 0,
            Palette => {
                let selected = o.palettes().nth(index);
                if let Some(p) = selected {
                    o.palette = p
                }
            }
            Side => o.side = index > 0,
            Rate => o.rate = index > 0,
            Events => o.events = index > 0,
            Add => {
                if index > 0 {
                    let color = (0..COLORS.len())
                        .find(|&i| o.overlays.iter().all(|l| l.color != i))
                        .unwrap_or(0);
                    o.overlays.push(Overlay {
                        statistic: index - 1,
                        color,
                        window: if index == 5 { 2 } else { 0 },
                        width: 0,
                    });
                }
            }
            Remove(i) => {
                o.overlays.remove(i);
            }
            Statistic(i) => o.overlays[i].statistic = index,
            Window(i) => o.overlays[i].window = index,
            Color(i) => o.overlays[i].color = index,
            Width(i) => o.overlays[i].width = index,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HeatRange {
    pub start: u64,
    pub end: u64,
}
impl HeatRange {
    pub fn includes(self, start: u64, end: u64) -> bool {
        end > self.start && start < self.end
    }
}

pub struct HeatLine {
    pub name: String,
    pub color: egui::Color32,
    pub width: f32,
    pub values: Vec<Option<f64>>,
    pub maximum: bool,
}
pub struct HeatChart {
    pub name: String,
    pub traced: bool,
    pub map: Heatmap,
    pub lines: Vec<HeatLine>,
    pub rates: Vec<Option<f64>>,
    pub(super) samples: HashMap<[u64; 3], Vec<u64>>,
}

struct Entry {
    revision: Arc<()>,
    options: HeatOptions,
    source: usize,
    charts: Vec<Arc<HeatChart>>,
}
#[derive(Default)]
pub(super) struct Cache(Mutex<Option<Entry>>);

impl Inspection {
    pub fn heat_bin(&self, index: usize) -> BinWidth {
        self.heat.traces[index].bin
    }
    pub fn next_heat_bin(&mut self, index: usize) {
        if let Some(trace) = self.heat.traces.get_mut(index) {
            trace.bin = trace.bin.next_width();
        }
    }
    /// Reuse the projection on pointer motion, redraws and while frozen.
    pub fn heat_charts(&self, m: &Monitor, p: &Profile, source: usize) -> Vec<Arc<HeatChart>> {
        let Some(h) = m.sources.get(source) else {
            return vec![];
        };
        let mut cache = self.heat_cache.0.lock().unwrap();
        if let Some(e) = cache.as_ref()
            && Arc::ptr_eq(&e.revision, &m.revision)
            && e.options == self.heat
            && source == e.source
        {
            return e.charts.clone();
        }
        // Two views of one measurement can use different display bin widths.
        let mut projected = HashMap::new();
        let charts: Vec<_> = self
            .heat
            .traces
            .iter()
            .map(|item| {
                let name = &item.name;
                projected
                    .entry(name)
                    .or_insert_with(|| {
                        let trace = if name == END_TO_END {
                            None
                        } else {
                            m.trace_options(p).iter().find(|t| &t.label == name)
                        };
                        Arc::new(HeatChart::new(h, &self.heat, name, m, trace))
                    })
                    .clone()
            })
            .collect();
        *cache = Some(Entry {
            revision: m.revision.clone(),
            source,
            options: self.heat.clone(),
            charts: charts.clone(),
        });
        charts
    }
}

/// A retained receipt and the bins occupied by its measured calls in one chart.
pub struct FrameMarker {
    pub received: u64,
    pub bins: Vec<usize>,
    pub label: String,
}

impl HeatChart {
    pub fn frame_marker(
        &self,
        m: &Monitor,
        p: &Profile,
        display: &Inspection,
        bin: BinWidth,
    ) -> Option<FrameMarker> {
        let selected = display.selection.as_ref()?;
        let (source, record) = selected.record();
        let TraceRecord::Frame(g, event) = record else {
            return None;
        };
        let h = &self.map;
        if source.node_id != h.current.node_id
            || source.group != h.current.group.replacen("Latency · ", "WFS · ", 1)
            || *g != h.current.frame.as_ref()?.generation
        {
            return None;
        }
        let received = event.received;
        let mut durations = vec![];
        if !self.traced {
            durations.push(received - event.acquired);
        } else if let Some(trace) = m.trace_options(p).iter().find(|t| t.label == self.name) {
            if trace.matches(source)
                && let Some((_, duration)) = trace.sample(record)
            {
                durations.push(duration);
            }
            durations.extend(
                selected
                    .capture
                    .rows
                    .iter()
                    .filter_map(|r| trace.captured_duration(r)),
            );
        }

        // Use the same HDR equivalent value as the cell, even on a bin boundary.
        // Keep the original nanoseconds for the numeric readout.
        static HDR: OnceLock<Histogram<u8>> = OnceLock::new();
        let hdr = HDR.get_or_init(|| Histogram::new(3).unwrap());
        let bins = durations
            .iter()
            .map(|&ns| {
                if h.has_intervals() {
                    (hdr.lowest_equivalent(ns) / (bin.micros() * 1000)) as usize
                } else {
                    super::histogram::coordinate(ns) as usize
                }
            })
            .collect();
        let value = match durations.as_slice() {
            [] => "No matching trace".into(),
            [ns] => format!("{:.3} µs", *ns as f64 / 1000.),
            many => format!(
                "{} calls · max {:.3} µs",
                many.len(),
                *many.iter().max().unwrap() as f64 / 1000.
            ),
        };
        let label = format!("Frame #{} · {value}", event.sequence);
        Some(FrameMarker {
            received,
            bins,
            label,
        })
    }

    fn new(
        source: &Heatmap,
        options: &HeatOptions,
        name: &str,
        m: &Monitor,
        trace: Option<&Trace>,
    ) -> Self {
        let mut map = Heatmap {
            current: source.current.clone(),
            columns: source.columns.clone(),
            curves: Default::default(),
        };
        let traced = name != END_TO_END;
        let rates = map
            .columns
            .iter()
            .map(|c| {
                (!c.is_gap()).then(|| {
                    c.timed().saturating_add(c.overflow) as f64 * 1e9 / (c.end - c.start) as f64
                })
            })
            .collect::<Vec<_>>();
        let mut samples = HashMap::new();
        if traced {
            if let Some(t) = trace
                && source.has_intervals()
                && source.current.frame.is_some()
            {
                samples = t.aligned(m, &map);
            }
            // Group the selected measurement by the receipt time of its own frame.
            let mut bins = vec![BTreeMap::new(); map.columns.len()];
            for (key, received) in m.frame_events(source) {
                if let Some(values) = samples.get(&key) {
                    let idx = map.columns.partition_point(|c| c.end <= received);
                    if let Some(b) = bins.get_mut(idx)
                        && map.columns[idx].start <= received
                        && !map.columns[idx].is_gap()
                    {
                        for &v in values {
                            *b.entry(v).or_insert(0u64) += 1;
                        }
                    }
                }
            }
            for (col, b) in map.columns.iter_mut().zip(bins) {
                col.bins.clear();
                if let Some(i) = col.interval.as_mut()
                    && i.buckets.is_some()
                {
                    i.timed = b.values().sum();
                    i.buckets = Some(b.into_iter().collect());
                }
            }
        }
        let mut lines = Vec::new();
        if !options.hide_percentiles && map.has_intervals() {
            let hdr = Histogram::<u8>::new(3).unwrap();
            for l in options.overlays.iter().filter(|l| l.window < 4) {
                let mut counts = Counts::default();
                let mut first = 0;
                let span = SECONDS[l.window] * 1_000_000_000;
                let mut values = Vec::new();
                for (j, c) in map.columns.iter().enumerate() {
                    if c.is_gap() || c.timed() == 0 {
                        first = j + 1;
                        counts = Counts::default();
                        values.push(None);
                        continue;
                    }
                    while first < j && map.columns[first].end <= c.end.saturating_sub(span) {
                        counts.change(&map.columns[first], false);
                        first += 1;
                    }
                    counts.change(c, true);
                    values.push(counts.percentile(l.statistic, &hdr));
                }
                let title = if l.statistic == 5 {
                    "Max ~"
                } else {
                    STATISTICS[l.statistic]
                };
                let name = if span > 0 {
                    format!("{title} · {}", WINDOWS[l.window])
                } else {
                    title.into()
                };
                lines.push(HeatLine {
                    name,
                    color: COLORS[l.color].1,
                    width: WIDTHS[l.width].1,
                    values,
                    maximum: l.statistic == 5,
                });
            }
        }
        let cutoff = map
            .latest()
            .saturating_sub(options.seconds() as u64 * 1_000_000_000);
        let skip = map.columns.partition_point(|c| c.end <= cutoff);
        map.columns.drain(..skip);
        for l in &mut lines {
            l.values.drain(..skip);
        }
        Self {
            name: name.into(),
            traced,
            map,
            lines,
            rates: rates[skip..].to_vec(),
            samples,
        }
    }

    pub fn axis(
        &self,
        bin: BinWidth,
        options: &HeatOptions,
        hide_period: bool,
    ) -> super::LatencyAxis {
        self.map
            .scaled_axis(bin, options.axis, !hide_period && !self.traced)
    }
    pub fn rate_limit(&self) -> f64 {
        let target = 1e9 / self.map.current.period.max(1) as f64;
        self.rates.iter().flatten().copied().fold(target, f64::max)
    }
    /// Inspect whole receipt intervals, independently of display binning or overlays.
    pub fn cursor_summary(&self, range: HeatRange) -> String {
        self.summarize(range, true)
    }

    pub fn summary(&self, range: HeatRange) -> String {
        self.summarize(range, false)
    }

    fn summarize(&self, range: HeatRange, cursor: bool) -> String {
        let mut counts = Counts::default();
        if !self.map.has_intervals() {
            return "Range statistics require HDR intervals".to_owned();
        }
        let mut gaps = 0;
        let mut late = 0u64;
        let columns = &self.map.columns;
        let first = columns.partition_point(|c| c.end <= range.start);
        for c in columns.range(first..).take_while(|c| c.start < range.end) {
            if c.is_gap() {
                gaps += 1;
                continue;
            }
            late = late.saturating_add(c.late);
            counts.change(c, true);
        }
        if cursor && counts.n == 0 {
            return if gaps > 0 {
                "Interval detail unavailable"
            } else if self.traced {
                "No matched calls"
            } else {
                "No timed frames"
            }
            .into();
        }
        let hdr = Histogram::<u8>::new(3).unwrap();
        let value = |s| {
            counts
                .percentile(s, &hdr)
                .map_or("—".to_owned(), |v| format!("{v:.2}"))
        };
        if cursor {
            return format!(
                "Max ~ {:>7} µs   p99 {:>7} µs   n {:>4}{}   {:>5.2}–{:.2} s ago",
                value(5),
                value(3),
                counts.n,
                if gaps > 0 { " · partial" } else { "" },
                self.map.seconds_ago(range.end),
                self.map.seconds_ago(range.start)
            );
        }
        format!(
            "n {}   p50 {}   p99 {}   Max ~ {} µs   {} late   {} gaps",
            counts.n,
            value(0),
            value(3),
            value(5),
            late,
            gaps
        )
    }
}

impl Monitor {
    fn frame_events(&self, h: &Heatmap) -> impl Iterator<Item = ([u64; 3], u64)> {
        let generation = h.current.frame.as_ref().map(|f| f.generation);
        let group = h.current.group.replacen("Latency · ", "WFS · ", 1);
        let node = h.current.node_id;
        self.history
            .entries(self.history.batches.len())
            .filter_map(move |(r, rec)| {
                let TraceRecord::Frame(g, e) = rec else {
                    return None;
                };
                (Some(*g) == generation && r.node_id == node && r.group == group)
                    .then_some(([*g, e.sequence, e.published], e.received))
            })
    }
}

impl Trace {
    fn aligned(&self, m: &Monitor, h: &Heatmap) -> HashMap<[u64; 3], Vec<u64>> {
        let mut samples = HashMap::new();
        let hdr = Histogram::<u8>::new(3).unwrap();
        for batch in &m.history.batches {
            let rows: Vec<_> = batch.rows.iter().map(|r| self.matches(r)).collect();
            for (idx, rec) in &batch.records {
                if rows.get(*idx) != Some(&true) {
                    continue;
                }
                let Some((_, ns)) = self.sample(rec) else {
                    continue;
                };
                let key = match rec {
                    TraceRecord::Frame(g, e) => [*g, e.sequence, e.published],
                    TraceRecord::Activation(k, ..) | TraceRecord::Stage(k, ..) => *k,
                };
                if ns <= 10_000_000_000 && key[0] == h.current.frame.as_ref().unwrap().generation {
                    samples
                        .entry(key)
                        .or_insert_with(Vec::new)
                        .push(hdr.lowest_equivalent(ns));
                }
            }
        }
        samples
    }
}

// Merge sparse HDR counts before taking ranks. Display bins never participate.
#[derive(Default)]
struct Counts {
    bins: BTreeMap<u64, u64>,
    n: u64,
}
impl Counts {
    fn change(&mut self, c: &super::monitor::Column, add: bool) {
        for &(v, n) in c.buckets().unwrap_or_default() {
            let count = self.bins.entry(v).or_default();
            if add {
                *count += n;
                self.n += n;
            } else {
                *count -= n;
                self.n -= n;
                if *count == 0 {
                    self.bins.remove(&v);
                }
            }
        }
    }
    fn percentile(&self, index: usize, hdr: &Histogram<u8>) -> Option<f64> {
        let (q, min) = [
            (500, 2),
            (900, 10),
            (950, 20),
            (990, 100),
            (999, 1000),
            (1000, 1),
        ][index];
        if self.n < min {
            return None;
        }
        let mut rank = (self.n as u128 * q).div_ceil(1000) as u64;
        for (&v, &count) in &self.bins {
            if rank <= count {
                return Some(hdr.highest_equivalent(v).min(10_000_000_000) as f64 / 1000.);
            }
            rank -= count;
        }
        None
    }
}

/// Use the same scalar stretch and RGB interpolation as the WFS detector.
/// Empty cells are transparent. Count limits advance by powers of two so
/// the same density keeps its color during small changes in frame rate.
pub struct HeatScale<'a> {
    pub palette: &'a ScalarColormap,
    pub limits: (f64, f64),
    normalization: Normalization,
    share: bool,
}
impl<'a> HeatScale<'a> {
    pub fn new(options: &'a HeatOptions, peak: u64) -> Self {
        let (scale, lo, hi) = if options.share {
            (Scale::Linear, 0., 100.)
        } else {
            (Scale::Log, 1., (peak.max(16) as f64).log2().ceil().exp2())
        };
        Self {
            palette: &options.palette,
            limits: (lo, hi),
            normalization: Normalization::new(scale, lo, hi, None, default_power_exponent())
                .unwrap(),
            share: options.share,
        }
    }
    pub fn rgb(&self, count: u64, total: u64) -> [u8; 3] {
        let value = if self.share {
            100. * count as f64 / total.max(1) as f64
        } else {
            count as f64
        };
        self.palette.rgb(self.normalization.level(value))
    }
    pub fn ticks(&self, capacity: usize) -> Vec<(f64, String)> {
        let divisions = if self.share {
            4
        } else {
            self.limits.1.log2() as usize
        };
        let step = divisions.div_ceil(capacity.max(2) - 1);
        let mut ticks = Vec::new();
        for i in (0..=divisions).step_by(step) {
            if i > 0 && i + step > divisions {
                break;
            }
            let value = if self.share {
                25. * i as f64
            } else {
                (i as f64).exp2()
            };
            ticks.push((self.normalization.fraction(value), format!("{value:.0}")));
        }
        ticks.push((1., format!("{:.0}", self.limits.1)));
        ticks
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scale_uses_the_configured_palette_and_the_same_limits_for_ticks_and_cells() {
        let mut view = Inspection::default();
        HeatSetting::AddTrace.apply(&mut view.heat, 1, "test");
        assert!(view.heat.settings().contains(&HeatSetting::Bins(1)));
        let (i, choices) = HeatSetting::Bins(1).choices(&view.heat, &Monitor::default(), None);
        assert_eq!(choices[i], "5 µs");
        HeatSetting::Bins(1).apply(&mut view.heat, 0, "1 µs");
        view.next_heat_bin(1);
        assert_eq!(view.heat_bin(1).micros(), 2);
        assert_eq!(view.heat_bin(0).micros(), 50);
        let mut opts = HeatOptions::default();
        let scale = HeatScale::new(&opts, 99);
        assert_eq!(scale.limits, (1., 128.));
        assert_eq!(scale.rgb(1, 100), [53, 88, 150]);
        assert_eq!(scale.rgb(128, 128), [146, 219, 255]);
        for (frac, label) in scale.ticks(9) {
            let n = label.parse::<u64>().unwrap();
            assert_eq!(
                scale.rgb(n, 200),
                opts.palette.rgb((255. * frac).round() as u8)
            );
        }
        let mut catalog = ColormapCatalog::default();
        catalog.append_yaml("schema_version: 1\ncolormap:\n- id: night\n  name: Night\n  colors: [[0,0,0],[0,255,0]]\n").unwrap();
        opts.set_colormaps(&catalog);
        HeatSetting::Palette.apply(&mut opts, 3, "Night");
        opts.share = true;
        let scale = HeatScale::new(&opts, 50);
        assert_eq!(scale.rgb(20, 40), scale.rgb(50, 100));
        assert_eq!(scale.rgb(20, 40), [0, 128, 0]);
        assert_eq!(
            scale.ticks(3),
            [(0., "0".into()), (0.5, "50".into()), (1., "100".into())]
        );
        opts.set_colormaps(&ColormapCatalog::default());
        assert_eq!(opts.palette.id(), "classic-blue");
        let (_, names) = HeatSetting::Palette.choices(&opts, &Monitor::default(), None);
        assert!(names.iter().any(|n| n == "Cividis"));
        catalog.append_yaml("schema_version: 1\ncolormap:\n- id: classic-blue\n  name: Custom\n  colors: [[1,2,3],[0,255,0]]\n").unwrap();
        opts.set_colormaps(&catalog);
        assert_eq!(opts.palette.rgb(0), [1, 2, 3]);
        assert_eq!(
            opts.palettes().filter(|p| p.id() == "classic-blue").count(),
            1
        );
    }
}
