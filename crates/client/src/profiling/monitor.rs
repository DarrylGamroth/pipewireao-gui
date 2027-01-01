//! Bounded presentation history of disjoint HDR intervals. Legacy sources
//! can only supply differences of the cumulative logarithmic counts.
use super::{FrameEvent, Profile, Role, Timing};
use crate::client::NodeSnapshot;
use std::collections::VecDeque;

#[derive(
    Default,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    Ord,
    PartialOrd,
    Debug,
    serde::Serialize,
    serde::Deserialize,
)]
pub enum ProfileView {
    #[default]
    Overview,
    Scheduling,
    Histogram,
    Trace,
    Percentiles,
    Controller,
}

impl ProfileView {
    pub const ALL: [Self; 6] = [
        Self::Overview,
        Self::Percentiles,
        Self::Histogram,
        Self::Scheduling,
        Self::Trace,
        Self::Controller,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Self::Overview => "Latency heatmap",
            Self::Percentiles => "Latency percentiles",
            Self::Histogram => "Distributions",
            Self::Scheduling => "Node timing",
            Self::Trace => "Waterfall",
            Self::Controller => "CPU/GPU timeline",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Overview => {
                "Compare WFS latency and stage durations. Detailed tracing adds algorithm choices."
            }
            Self::Percentiles => {
                "Add traces to compare latency curves. Detailed tracing provides stage timings."
            }
            Self::Histogram => "Rows follow processing order. The horizontal axis shows duration.",
            Self::Scheduling => "PipeWire scheduling delay, processing time and xruns by node.",
            Self::Trace => {
                "Expandable chronological trace of a WFS frame, controller invocation or PipeWire cycle."
            }
            Self::Controller => {
                "Compare host dispatch, CUDA replay and algorithm spans. Each clock starts at zero."
            }
        }
    }

    pub fn required(self) -> super::ProfileMode {
        use super::ProfileMode;
        match self {
            Self::Overview | Self::Percentiles | Self::Histogram => ProfileMode::Latency,
            Self::Scheduling => ProfileMode::Cycles,
            Self::Trace | Self::Controller => ProfileMode::Frames,
        }
    }

    pub fn available(self, mode: super::ProfileMode) -> bool {
        (!self.required().frames() || mode.frames()) && (!self.required().cycles() || mode.cycles())
    }

    /// Explicitly opening a second diagnostic chart preserves what the
    /// workspace already collects. Settings can switch either stream off.
    pub fn collection(self, current: Option<super::ProfileMode>) -> super::ProfileMode {
        use super::ProfileMode;
        match current {
            Some(mode) if self.available(mode) => mode,
            Some(ProfileMode::Frames | ProfileMode::Cycles) => ProfileMode::Trace,
            _ => self.required(),
        }
    }

    pub fn start_label(self) -> &'static str {
        match self.required() {
            super::ProfileMode::Latency => "Start latency monitoring",
            super::ProfileMode::Cycles => "Enable PipeWire cycles",
            super::ProfileMode::Frames | super::ProfileMode::Trace => "Enable detailed tracing",
        }
    }
}

#[derive(Default, Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub enum TraceKind {
    #[default]
    Frame,
    OverPeriod,
    Controller,
    Cycle,
}

impl TraceKind {
    pub fn waiting(self) -> &'static str {
        match self {
            Self::OverPeriod => "No over-period frame observed during this trace.",
            Self::Controller => {
                "Waiting for controller stages. Stage tracing must be enabled on the producer."
            }
            Self::Frame => {
                "Waiting for WFS frame spans. Frame tracing must be enabled on the producer."
            }
            Self::Cycle => "Waiting for PipeWire cycles.",
        }
    }

    pub const ALL: [Self; 4] = [Self::Frame, Self::OverPeriod, Self::Controller, Self::Cycle];
    pub fn available(mode: super::ProfileMode) -> &'static [Self] {
        if mode.cycles() {
            &Self::ALL
        } else {
            &[Self::Frame, Self::OverPeriod, Self::Controller]
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Frame => "WFS frame",
            Self::OverPeriod => "Last over period",
            Self::Controller => "Controller invocation",
            Self::Cycle => "PipeWire cycle",
        }
    }
}

/// Display resolution only. The recorded distribution never changes.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BinWidth(u64);
impl Default for BinWidth {
    fn default() -> Self {
        Self(50)
    }
}
impl BinWidth {
    pub const ALL: [Self; 9] = [
        Self(1),
        Self(2),
        Self(5),
        Self(10),
        Self(25),
        Self(50),
        Self(100),
        Self(250),
        Self(500),
    ];
    pub fn next_width(self) -> Self {
        let i = Self::ALL.iter().position(|w| *w == self).unwrap();
        Self::ALL[(i + 1) % Self::ALL.len()]
    }
    pub fn micros(self) -> u64 {
        self.0
    }
}

#[derive(Clone, Debug, Default)]
pub struct Column {
    pub start: u64,
    pub end: u64,
    pub bins: Vec<u64>,
    pub(super) interval: Option<super::HdrInterval>,
    gap: bool,
    pub late: u64,
    pub missing: u64,
    pub overflow: u64,
}
impl Column {
    pub fn is_gap(&self) -> bool {
        self.gap || self.end - self.start > 1_500_000_000
    }

    pub(super) fn buckets(&self) -> Option<&[(u64, u64)]> {
        self.interval.as_ref()?.buckets.as_deref()
    }

    pub fn timed(&self) -> u64 {
        self.interval
            .as_ref()
            .map_or_else(|| self.bins.iter().sum(), |i| i.timed)
    }

    /// Each HDR count belongs to the half-open bin containing its lowest
    /// equivalent value. Skip empty ranges even for a multi-second outlier.
    pub fn counts(&self, width: BinWidth) -> impl Iterator<Item = (usize, u64)> + '_ {
        let mut buckets = self.buckets().unwrap_or_default();
        let ns = width.micros() * 1_000;
        let grouped = std::iter::from_fn(move || {
            let index = buckets.first()?.0 / ns;
            let mut n = 0;
            while let Some(&(v, count)) = buckets.first() {
                if v / ns != index {
                    break;
                }
                n += count;
                buckets = &buckets[1..];
            }
            Some((index as usize, n))
        });
        grouped.chain(
            self.bins
                .iter()
                .copied()
                .enumerate()
                .filter(|&(_, n)| n > 0),
        )
    }

    fn between(prev: &Timing, row: &Timing) -> Option<Self> {
        let (a, b) = (prev.frame.as_ref()?, row.frame.as_ref()?);
        if a.generation != b.generation
            || row.period != prev.period
            || row.signal <= prev.signal
            || row.cycle <= prev.cycle
            || row.elapsed_bins.len() < prev.elapsed_bins.len()
        {
            return None;
        }
        let bins: Vec<_> = row
            .elapsed_bins
            .iter()
            .enumerate()
            .map(|(i, n)| n.checked_sub(prev.elapsed_bins.get(i).copied().unwrap_or_default()))
            .collect::<Option<_>>()?;
        if bins.iter().sum::<u64>() != row.elapsed.n.checked_sub(prev.elapsed.n)? {
            return None;
        }
        Some(Self {
            start: prev.signal,
            end: row.signal,
            bins,
            late: b.late.checked_sub(a.late)?,
            missing: b.missing.checked_sub(a.missing)?,
            overflow: row.elapsed.overflow.checked_sub(prev.elapsed.overflow)?,
            ..Default::default()
        })
    }
}
#[derive(Clone, Debug)]
pub struct Heatmap {
    pub current: Timing,
    pub columns: VecDeque<Column>,
    pub(super) curves: std::sync::OnceLock<[super::PercentileCurve; 2]>,
}
impl Heatmap {
    pub const SPAN: u64 = 60_000_000_000;
    pub fn has_intervals(&self) -> bool {
        self.current
            .frame
            .as_ref()
            .is_some_and(|f| !f.intervals.is_empty())
    }

    fn update(&mut self, r: &Timing) {
        let Some(frame) = &r.frame else { return };
        let direct = !frame.intervals.is_empty();
        self.curves.take();
        if self.has_intervals() != direct
            || r.period != self.current.period
            || self.current.frame.as_ref().map(|f| f.generation) != Some(frame.generation)
            || r.cycle < self.current.cycle
        {
            self.columns.clear();
        } else if !direct && (r.cycle != self.current.cycle || r.signal != self.current.signal) {
            if let Some(column) = Column::between(&self.current, r) {
                self.columns.push_back(column);
            } else {
                self.columns.clear();
            }
        }
        if direct {
            self.append(&frame.intervals);
        }
        self.current = r.clone();
        let cutoff = self.latest().saturating_sub(Self::SPAN);
        while self.columns.len() > 320 || self.columns.front().is_some_and(|c| c.end <= cutoff) {
            self.columns.pop_front();
        }
    }

    pub(super) fn latest(&self) -> u64 {
        self.columns.back().map_or(self.current.signal, |c| c.end)
    }

    pub(super) fn append(&mut self, intervals: &[super::HdrInterval]) {
        for i in intervals {
            if let Some(end) = self.columns.back().map(|c| c.end) {
                if i.end <= end {
                    continue;
                }
                if i.start > end {
                    self.columns.push_back(Column {
                        start: end,
                        end: i.start,
                        gap: true,
                        ..Default::default()
                    });
                } else if i.start < end {
                    self.columns.clear();
                }
            }
            self.columns.push_back(Column {
                start: i.start,
                end: i.end,
                late: i.late,
                missing: i.missing,
                overflow: i.overflow,
                gap: i.buckets.is_none(),
                interval: Some(i.clone()),
                bins: Vec::new(),
            });
        }
    }
    pub fn range(&self) -> (usize, usize) {
        let period = super::histogram::coordinate(self.current.period) as usize;
        let mut lo = period.saturating_sub(14);
        let mut hi = period + 2;
        for c in &self.columns {
            if let Some(i) = c.bins.iter().position(|n| *n > 0) {
                lo = lo.min(i.saturating_sub(1))
            }
            if let Some(i) = c.bins.iter().rposition(|n| *n > 0) {
                hi = hi.max(i + 2)
            }
        }
        (lo, hi)
    }
    pub fn seconds_ago(&self, t: u64) -> f64 {
        self.latest().saturating_sub(t) as f64 / 1e9
    }
}

#[derive(Clone, Debug)]
pub struct ScheduleRow {
    pub name: String,
    pub role: Role,
    pub driver: String,
    pub node_id: Option<u32>,
    serial: Option<u64>,
    pub cycle: u64,
    pub status: String,
    pub period: u64,
    pub xruns: u32,
    pub wait_p99: Option<u64>,
    pub elapsed_p99: Option<u64>,
    pub last: Option<(u64, u64, u64)>,
}
impl ScheduleRow {
    pub fn status_text(&self) -> String {
        if self.status.is_empty() {
            return if self.role == Role::Async {
                "Previous".into()
            } else {
                "Complete".into()
            };
        }
        if let Some((cycle, _, _)) = self.last {
            format!("{} · last #{}", self.status, cycle)
        } else {
            self.status.clone()
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Monitor {
    pub(super) revision: std::sync::Arc<()>,
    pub(super) history: super::frames::History,
    pub(super) trace_options: std::sync::OnceLock<Vec<super::percentiles::Trace>>,
    pub sources: Vec<Heatmap>,
    pub schedule: Vec<ScheduleRow>,
    captures: Vec<(TraceKind, Profile)>,
}

impl Monitor {
    pub(crate) fn reset_detail(&mut self) {
        self.history = Default::default();
        self.schedule.clear();
        self.captures.clear();
        self.revision = Default::default();
        self.trace_options.take();
    }
    pub(crate) fn update(&mut self, p: &Profile, nodes: &[NodeSnapshot]) {
        let mut old = std::mem::take(&mut self.sources);
        let mut previous = std::mem::take(&mut self.schedule);
        self.captures.clear();
        self.revision = Default::default();
        self.trace_options.take();
        for r in &p.rows {
            if r.frame.as_ref().is_some_and(|f| f.cumulative) {
                let mut heat = old
                    .iter()
                    .position(|s| s.current.group == r.group && s.current.node_id == r.node_id)
                    .map(|i| old.swap_remove(i))
                    .unwrap_or_else(|| Heatmap {
                        current: r.clone(),
                        columns: VecDeque::new(),
                        curves: Default::default(),
                    });
                heat.update(r);
                self.sources.push(heat);
            }
            if !matches!(r.role, Role::Driver | Role::Follower | Role::Async) {
                continue;
            }
            let serial = r
                .node_id
                .and_then(|id| {
                    nodes
                        .iter()
                        .filter_map(|n| n.identity)
                        .find(|n| n.object_id == u64::from(id))
                })
                .and_then(|n| n.object_serial);
            let name = r.label();
            let last =
                if r.status.is_empty() && r.signal > 0 && r.start >= r.signal && r.end >= r.start {
                    Some((r.cycle, r.start - r.signal, r.end - r.start))
                } else {
                    previous
                        .iter()
                        .position(|s| {
                            s.driver == r.group
                                && s.node_id == r.node_id
                                && s.serial == serial
                                && s.role == r.role
                                && s.name == name
                                && s.cycle <= r.cycle
                        })
                        .and_then(|i| previous.swap_remove(i).last)
                };
            self.schedule.push(ScheduleRow {
                name,
                role: r.role,
                driver: r.group.clone(),
                node_id: r.node_id,
                serial,
                cycle: r.cycle,
                status: r.status.clone(),
                period: r.period,
                xruns: r.xruns,
                last,
                wait_p99: (r.wait.n > 0).then_some(r.wait.p99),
                elapsed_p99: (r.elapsed.n > 0).then_some(r.elapsed.p99),
            });
        }
        self.schedule.sort_by(|a, b| {
            let key = |s: &ScheduleRow| (s.role != Role::Driver, s.role == Role::Async, s.node_id);
            a.driver
                .cmp(&b.driver)
                .then_with(|| key(a).cmp(&key(b)))
                .then_with(|| a.name.cmp(&b.name))
        });
        if p.mode.frames() {
            self.history.append(p);
            self.collect_captures(p)
        }
    }

    // Select just one observation. A stage timestamp inside a follower is
    // insufficient evidence that it belongs to a particular WFS sequence.
    fn collect_captures(&mut self, p: &Profile) {
        for root in &p.rows {
            let kind = match root.role {
                Role::Frame if root.frame.as_ref().is_some_and(|f| !f.cumulative) => {
                    TraceKind::Frame
                }
                Role::Driver => TraceKind::Cycle,
                Role::Stage => TraceKind::Controller,
                _ => continue,
            };
            if self
                .captures
                .iter()
                .any(|(k, c)| *k == kind && c.rows[0].group == root.group)
            {
                continue;
            }
            let sequence = if kind == TraceKind::Controller {
                p.rows
                    .iter()
                    .filter(|r| r.role == Role::Stage && r.group == root.group)
                    .map(|r| r.cycle)
                    .max()
                    .unwrap_or(root.cycle)
            } else {
                root.cycle
            };
            let mut rows: Vec<_> = p
                .rows
                .iter()
                .filter(|r| {
                    r.group == root.group
                        && r.cycle == sequence
                        && match kind {
                            TraceKind::Frame => matches!(r.role, Role::Frame | Role::FramePhase),
                            TraceKind::Cycle => matches!(r.role, Role::Driver | Role::Follower),
                            _ => r.role == Role::Stage,
                        }
                })
                .cloned()
                .collect();
            rows.sort_by_key(|r| (!matches!(r.role, Role::Driver | Role::Frame), r.signal));
            let mut selected = Profile {
                mode: p.mode,
                rows,
                gaps: p.gaps,
                omitted: p.omitted,
                ..Default::default()
            };
            if let Some(event) = root.frame.as_ref().and_then(|f| f.last_late) {
                self.captures
                    .push((TraceKind::OverPeriod, late_capture(&selected, event)));
            }
            if kind == TraceKind::Frame
                && let Some(frame) = self.history.latest_frame(root, p.mode)
            {
                selected = frame;
            }
            // Keep the compact frame header, without the unrelated peak strip.
            if let Some(f) = &mut selected.rows[0].frame {
                f.peaks.clear()
            }
            self.captures.push((kind, selected));
        }
    }
    pub fn traces(&self, kind: TraceKind) -> impl Iterator<Item = &Profile> {
        self.captures
            .iter()
            .filter_map(move |(k, p)| (*k == kind).then_some(p))
    }
    /// A source can disappear between input and rendering.
    pub fn capture(&self, kind: TraceKind, source: usize) -> (usize, Option<&Profile>) {
        let index = source.min(self.traces(kind).count().saturating_sub(1));
        (index, self.traces(kind).nth(index))
    }

    pub fn driver_label(&self, driver: &str) -> String {
        self.schedule
            .iter()
            .find(|s| s.driver == driver && s.role == Role::Driver)
            .map(|r| r.name.clone())
            .unwrap_or_else(|| driver.to_string())
    }
}

pub(super) fn late_capture(p: &Profile, e: FrameEvent) -> Profile {
    let mut capture = p.clone();
    let root = capture.rows[0].clone();
    capture.rows.clear();
    for (role, name, start, end) in [
        (Role::Frame, "WFS to command", e.acquired, e.received),
        (
            Role::FramePhase,
            "Acquisition to publication",
            e.acquired,
            e.published,
        ),
        (
            Role::FramePhase,
            "Publication to receipt",
            e.published,
            e.received,
        ),
    ] {
        let mut row = root.clone();
        row.role = role;
        row.name = name.into();
        row.cycle = e.sequence;
        row.signal = start;
        row.start = start;
        row.end = end;
        row.status.clear();
        row.elapsed = Default::default();
        row.elapsed_bins.clear();
        if role == Role::FramePhase {
            row.frame = None
        }
        if let Some(f) = &mut row.frame {
            f.peaks.clear()
        }
        capture.rows.push(row);
    }
    capture
}

/// Shared view state for desktop, browser and terminal. A paused display
/// retains the same profile, HDR windows and timeline as one unit.
#[derive(Default)]
pub struct Inspection {
    pub selection: Option<super::FrameSelection>,
    pub(super) trigger: super::frames::Trigger,
    pub compare: bool,
    pub view: ProfileView,
    pub trace: TraceKind,
    pub source: usize,
    pub show_async: bool,
    pub show_breakdown: bool,
    pub hide_period: bool,
    pub heat: super::HeatOptions,
    pub heat_range: Option<super::HeatRange>,
    pub(super) heat_cache: super::heatmap::Cache,
    pub(super) lines: super::percentiles::Lines,
    pub offset: usize,
    frozen: Option<Frozen>,
}
struct Frozen {
    generation: Option<crate::client::ConnectionGeneration>,
    profile: std::sync::Arc<Profile>,
    windows: super::LatencyWindows,
    monitor: std::sync::Arc<Monitor>,
}
impl Inspection {
    pub fn for_panel(view: ProfileView) -> Self {
        Self {
            view,
            show_breakdown: view == ProfileView::Trace,
            trace: if view == ProfileView::Controller {
                TraceKind::Controller
            } else {
                TraceKind::Frame
            },
            ..Default::default()
        }
    }

    pub fn reconcile(&mut self, s: &crate::client::ClientSnapshot) {
        if self.trace == TraceKind::Cycle && s.profile.as_ref().is_some_and(|p| !p.mode.cycles()) {
            self.trace = TraceKind::Frame;
            self.source = 0;
            self.offset = 0;
        }
        if self.frozen.as_ref().is_some_and(|f| {
            f.generation != s.connection_generation
                || Some(f.profile.mode) != s.profile.as_ref().map(|p| p.mode)
        }) {
            self.live();
        }
        if !s.profile.as_ref().is_some_and(|p| p.mode.frames()) {
            self.trigger.arm(self.trigger.threshold);
        }
        if self.view == ProfileView::Overview
            && !self.paused()
            && s.profile.as_ref().is_some_and(|p| p.mode.frames())
            && let Some(selection) = self.trigger.check(&s.monitor)
        {
            self.pin_frame(s, selection);
        }
    }

    pub fn capture_status(&self, mode: super::ProfileMode) -> Option<&'static str> {
        if self.trigger.threshold.is_none() || self.paused() {
            return None;
        }
        Some(if mode.frames() {
            "Spike capture armed"
        } else {
            "Spike capture needs detailed tracing"
        })
    }

    pub fn paused(&self) -> bool {
        self.frozen.is_some()
    }
    pub fn toggle(&mut self, s: &crate::client::ClientSnapshot) {
        self.trigger.arm(self.trigger.threshold);
        self.heat_range = None;
        self.selection = None;
        if self.frozen.take().is_none()
            && let Some(p) = &s.profile
        {
            self.frozen = Some(Frozen {
                generation: s.connection_generation,
                profile: p.clone(),
                windows: s.latency_windows.clone(),
                monitor: s.monitor.clone(),
            })
        }
    }
    pub fn live(&mut self) {
        self.trigger.arm(self.trigger.threshold);
        self.heat_range = None;
        self.selection = None;
        self.frozen = None
    }
    pub fn pin_frame(
        &mut self,
        s: &crate::client::ClientSnapshot,
        selection: super::FrameSelection,
    ) {
        // Keep a previously frozen heatmap and the selected trace on the same snapshot.
        if !self.paused() {
            self.toggle(s);
        }
        self.heat_range = None;
        if let Some(source) = selection.capture.rows.first()
            && let Some(i) = s
                .monitor
                .sources
                .iter()
                .position(|h| h.current.node_id == source.node_id)
        {
            self.source = i;
        }
        self.selection = Some(selection);
    }
    pub fn trace_profile<'a>(&'a self, monitor: &'a Monitor) -> Option<&'a Profile> {
        if let Some(selection) = &self.selection {
            return Some(&selection.capture);
        }
        monitor.capture(self.trace, self.source).1
    }
    pub fn data<'a>(
        &'a self,
        s: &'a crate::client::ClientSnapshot,
    ) -> Option<(&'a Profile, &'a super::LatencyWindows, &'a Monitor)> {
        let p = s.profile.as_deref()?;
        if let Some(f) = &self.frozen
            && f.generation == s.connection_generation
            && f.profile.mode == p.mode
        {
            Some((&f.profile, &f.windows, &f.monitor))
        } else {
            Some((p, &s.latency_windows, &s.monitor))
        }
    }
    pub fn choose(&mut self, view: ProfileView) {
        if view != self.view {
            if self.selection.is_some() {
                self.live();
            }
            self.offset = 0;
            self.source = 0;
            self.view = view;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::{ClientSnapshot, ConnectionGeneration, NodeIdentity, NodeSnapshot};
    use crate::profiling::{Distribution, FrameSummary, ProfileMode, elapsed_counts};
    use egui_kittest::Harness;

    #[test]
    fn frame_and_cycle_collection_are_independent() {
        use ProfileMode::{Cycles, Frames, Latency, Trace};
        for view in [ProfileView::Trace, ProfileView::Controller] {
            assert_eq!(view.collection(None), Frames);
            assert_eq!(view.collection(Some(Latency)), Frames);
            assert_eq!(view.collection(Some(Cycles)), Trace);
            assert_eq!(view.collection(Some(Frames)), Frames);
            assert!(view.available(Trace));
            assert!(!view.available(Cycles));
        }
        assert!(!ProfileView::Scheduling.available(Frames));
        assert_eq!(ProfileView::Scheduling.collection(Some(Frames)), Trace);
        assert!(TraceKind::available(Trace).contains(&TraceKind::Cycle));
        assert!(!TraceKind::available(Frames).contains(&TraceKind::Cycle));
        let mut display = Inspection::for_panel(ProfileView::Trace);
        display.trace = TraceKind::Cycle;
        display.source = 2;
        display.reconcile(&ClientSnapshot {
            profile: Some(
                Profile {
                    mode: Frames,
                    ..Default::default()
                }
                .into(),
            ),
            ..Default::default()
        });
        assert_eq!(display.trace, TraceKind::Frame);
        assert_eq!(display.source, 0);
    }

    fn frame(i: u64) -> Timing {
        let signal = i * 200_000_000;
        Timing {
            name: "WFS to command".into(),
            group: "Latency · classic-wfs · 15".into(),
            role: Role::Frame,
            cycle: i,
            period: 2_000_000,
            nodes: Default::default(),
            node_id: Some(15),
            display_name: None,
            signal,
            start: signal,
            end: signal + 900_000,
            wait: Default::default(),
            gpu: None,
            status: String::new(),
            xruns: 0,
            elapsed: Distribution {
                n: i,
                p50: 900_000,
                p99: 900_000,
                p999: 900_000,
                max: 900_000,
                overflow: 0,
            },
            elapsed_bins: elapsed_counts(std::iter::repeat_n(900_000, i as usize)),
            frame: Some(FrameSummary {
                generation: 1,
                received: i,
                cumulative: true,
                ..Default::default()
            }),
        }
    }

    #[test]
    fn spike_capture_uses_new_receipts_and_an_actual_reference_frame() {
        use crate::profiling::{
            HdrInterval, LatencyWindow, ProfileExport, ProfileSetting, TraceRecord, sections,
        };
        use hdrhistogram::serialization::interval_log::{IntervalLogIterator, LogEntry};
        let mut inspection = Inspection::default();
        let mut window = LatencyWindow::TenSeconds;
        ProfileSetting::Capture.apply(1, "", &mut inspection, &mut window);
        ProfileSetting::Compare.apply(1, "", &mut inspection, &mut window);
        assert!(
            inspection
                .capture_status(ProfileMode::Latency)
                .unwrap()
                .contains("needs")
        );
        let mut camera = frame(5);
        camera.group = "WFS · classic-wfs · 15".into();
        camera.frame.as_mut().unwrap().cumulative = false;
        let mut stage = camera.clone();
        stage.group = "Julia · controller · 20".into();
        stage.name = "reconstruction".into();
        stage.role = Role::Stage;
        stage.frame = None;
        let mut batch = Profile {
            mode: ProfileMode::Frames,
            rows: vec![camera, stage],
            ..Default::default()
        };
        let add = |batch: &mut Profile, sequence: u64, duration: u64, ns: u64| {
            let acquired = sequence * 10_000_000;
            let published = acquired + 1000;
            batch.records.push((
                0,
                TraceRecord::Frame(
                    1,
                    FrameEvent {
                        sequence,
                        acquired,
                        published,
                        received: acquired + duration,
                    },
                ),
            ));
            batch.records.push((
                1,
                TraceRecord::Stage(
                    [1, sequence, published],
                    sequence,
                    [published, published + ns],
                    None,
                ),
            ));
        };
        add(&mut batch, 1, 3_500_000, 88_000);
        add(&mut batch, 2, 500_000, 3_000);
        add(&mut batch, 3, 600_000, 5_000);
        let mut snapshot = ClientSnapshot {
            profile: Some(batch.clone().into()),
            ..Default::default()
        };
        std::sync::Arc::make_mut(&mut snapshot.monitor)
            .history
            .append(&batch);
        inspection.reconcile(&snapshot);
        inspection.reconcile(&snapshot);
        assert!(!inspection.paused());
        batch.records.clear();
        add(&mut batch, 4, 2_000_000, 11_000);
        add(&mut batch, 5, 2_100_000, 14_000);
        std::sync::Arc::make_mut(&mut snapshot.monitor)
            .history
            .append(&batch);
        inspection.reconcile(&snapshot);
        assert!(
            !inspection.paused(),
            "hold the spike until the HDR column arrives"
        );
        let mut latency = frame(5);
        let f = latency.frame.as_mut().unwrap();
        f.late = 2;
        f.intervals.push(HdrInterval {
            start: 1,
            end: 200_000_001,
            timed: 5,
            late: 2,
            missing: 0,
            overflow: 0,
            buckets: Some(
                [
                    (499_968, 1),
                    (599_552, 1),
                    (1_999_872, 1),
                    (2_099_200, 1),
                    (3_499_008, 1),
                ]
                .into(),
            ),
        });
        assert_eq!(latency.heatmap_fields("10 s")[5].value, "40.000%");
        assert_eq!(latency.heatmap_fields("10 s")[4].value, "+1100.00");
        let update = Profile {
            mode: ProfileMode::Frames,
            rows: vec![latency],
            ..Default::default()
        };
        std::sync::Arc::make_mut(&mut snapshot.monitor).update(&update, &[]);
        snapshot.profile = Some(update.into());
        inspection.reconcile(&snapshot);
        assert!(inspection.paused());
        let selection = inspection.selection.as_ref().unwrap();
        assert_eq!(selection.count(), 1);
        assert!(selection.position().contains("#5"));
        let reference = selection.comparison().unwrap();
        assert_eq!(reference.frame, 3);
        let spans = sections(&selection.capture);
        assert_eq!(reference.delta(spans[0].spans.last().unwrap()), "+9.00");
        {
            let mut waterfall = crate::profiling::Waterfall::default();
            waterfall.comparison = Some(reference);
            let mut harness = egui_kittest::Harness::builder()
                .with_size(egui::vec2(960., 660.))
                .build_ui(|ui| waterfall.show(ui, &selection.capture));
            harness.run_steps(3);
        }
        for export in ProfileExport::ALL {
            assert!(export.available(&inspection, &snapshot.monitor));
            assert!(!export.label().is_empty());
            assert!(!export.filename().is_empty());
            let output = export.text(&inspection, &snapshot.monitor).unwrap();
            if export == ProfileExport::Intervals {
                let LogEntry::Interval(i) = IntervalLogIterator::new(output.as_bytes())
                    .next()
                    .unwrap()
                    .unwrap()
                else {
                    panic!()
                };
                assert_eq!(i.tag().unwrap().as_str(), "wfs-1");
                assert_eq!(i.duration().as_millis(), 200);
                assert!(!i.encoded_histogram().is_empty());
            } else {
                let json: serde_json::Value = serde_json::from_str(&output).unwrap();
                let events = json["traceEvents"].as_array().unwrap();
                assert_eq!(events[0]["dur"], 2100.);
                assert_eq!(events.last().unwrap()["dur"], 14.);
            }
        }
        inspection.toggle(&snapshot);
        inspection.reconcile(&snapshot);
        assert!(!inspection.paused());
        assert!(
            inspection
                .capture_status(ProfileMode::Frames)
                .unwrap()
                .contains("armed")
        );
    }

    #[test]
    fn distributions_follow_the_plan_across_updates() {
        let stage = |name: &str, p99| {
            let mut row = frame(100);
            row.role = Role::Stage;
            row.frame = None;
            row.group = "Julia · controller · 18".into();
            row.name = name.into();
            row.start = 0;
            row.elapsed.p99 = p99;
            row
        };
        let mut p = Profile {
            histograms: vec![
                stage("Controller processing", 500),
                stage("Scheduling delay", 1),
                stage("pixel-calibration", 8),
                stage("reconstruction", 90),
            ],
            ..Default::default()
        };
        let order = |p: &Profile| {
            p.distribution_rows()
                .map(|r| r.name.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            order(&p),
            [
                "Scheduling delay",
                "Controller processing",
                "pixel-calibration",
                "reconstruction"
            ]
        );
        let color = p.histograms[2].distribution_color(false, None);
        p.histograms.remove(0);
        p.histograms[1].elapsed.p99 = 1000;
        assert_eq!(p.histograms[1].distribution_color(false, None), color);
        assert_eq!(
            order(&p),
            ["Scheduling delay", "pixel-calibration", "reconstruction"]
        );
    }

    #[test]
    fn trace_curves_use_exact_stage_times_and_independent_windows() {
        use crate::profiling::{LatencyWindow, LineSetting, ProfileSetting, TraceRecord};
        let mut stage = frame(1);
        stage.frame = None;
        stage.role = Role::Stage;
        stage.group = "Julia · controller · 20".into();
        stage.name = "pixel-calibration".into();
        let mut p = Profile {
            mode: ProfileMode::Frames,
            rows: vec![stage],
            ..Default::default()
        };
        let mut m = Monitor::default();
        const S: u64 = 1_000_000_000;
        for t in [1, 2, 51, 52, 61] {
            let end = t * S;
            p.rows[0].end = end;
            p.rows[0].start = end - 1234;
            p.records = vec![(
                0,
                TraceRecord::Stage([1, t, end - 2000], t, [end - 1234, end], None),
            )];
            m.update(&p, &[]);
        }
        let mut view = Inspection::for_panel(ProfileView::Percentiles);
        let mut window = LatencyWindow::default();
        for i in 0..2 {
            let field = ProfileSetting::Line(i, LineSetting::Measurement);
            let (_, names) = field.choices(&view, window, &m, Some(&p));
            let index = names
                .iter()
                .position(|n| n.starts_with("Pixel calibration"))
                .unwrap();
            field.apply(index, &names[index], &mut view, &mut window);
        }
        let lines = m.percentile_lines(&p, None, &view);
        assert_eq!(lines[0].curve.unwrap().samples, 2);
        assert_eq!(lines[1].curve.unwrap().samples, 4);
        assert_eq!(lines[0].curve.unwrap().points[0].1, 1.234);
        assert_ne!(lines[0].color, lines[1].color);
        assert!(lines.iter().all(|line| line.width == 1.8));
        ProfileSetting::Line(1, LineSetting::Width).apply(2, "Thick", &mut view, &mut window);
        let lines = m.percentile_lines(&p, None, &view);
        assert_eq!((lines[0].width, lines[1].width), (1.8, 3.5));
        ProfileSetting::Line(0, LineSetting::Window).apply(2, "Off", &mut view, &mut window);
        let lines = m.percentile_lines(&p, None, &view);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].curve.unwrap().seconds, 60);
        p.rows.clear();
        p.records.clear();
        m.update(&p, &[]);
        assert!(m.percentile_lines(&p, None, &view)[0].curve.is_none());
    }

    #[test]
    fn only_hide_duplicate_totals_for_the_same_source_and_generation() {
        let mut trace = frame(4);
        trace.frame.as_mut().unwrap().cumulative = false;
        let mut source = frame(6);
        let duplicate = |r: &Timing| trace.duplicates_monitor(std::iter::once(r));
        assert!(duplicate(&source));
        source.node_id = Some(16);
        assert!(!duplicate(&source));
        source.node_id = trace.node_id;
        source.frame.as_mut().unwrap().generation += 1;
        assert!(!duplicate(&source));
    }

    #[test]
    fn live_statistics_keep_their_columns_and_chart_origin() {
        for width in [308., 420., 980.] {
            let layout = |i, ns| {
                let mut m = Monitor::default();
                let mut row = frame(i);
                row.elapsed.p50 = ns;
                row.elapsed.max = ns;
                row.frame.as_mut().unwrap().late = i;
                let p = Profile {
                    rows: vec![row],
                    ..Default::default()
                };
                m.update(&p, &[]);
                let mut h = Harness::builder()
                    .with_size(egui::vec2(width, 650.))
                    .build_ui(|ui| {
                        let _ = m.overview(
                            ui,
                            &p,
                            &Inspection::default(),
                            Default::default(),
                            &mut None,
                        );
                    });
                h.run_steps(3);
                ["Latency history", "p99", "Max"].map(|label| {
                    h.output()
                        .shapes
                        .iter()
                        .find_map(|s| match &s.shape {
                            egui::Shape::Text(t) if t.galley.text().starts_with(label) => {
                                Some(t.pos)
                            }
                            _ => None,
                        })
                        .expect(label)
                })
            };
            assert_eq!(layout(999, 999_999), layout(1000, 1_000_000));
            assert_eq!(layout(1, 1), layout(123_456_789, 71_644_177));
        }
    }

    #[test]
    fn opening_views_before_the_first_interval() {
        use egui_kittest::kittest::Queryable;
        let mut monitor = Monitor::default();
        let p = Profile {
            rows: vec![frame(1)],
            ..Default::default()
        };
        {
            let mut h = Harness::builder().build_ui(|ui| {
                monitor.scheduling(ui, false);
                let _ = monitor.overview(
                    ui,
                    &Profile::default(),
                    &Inspection::default(),
                    Default::default(),
                    &mut None,
                );
            });
            h.run_steps(2);
            h.get_by_label("Waiting for PipeWire cycles");
        }
        monitor.update(&p, &[]);
        let mut h = Harness::builder()
            .with_size(egui::vec2(880., 460.))
            .build_ui(|ui| {
                let _ = monitor.overview(
                    ui,
                    &p,
                    &Inspection::default(),
                    Default::default(),
                    &mut None,
                );
            });
        h.run_steps(2);
        h.get_by_label("Latency history");
        assert!(monitor.sources[0].columns.is_empty());
    }

    #[test]
    fn percentile_curves_use_disjoint_hdr_counts_and_stop_at_observed_tails() {
        use egui_kittest::kittest::Queryable;
        let mut m = Monitor::default();
        let mut p = Profile {
            rows: vec![frame(1)],
            ..Default::default()
        };
        m.update(&p, &[]);
        assert!(m.sources[0].percentiles().is_none());
        {
            let mut h = Harness::builder()
                .build_ui(|ui| m.show_percentiles(ui, &p, &Inspection::default()));
            h.run_steps(2);
            h.get_by_label("Percentile curves require HDR intervals from the WFS producer.");
        }
        let interval = |i: u64, ns, timed| super::super::HdrInterval {
            start: i * 200_000_000,
            end: (i + 1) * 200_000_000,
            timed,
            late: 0,
            missing: 0,
            overflow: 0,
            buckets: Some([(ns, timed)].into()),
        };
        p.rows[0].frame.as_mut().unwrap().intervals = vec![interval(0, 900_096, 1)];
        m.update(&p, &[]);
        {
            let mut h = Harness::builder()
                .build_ui(|ui| m.show_percentiles(ui, &p, &Inspection::default()));
            h.run_steps(2);
            h.get_by_label("Waiting for timed frames");
        }
        p.rows[0].frame.as_mut().unwrap().generation += 1;
        p.rows[0].frame.as_mut().unwrap().intervals = vec![interval(1, 900_096, 1000)];
        m.update(&p, &[]);
        assert_eq!(m.sources[0].percentiles().unwrap()[0].samples, 1000);
        p.rows[0]
            .frame
            .as_mut()
            .unwrap()
            .intervals
            .push(interval(52, 945_152, 10));
        m.update(&p, &[]);
        m.update(&p, &[]);
        let [recent, minute] = m.sources[0].percentiles().unwrap();
        assert_eq!((recent.samples, minute.samples), (10, 1010));
        assert!(minute.gaps && recent.gaps);
        assert_eq!(recent.points.last(), Some(&(1., 945.663)));
        assert_eq!(minute.points[128], (2., 900.607));
        assert_eq!(minute.points[192], (3., 945.663));
        let mut harness = Harness::builder()
            .with_size(egui::vec2(880., 460.))
            .build_ui(|ui| m.show_percentiles(ui, &p, &Inspection::default()));
        harness.run_steps(2);
        harness.get_by_label("60 s · n 1010 · gaps");
        harness.hover_at(egui::pos2(350., 180.));
        harness.run_steps(4);
    }

    #[test]
    fn display_names_identify_the_measured_interval_without_changing_keys() {
        let mut row = frame(5);
        assert_eq!(row.source_name(), "classic-wfs");
        row.role = Role::FramePhase;
        for (raw, label) in [
            ("Ready to publication", "Frame ready to WFS publication"),
            (
                "Acquisition to publication",
                "Frame ready to WFS publication",
            ),
            (
                "Publication to receipt",
                "WFS publication to command receipt",
            ),
        ] {
            row.name = raw.to_owned();
            assert_eq!(row.label(), label);
            assert!(row.measurement().contains("final WFS block"));
            assert_eq!(row.name, raw);
        }
        row.group = "Julia · control · camera · 20".into();
        assert_eq!(row.source_name(), "control · camera · Julia FilterGraphs");
        row.group = "Driver 15".into();
        row.role = Role::Driver;
        assert!(row.measurement().contains("graph completion"));
        row.role = Role::Async;
        assert!(row.measurement().contains("previous activation"));
    }

    #[test]
    fn ambiguous_publications_stay_separate_and_old_frames_expire() {
        use crate::profiling::{HdrInterval, TraceRecord};
        let mut latency = frame(1);
        latency.frame.as_mut().unwrap().intervals = vec![HdrInterval {
            start: 100,
            end: 10_000,
            timed: 1,
            late: 0,
            missing: 0,
            overflow: 0,
            buckets: Some([(600, 1)].into()),
        }];
        let mut camera = latency.clone();
        camera.group = "WFS · classic-wfs · 15".into();
        camera.frame = Some(FrameSummary {
            generation: 1,
            ..Default::default()
        });
        let mut controller = camera.clone();
        controller.group = "FGN · control · 22".into();
        controller.role = Role::Stage;
        controller.frame = None;
        let event = TraceRecord::Frame(
            1,
            FrameEvent {
                sequence: 1,
                acquired: 200,
                published: 300,
                received: 800,
            },
        );
        let mut p = Profile {
            mode: ProfileMode::Trace,
            rows: vec![latency, camera, controller],
            records: vec![
                (1, event.clone()),
                (2, TraceRecord::Stage([1, 1, 300], 4, [400, 500], None)),
            ],
            ..Default::default()
        };
        let mut m = Monitor::default();
        m.update(&p, &[]);
        let pick =
            |m: &Monitor| m.select_frames(&m.sources[0], 100, 10_000, 0..=0, Default::default());
        let pinned = pick(&m).unwrap();
        assert!(pinned.status().contains("No matched PipeWire activation"));
        assert_eq!(pinned.capture.rows.len(), 5);
        p.rows[1].group = "WFS · second · 21".into();
        p.rows[1].node_id = Some(21);
        p.records = vec![(1, event)];
        m.update(&p, &[]);
        assert_eq!(pick(&m).unwrap().capture.rows.len(), 3);
        for _ in 0..320 {
            m.history.append(&p);
        }
        assert!(pick(&m).is_none());
        assert_eq!(pinned.capture.rows.len(), 5);
    }

    #[test]
    fn heatmap_click_pins_only_matching_invocations_and_device_events() {
        use crate::profiling::{
            AlgorithmNode, AlgorithmSpan, HdrInterval, Replay, TraceRecord, sections,
        };
        use egui_kittest::kittest::Queryable;
        let mut latency = frame(5);
        latency.frame.as_mut().unwrap().intervals = vec![
            HdrInterval {
                start: 200_000_000,
                end: 400_000_000,
                timed: 2,
                late: 0,
                missing: 0,
                overflow: 0,
                buckets: Some([(900_096, 1), (945_152, 1)].into()),
            },
            HdrInterval {
                start: 400_000_000,
                end: 600_000_000,
                timed: 3,
                late: 0,
                missing: 0,
                overflow: 0,
                buckets: Some([(901_120, 3)].into()),
            },
        ];
        let mut root = frame(5);
        root.group = "WFS · classic-wfs · 15".into();
        root.frame.as_mut().unwrap().cumulative = false;
        let mut stage = root.clone();
        stage.group = "Julia · Controller · 20".into();
        stage.node_id = Some(20);
        stage.frame = None;
        stage.name = "Captured graph".into();
        stage.nodes = vec![AlgorithmNode {
            name: "Reconstruction".into(),
            algorithm: "MVM".into(),
        }]
        .into();
        stage.role = Role::Stage;
        let event = |sequence, acquired, latency| {
            TraceRecord::Frame(
                1,
                FrameEvent {
                    sequence,
                    acquired,
                    published: acquired + 10_000,
                    received: acquired + latency,
                },
            )
        };
        let mut p = Profile {
            mode: ProfileMode::Frames,
            rows: vec![latency, root, stage],
            records: vec![
                (1, event(4, 210_000_000, 900_100)),
                (1, event(5, 220_000_000, 945_200)),
                (1, event(6, 450_000_000, 901_200)),
            ],
            ..Default::default()
        };
        let mut monitor = Monitor::default();
        monitor.update(&Profile::decode(&p.encode().unwrap()).unwrap(), &[]);
        let key = [1, 5, 220_010_000];
        let times = [220_100_000, 220_900_000];
        let replay = Replay {
            ns: 600_000,
            algorithms: vec![AlgorithmSpan {
                first: 0,
                limit: 1,
                start: 20,
                end: 556_000,
                ..Default::default()
            }],
            ..Default::default()
        };
        p.rows[2].gpu = Some(replay.clone());
        p.records = vec![
            (2, TraceRecord::Stage([2, 5, key[2]], 8, times, None)),
            (2, TraceRecord::Stage([1, 5, key[2] + 1], 8, times, None)),
            (
                2,
                TraceRecord::Activation(key, 9, [220_020_000, 220_055_000]),
            ),
            (2, TraceRecord::Stage(key, 9, times, Some(Box::new(replay)))),
        ];
        monitor.update(&Profile::decode(&p.encode().unwrap()).unwrap(), &[]);
        let mut display = Inspection::default();
        let field = super::super::HeatSetting::AddTrace;
        let (_, choices) = field.choices(&display.heat, &monitor, Some(&p));
        for (index, name) in choices.iter().enumerate().skip(2) {
            field.apply(&mut display.heat, index, name);
            let charts = display.heat_charts(&monitor, &p, 0);
            let chart = &charts[index - 1];
            assert!(chart.traced);
            assert_eq!(chart.map.columns[0].start, charts[0].map.columns[0].start);
            let count = chart.map.columns[0].timed();
            let phase = name.starts_with("Frame ready") || name.starts_with("WFS publication");
            assert_eq!(count, if phase { 2 } else { 1 }, "{name}");
            let bin = chart.map.columns[0]
                .counts(display.heat_bin(index - 1))
                .last()
                .unwrap()
                .0;
            let pick = monitor
                .select_chart(
                    chart,
                    200_000_000,
                    400_000_000,
                    bin..=bin,
                    display.heat_bin(index - 1),
                )
                .unwrap();
            assert_eq!(pick.capture.rows[0].cycle, 5);
            display.selection = Some(pick);
            let mark = chart
                .frame_marker(&monitor, &p, &display, display.heat_bin(index - 1))
                .unwrap();
            assert_eq!(mark.received, 220_945_200);
            assert_eq!(mark.bins, [bin], "{name}");
        }
        assert!(choices.len() >= 8);
        let charts = display.heat_charts(&monitor, &p, 0);
        assert_eq!(charts.len(), choices.len() - 1);
        let labels = || {
            charts
                .iter()
                .map(|c| {
                    c.frame_marker(&monitor, &p, &display, Default::default())
                        .unwrap()
                        .label
                })
                .collect::<Vec<_>>()
        };
        let values = labels();
        for us in [
            "945.200", "10.000", "935.200", "35.000", "800.000", "600.000", "555.980",
        ] {
            assert!(
                values.contains(&format!("Frame #5 · {us} µs")),
                "{values:?}"
            );
        }
        super::super::HeatSetting::RemoveTrace(1).apply(&mut display.heat, 0, "");
        assert_eq!(display.heat_charts(&monitor, &p, 0)[1].name, charts[2].name);
        let live = monitor.capture(TraceKind::Frame, 0).1.unwrap();
        assert_eq!(live.rows[0].cycle, 5);
        assert_eq!(live.rows[3].role, Role::Follower);
        assert!(live.rows[4].gpu.is_some());
        let pick = |lo, hi, bin| {
            monitor.select_frames(&monitor.sources[0], lo, hi, bin..=bin, Default::default())
        };
        assert!(pick(0, 220_945_200, 19).is_none());
        assert_eq!(pick(0, 220_945_200, 18).unwrap().count(), 1);
        let mut selected = pick(200_000_000, 400_000_000, 18).unwrap();
        assert_eq!(selected.count(), 2);
        assert_eq!(selected.capture.mode, ProfileMode::Frames);
        let fields = selected.fields();
        assert_eq!(live.parents, selected.capture.parents);
        assert_eq!(
            fields[4..]
                .iter()
                .map(|f| f.value.as_str())
                .collect::<Vec<_>>(),
            ["1054.80", "800.00", "0.00", "45.20"]
        );
        let tree = sections(&selected.capture);
        assert_eq!(tree.len(), 1);
        let spans = &tree[0].spans;
        assert_eq!(spans.len(), 8);
        assert_eq!(spans[0].row.cycle, 5);
        assert_eq!(spans[4].interval(), (220_020_000, 220_055_000));
        assert_eq!(spans[5].parent, Some(3));
        assert_eq!(spans[6].parent, Some(5));
        assert_eq!(spans[7].parent, Some(6));
        assert_eq!(spans[7].name(), "Reconstruction");
        assert_eq!(spans[7].interval(), (20, 556_000));
        selected.select(1);
        assert_eq!(selected.capture.rows.len(), 3);
        assert!(selected.fields()[5..].iter().all(|f| f.value == "—"));
        assert!(selected.status().contains("WFS phases only"));
        display.selection = Some(selected);
        for chart in &charts {
            let mark = chart
                .frame_marker(&monitor, &p, &display, Default::default())
                .unwrap();
            assert_eq!(mark.received, 210_900_100);
            if chart.name.starts_with("Scheduling") || chart.name.contains("Captured graph") {
                assert!(mark.bins.is_empty());
                assert_eq!(mark.label, "Frame #4 · No matching trace");
            }
        }
        let snapshot = ClientSnapshot {
            profile: Some(p.clone().into()),
            monitor: monitor.into(),
            ..Default::default()
        };
        let graph = crate::graph_panel::GraphPanel::default();
        let mut h = Harness::builder()
            .with_size(egui::vec2(1080., 600.))
            .build_ui_state(
                |ui,
                 (panel, view, s, settings): &mut (
                    crate::graph_panel::GraphPanel,
                    ProfileView,
                    ClientSnapshot,
                    bool,
                )| {
                    if *settings {
                        panel.profiler_settings(ui, s, &mut Vec::new(), *view);
                    } else {
                        panel.show_profiler(ui, s, *view);
                    }
                },
                (graph, ProfileView::Overview, snapshot, false),
            );
        h.run_steps(3);
        let pos = h
            .output()
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Rect(r)
                    if r.rect.width() < 4. && (8. ..14.).contains(&r.rect.height()) =>
                {
                    Some(r.rect.center())
                }
                _ => None,
            })
            .unwrap();
        h.event(egui::Event::PointerMoved(pos));
        for pressed in [true, false] {
            h.event(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            });
            h.run_steps(2);
        }
        h.get_by_label_contains("Frame #5 · 1 of 2");
        h.get_by_label_contains("Frame #5 · 945.200 µs");
        crate::export::set_available(&h.ctx);
        h.set_size(egui::vec2(1080., 1200.));
        h.state_mut().3 = true;
        h.run_steps(3);
        h.get_by_label("Export Frame trace").click();
        h.run_steps(3);
        let (name, text) = crate::export::take_text(&h.ctx).unwrap();
        assert_eq!(name, "frame.json");
        let json: serde_json::Value = serde_json::from_str(&text).unwrap();
        let gpu = json["traceEvents"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| &e["args"])
            .find(|a| a["cuda_duration_ns"] == 600_000)
            .unwrap();
        assert_eq!(gpu["frame"], 5);
        assert_eq!(gpu["cuda_offsets_ns"][0][1], 20);
        assert_eq!(gpu["cuda_offsets_ns"][0][2], 556_000);
        h.get_by_label("Compare with median frame").click();
        h.run_steps(3);
        h.state_mut().3 = false;
        h.set_size(egui::vec2(1080., 600.));
        h.run_steps(3);
        h.get_by_label("No reference");
        h.get_by_label("Overlap · µs");
        h.get_by_label("Next").click();
        h.run_steps(3);
        h.get_by_label_contains("Frame #4 · 2 of 2");
        h.get_by_label_contains("Frame #4 · 900.100 µs");
        h.get_by_label("Previous").click();
        h.run_steps(3);
        h.get_by_label("Clear frame").click();
        h.run_steps(3);
        h.get_by_label("Latency history");
        h.get_by_label("Resume").click();
        h.run_steps(3);
        h.get_by_label("Freeze");
        h.get_by_label("Latency history");
        h.state_mut().1 = ProfileView::Overview;
        h.state_mut().3 = true;
        h.run_steps(3);
        h.get_by_label("Side histogram").click();
        h.run_steps(2);
        h.state_mut().3 = false;
        h.run_steps(3);
        let bar = h
            .output()
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Rect(r) if r.fill == egui::Color32::from_rgb(77, 139, 221) => {
                    Some(r.rect.center())
                }
                _ => None,
            })
            .unwrap();
        h.event(egui::Event::PointerMoved(bar));
        for pressed in [true, false] {
            h.event(egui::Event::PointerButton {
                pos: bar,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            });
            h.run_steps(2);
        }
        h.get_by_label_contains("Frame #5 · 1 of 3 traced · 5 recorded");
        h.get_by_label("Next").click();
        h.run_steps(3);
        h.get_by_label_contains("Frame #6 · 2 of 3");
        p.records = vec![p.records[3].clone(); 4096];
        let reduced = Profile::decode(&p.encode().unwrap()).unwrap();
        assert_eq!(reduced.omitted, 4096);
        assert!(reduced.records.is_empty());
        p.records = vec![(9, event(1, 100, 200))];
        assert!(Profile::decode(&p.encode().unwrap()).is_err());
    }

    #[test]
    fn heatmap_overlays_pool_hdr_counts_and_reset_on_gaps() {
        use super::super::{HdrInterval, HeatRange, HeatSetting as H};
        let mut p = Profile {
            rows: vec![frame(40)],
            ..Default::default()
        };
        let interval = |i: u64, timed, value| HdrInterval {
            start: i * 200_000_000,
            end: (i + 1) * 200_000_000,
            timed,
            late: 0,
            missing: 0,
            overflow: 0,
            buckets: Some([(value, timed)].into()),
        };
        p.rows[0].frame.as_mut().unwrap().intervals = vec![
            interval(1, 99, 900_096),
            interval(2, 2, 950_272),
            interval(3, 100, 900_096),
            interval(4, 100, 900_096),
            interval(5, 100, 900_096),
            interval(6, 100, 900_096),
            interval(8, 2, 950_272),
        ];
        let mut monitor = Monitor::default();
        monitor.update(&p, &[]);
        let mut display = Inspection::default();
        let chart = display.heat_charts(&monitor, &p, 0).remove(0);
        assert!(std::sync::Arc::ptr_eq(
            &chart,
            &display.heat_charts(&monitor, &p, 0)[0]
        ));
        assert_eq!(chart.lines[1].values[0], None);
        assert_eq!(chart.lines[1].values[2], Some(900.607));
        assert_eq!(chart.rates[2], Some(500.));
        assert_eq!(chart.rates[6], None);
        H::Window(1).apply(&mut display.heat, 1, "1 s");
        H::Add.apply(&mut display.heat, 6, "Max");
        let chart = display.heat_charts(&monitor, &p, 0).remove(0);
        assert!(chart.lines[2].maximum);
        assert_eq!(chart.lines[1].values[1], Some(950.783));
        assert_eq!(chart.lines[1].values[5], Some(900.607));
        assert_eq!(&chart.lines[1].values[6..], &[None, None]);
        let range = HeatRange {
            start: 200_000_000,
            end: 600_000_000,
        };
        assert!(
            chart
                .summary(range)
                .starts_with("n 101   p50 900.61   p99 950.78")
        );
        assert!(
            chart
                .cursor_summary(range)
                .starts_with("Max ~  950.78 µs   p99  950.78 µs   n  101")
        );
        let gap = &chart.map.columns[6];
        assert_eq!(
            chart.cursor_summary(HeatRange {
                start: gap.start,
                end: gap.end
            }),
            "Interval detail unavailable"
        );
        assert!(
            chart
                .cursor_summary(HeatRange {
                    start: range.start,
                    end: gap.end
                })
                .contains("partial")
        );
        H::HidePercentiles.apply(&mut display.heat, 1, "On");
        assert!(display.heat_charts(&monitor, &p, 0)[0].lines.is_empty());
        H::HidePercentiles.apply(&mut display.heat, 0, "Off");
        assert_eq!(
            display.heat_charts(&monitor, &p, 0)[0].lines[1].values,
            chart.lines[1].values
        );
        H::Remove(1).apply(&mut display.heat, 0, "");
        assert_eq!(display.heat_charts(&monitor, &p, 0)[0].lines.len(), 2);
    }
    #[test]
    fn direct_intervals_survive_repeated_snapshots_gaps_and_rebinning() {
        use egui_kittest::kittest::Queryable;
        let mut m = Monitor::default();
        let mut p = Profile {
            rows: vec![frame(10)],
            ..Default::default()
        };
        let interval = |i: u64| super::super::HdrInterval {
            start: i * 200_000_000,
            end: (i + 1) * 200_000_000,
            timed: 5,
            late: 0,
            missing: 0,
            overflow: 0,
            buckets: Some([(900_096, 1), (945_152, 2), (950_272, 2)].into()),
        };
        p.rows[0].frame.as_mut().unwrap().intervals = vec![interval(1), interval(2)];
        m.update(&p, &[]);
        m.update(&p, &[]);
        let h = &m.sources[0];
        assert_eq!(h.columns.len(), 2);
        assert_eq!(h.seconds_ago(400_000_000), 0.2);
        let mut width = BinWidth::default();
        assert_eq!(width.micros(), 50);
        let counts = |w| h.columns[0].counts(w).collect::<Vec<_>>();
        assert_eq!(counts(width), [(18, 3), (19, 2)]);
        assert_eq!(counts(width.next_width()), [(9, 5)]);
        for _ in BinWidth::ALL {
            let axis = h.axis(width);
            for (k, _) in counts(width) {
                assert_eq!(axis.bin_at((axis.edge(k) + axis.edge(k + 1)) / 2.), k);
            }
            width = width.next_width();
        }
        assert_eq!(width.micros(), 50);
        let mut harness = Harness::builder()
            .with_size(egui::vec2(1080., 600.))
            .build_ui(|ui| {
                let mut display = Inspection::default();
                display.heat.side = true;
                let _ = m.overview(ui, &p, &display, Default::default(), &mut None);
            });
        harness.run_steps(2);
        // The two bins appear twice in the history, once in the side histogram.
        let mut cells = Vec::new();
        let mut bars = Vec::new();
        for shape in &harness.output().shapes {
            if let egui::Shape::Rect(r) = &shape.shape {
                if r.fill == egui::Color32::from_rgb(77, 139, 221) {
                    bars.push(r.rect);
                } else if r.rect.width() < 4. && (8. ..14.).contains(&r.rect.height()) {
                    cells.push(r.rect);
                }
            }
        }
        assert_eq!(bars.len(), 2);
        assert_eq!(cells.len(), 4);
        assert!(bars[0].width() > bars[1].width());
        assert!((bars[0].center().y - cells[0].center().y).abs() < 0.1);
        for (rect, expected) in [
            (cells[0], "s ago"),
            (bars[0], "observations in visible intervals"),
        ] {
            harness.event(egui::Event::PointerMoved(rect.center()));
            harness.run_steps(2);
            harness.get_by_label_contains(expected);
        }
        harness.set_size(egui::vec2(1080., 1000.));
        harness.run_steps(3);
        harness.event(egui::Event::PointerGone);
        harness.run_steps(2);
        assert!(
            harness
                .get_by_label_contains("Enable Detailed tracing in Settings")
                .rect()
                .top()
                > 930.
        );
        assert_eq!(h.columns[0].timed(), 5);
        drop(harness);
        // Hover the bottom chart. Both plots must show the same guide, even
        // with different bin widths, and discard it on pointer exit.
        let mut display = Inspection::default();
        use super::super::HeatSetting as H;
        H::AddTrace.apply(&mut display.heat, 1, "WFS to command");
        display.next_heat_bin(1);
        let mut paired = Harness::builder()
            .with_size(egui::vec2(1080., 900.))
            .build_ui(|ui| {
                let _ = m.overview(ui, &p, &display, Default::default(), &mut None);
            });
        paired.run_steps(3);
        let cell = paired
            .output()
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Rect(r)
                    if r.rect.width() > 2. && r.rect.width() < 4. && r.rect.height() > 2. =>
                {
                    Some(r.rect.center())
                }
                _ => None,
            })
            .max_by(|a, b| a.y.total_cmp(&b.y))
            .unwrap();
        assert!(cell.y > 450.);
        paired.event(egui::Event::PointerMoved(cell));
        paired.run_steps(2);
        let guides = |output: &egui::FullOutput| {
            let mut charts = [false; 2];
            for shape in &output.shapes {
                if let egui::Shape::LineSegment { points: [a, b], .. } = &shape.shape
                    && (a.x - cell.x).abs() < 0.2
                    && a.x == b.x
                    && (b.y - a.y - 3.).abs() < 0.2
                {
                    charts[usize::from(a.y > 450.)] = true;
                }
            }
            charts
        };
        assert_eq!(guides(paired.output()), [true, true]);
        paired.event(egui::Event::PointerGone);
        paired.run_steps(2);
        assert_eq!(guides(paired.output()), [false, false]);
        drop(paired);
        p.rows[0] = frame(15);
        let f = p.rows[0].frame.as_mut().unwrap();
        f.intervals = vec![interval(2), interval(3)];
        m.update(&p, &[]);
        assert_eq!(m.sources[0].columns.len(), 3);
        p.rows[0].frame.as_mut().unwrap().intervals = vec![interval(5)];
        m.update(&p, &[]);
        assert!(m.sources[0].columns[3].is_gap());
        p.rows[0].frame.as_mut().unwrap().generation = 2;
        m.update(&p, &[]);
        assert_eq!(m.sources[0].columns.len(), 1);
    }

    #[test]
    fn heatmap_differences_disjoint_intervals_and_stops_at_resets() {
        let mut m = Monitor::default();
        let mut p = Profile {
            rows: vec![frame(1)],
            ..Default::default()
        };
        for i in 1..=330 {
            p.rows[0] = frame(i);
            m.update(&p, &[]);
        }
        m.update(&p, &[]);
        let h = &m.sources[0];
        assert_eq!(h.columns.len(), 300);
        assert!(h.columns.iter().all(|c| c.bins.iter().sum::<u64>() == 1));
        assert_eq!(h.seconds_ago(h.columns.front().unwrap().start), 60.);
        p.rows[0] = frame(340);
        p.rows[0].frame.as_mut().unwrap().late = 1;
        m.update(&p, &[]);
        assert_eq!(m.sources[0].columns.back().unwrap().late, 1);
        for width in [360., 1080.] {
            let mut harness = Harness::builder()
                .with_size(egui::vec2(width, 520.))
                .build_ui(|ui| {
                    let _ = m.overview(
                        ui,
                        &p,
                        &Inspection::default(),
                        Default::default(),
                        &mut None,
                    );
                });
            harness.run_steps(2);
        }
        p.rows[0].frame.as_mut().unwrap().generation = 2;
        m.update(&p, &[]);
        assert!(m.sources[0].columns.is_empty());
        let mut prior = frame(2);
        prior.elapsed_bins = elapsed_counts([4, 5].into_iter());
        assert!(Column::between(&prior, &frame(3)).is_none());
    }

    #[test]
    fn incomplete_cycle_keeps_position_but_never_inherits_a_new_duration() {
        let mut s = frame(4);
        s.frame = None;
        s.role = Role::Follower;
        s.group = "Driver 15".into();
        s.name = "Controller".into();
        s.start += 40_000;
        let mut d = s.clone();
        d.name = "classic-wfs".into();
        d.display_name = Some("classic-wfs".into());
        d.role = Role::Driver;
        d.start = d.signal;
        let mut a = s.clone();
        a.role = Role::Async;
        let mut p = Profile {
            mode: ProfileMode::Cycles,
            rows: vec![a, s, d],
            ..Default::default()
        };
        let mut m = Monitor::default();
        m.update(&p, &[]);
        assert_eq!(m.driver_label("Driver 15"), "classic-wfs");
        p.rows[1].status = "Ready".into();
        p.rows[1].cycle += 1;
        p.rows[1].start = 0;
        p.rows[1].end = 0;
        p.rows[1].signal = 0;
        m.update(&p, &[]);
        assert_eq!(
            m.schedule.iter().map(|r| r.role).collect::<Vec<_>>(),
            [Role::Driver, Role::Follower, Role::Async]
        );
        assert_eq!(m.schedule[1].last, Some((4, 40_000, 860_000)));
        assert_eq!(m.schedule[1].status_text(), "Ready · last #4");
        for (expanded, width) in [(false, 1160.), (false, 650.), (true, 490.), (true, 328.)] {
            let mut h = Harness::builder()
                .with_size(egui::vec2(width, 450.))
                .build_ui_state(|ui, b: &mut bool| m.scheduling(ui, *b), expanded);
            h.run_steps(2);
            for (label, minimum) in [("State", 800.), ("Xruns", 620.), ("Work p99", 470.)] {
                assert_eq!(
                    h.output()
                        .shapes
                        .iter()
                        .any(|s| matches!(&s.shape,egui::Shape::Text(t) if t.galley.text()==label)),
                    width >= minimum,
                    "{width} {label}"
                );
            }
            for label in ["40.00", "860.00"] {
                assert!(h.output().shapes.iter().any(|shape| matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text() == label && text.pos.x+text.galley.rect.width() <= width)));
            }
        }
        m.update(
            &p,
            &[NodeSnapshot {
                identity: Some(NodeIdentity::with_object_serial(
                    ConnectionGeneration(1),
                    15,
                    Some(22),
                )),
                ..Default::default()
            }],
        );
        assert_eq!(m.schedule[1].last, None);
        assert_eq!(m.schedule[1].status_text(), "Ready");
    }

    #[test]
    fn capture_is_scoped_to_one_observation_and_freeze_holds_it() {
        let mut r = frame(5);
        let f = r.frame.as_mut().unwrap();
        f.cumulative = false;
        f.late = 1;
        f.last_late = Some(FrameEvent {
            sequence: 4,
            acquired: 100,
            published: 400,
            received: 2_100_100,
        });
        let mut stage = r.clone();
        stage.frame = None;
        stage.role = Role::Stage;
        stage.group = "FGN".into();
        let mut old = stage.clone();
        old.cycle -= 1;
        let mut driver = old.clone();
        driver.role = Role::Driver;
        driver.group = "Driver 15".into();
        let p = Profile {
            rows: vec![r, stage, old, driver],
            mode: ProfileMode::Trace,
            ..Default::default()
        };
        let mut decoded = Profile::decode(&serde_json::to_vec(&p).unwrap()).unwrap();
        let mut m = Monitor::default();
        m.update(&decoded, &[]);
        // The same choices back the terminal and egui settings pickers.
        for view in ProfileView::ALL {
            let mut inspection = Inspection::for_panel(view);
            let mut window = super::super::LatencyWindow::default();
            for field in inspection.settings() {
                if field.adds_line() || field.removes_line() {
                    continue;
                }
                let (_, choices) = field.choices(&inspection, window, &m, Some(&decoded));
                assert!(!choices.is_empty());
                for (i, name) in choices.iter().enumerate() {
                    field.apply(i, name, &mut inspection, &mut window);
                    let (selected, labels) = field.choices(&inspection, window, &m, Some(&decoded));
                    assert_eq!(selected, i);
                    assert_eq!(&labels[selected], name);
                }
            }
        }
        for kind in TraceKind::ALL {
            assert!(!kind.label().is_empty());
            let t = m.traces(kind).next().unwrap();
            assert!(t.rows.iter().all(|r| r.cycle == t.rows[0].cycle));
            if kind == TraceKind::OverPeriod {
                assert_eq!(t.rows.len(), 3);
                assert_eq!(t.rows[0].cycle, 4);
                assert_eq!(t.rows[1].end, t.rows[2].start);
                assert_eq!(t.rows[2].end - t.rows[0].start, 2_100_000);
            } else {
                assert_eq!(t.rows.len(), 1)
            }
        }
        decoded.rows[0]
            .frame
            .as_mut()
            .unwrap()
            .last_late
            .as_mut()
            .unwrap()
            .sequence = 6;
        assert!(Profile::decode(&serde_json::to_vec(&decoded).unwrap()).is_err());
        let mut s = ClientSnapshot {
            profile: Some(p.into()),
            monitor: m.into(),
            ..Default::default()
        };
        let mut v = Inspection::default();
        v.choose(ProfileView::Trace);
        v.toggle(&s);
        assert!(v.paused());
        std::sync::Arc::make_mut(&mut s.monitor).reset_detail();
        assert_eq!(
            v.data(&s).unwrap().2.traces(TraceKind::OverPeriod).count(),
            1
        );
        v.live();
        assert_eq!(
            v.data(&s).unwrap().2.traces(TraceKind::OverPeriod).count(),
            0
        );
    }

    #[test]
    fn removing_one_percentile_trace_preserves_the_others() {
        use crate::profiling::{LatencyWindow, ProfileSetting, TraceRecord};
        let mut p = Profile {
            mode: ProfileMode::Frames,
            ..Default::default()
        };
        for (i, name) in ["calibration", "centroids", "reconstruction"]
            .into_iter()
            .enumerate()
        {
            let mut stage = frame(1);
            stage.frame = None;
            stage.role = Role::Stage;
            stage.name = name.into();
            stage.start = 100;
            stage.end = 1100 + i as u64;
            for t in 1..=3 {
                p.records.push((
                    i,
                    TraceRecord::Stage([1, t, 90], t, [stage.start, stage.end], None),
                ));
            }
            p.rows.push(stage);
        }
        let mut m = Monitor::default();
        m.update(&p, &[]);
        let mut view = Inspection::for_panel(ProfileView::Percentiles);
        let mut window = LatencyWindow::default();
        let add = ProfileSetting::AddTrace;
        let (_, names) = add.choices(&view, window, &m, Some(&p));
        for title in ["Calibration", "Centroids", "Reconstruction"] {
            let i = names.iter().position(|s| s.starts_with(title)).unwrap();
            add.apply(i, &names[i], &mut view, &mut window);
        }
        let lines = m.percentile_lines(&p, None, &view);
        assert_eq!(lines.len(), 5);
        let color = lines[4].color;
        assert_ne!(lines[3].color, color);
        ProfileSetting::RemoveTrace(3).apply(0, "", &mut view, &mut window);
        let lines = m.percentile_lines(&p, None, &view);
        assert_eq!(lines[3].color, color);
        assert!(lines[3].name.starts_with("Reconstruction"));
        assert_eq!(lines[3].curve.unwrap().samples, 3);
        for _ in 0..4 {
            ProfileSetting::RemoveTrace(0).apply(0, "", &mut view, &mut window);
        }
        assert!(m.percentile_lines(&p, None, &view).is_empty());
        add.apply(1, &names[1], &mut view, &mut window);
        assert_eq!(
            m.percentile_lines(&p, None, &view)[0].name,
            "WFS to command"
        );
    }
}
