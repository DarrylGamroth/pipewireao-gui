//! Detailed records reference the timing dictionary in their own snapshot.
//! Producer timestamps are never inferred from the order of profiler batches.
use super::{BinWidth, FrameEvent, Heatmap, Profile, Replay, Role, Timing, TimingField, us};
use serde::{Deserialize, Serialize};
use std::{collections::VecDeque, sync::Arc};

/// The three words in an acquisition marker are generation, sequence and Header PTS.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum TraceRecord {
    Frame(u64, FrameEvent),
    Activation([u64; 3], u64, [u64; 2]),
    Stage([u64; 3], u64, [u64; 2], Option<Box<Replay>>),
}

impl TraceRecord {
    pub(super) fn valid(&self, row: &Timing) -> bool {
        row.node_id.is_some()
            && match self {
                Self::Frame(g, e) => {
                    row.role == Role::Frame
                        && row
                            .frame
                            .as_ref()
                            .is_some_and(|f| !f.cumulative && f.generation == *g)
                        && e.sequence > 0
                        && e.acquired > 0
                        && e.acquired <= e.published
                        && e.published <= e.received
                }
                Self::Activation([g, s, p], call, [a, b]) => {
                    row.role == Role::Stage
                        && *g > 0
                        && *s > 0
                        && *p > 0
                        && *call > 0
                        && *a > 0
                        && a <= b
                }
                Self::Stage([g, s, p], call, [a, b], gpu) => {
                    row.role == Role::Stage
                        && *g > 0
                        && *s > 0
                        && *p > 0
                        && *call > 0
                        && *a >= *p
                        && a <= b
                        && gpu.as_ref().is_none_or(|r| {
                            r.ns <= 10_000_000_000
                                && r.valid_algorithms(row.nodes.len(), b.saturating_sub(*a))
                        })
                }
            }
    }
}

#[derive(Clone, Debug, Default)]
pub(super) struct History {
    pub(super) batches: VecDeque<Arc<Profile>>,
    records: usize,
}
impl History {
    pub(super) fn append(&mut self, p: &Profile) {
        if p.records.is_empty() {
            return;
        }
        // One shared dictionary per observer update, independent of render rate.
        let mut batch = p.clone();
        batch.histograms.clear();
        for r in &mut batch.rows {
            r.elapsed_bins = Vec::new();
            r.elapsed = Default::default();
            r.wait = Default::default();
            r.gpu = None;
            if let Some(f) = &mut r.frame {
                f.intervals = Vec::new();
                f.windows = None;
                f.peaks = Vec::new();
            }
        }
        self.records += batch.records.len();
        self.batches.push_back(Arc::new(batch));
        while self.batches.len() > 320 || self.records > 500_000 {
            self.records -= self.batches.pop_front().unwrap().records.len();
        }
    }

    // Producers can publish the two halves of a frame in adjacent updates.
    // Bound the live join independently of the much longer heatmap history.
    pub(super) fn latest_frame(&self, root: &Timing, mode: super::ProfileMode) -> Option<Profile> {
        let generation = root.frame.as_ref()?.generation;
        let recent = self.entries(3);
        let stages: std::collections::HashSet<_> = recent
            .clone()
            .filter_map(|(_, record)| {
                if let TraceRecord::Stage(key, ..) = record {
                    Some(*key)
                } else {
                    None
                }
            })
            .collect();
        let event = recent
            .clone()
            .filter_map(|(row, record)| {
                let TraceRecord::Frame(g, e) = record else {
                    return None;
                };
                (*g == generation
                    && row.group == root.group
                    && row.node_id == root.node_id
                    && stages.contains(&[*g, e.sequence, e.published]))
                .then_some(*e)
            })
            .max_by_key(|e| e.received)?;
        let capture = correlate(recent, root, mode, generation, event);
        capture
            .rows
            .iter()
            .any(|r| r.role == Role::Stage)
            .then_some(capture)
    }

    pub(super) fn entries(
        &self,
        limit: usize,
    ) -> impl Iterator<Item = (&Timing, &TraceRecord)> + Clone {
        self.batches
            .iter()
            .skip(self.batches.len().saturating_sub(limit))
            .flat_map(|p| {
                p.records
                    .iter()
                    .filter_map(|(i, e)| Some((p.rows.get(*i)?, e)))
            })
    }
}

#[derive(Debug, Clone)]
pub struct FrameSelection {
    history: History,
    frames: Vec<(Arc<Profile>, usize)>,
    observations: u64,
    band: String,
    pub index: usize,
    pub capture: Profile,
    reference: std::sync::OnceLock<Option<Arc<super::Comparison>>>,
}

#[derive(Debug)]
pub struct Comparison {
    pub frame: u64,
    durations: std::collections::BTreeMap<String, Option<u64>>,
}
impl Comparison {
    pub fn delta(&self, span: &super::WaterfallSpan<'_>) -> String {
        let Some(Some(ns)) = self.durations.get(&span.key()) else {
            return "—".into();
        };
        let (start, end) = span.interval();
        format!(
            "{:+.2}",
            (end.saturating_sub(start) as f64 - *ns as f64) / 1000.
        )
    }
}

#[derive(Default)]
pub(super) struct Trigger {
    pub(super) threshold: Option<u64>,
    last: Option<std::sync::Weak<Profile>>,
    pending: Vec<(Arc<Profile>, usize)>,
}
impl Trigger {
    pub(super) fn arm(&mut self, threshold: Option<u64>) {
        self.threshold = threshold;
        self.last = None;
        self.pending.clear();
    }
    pub(super) fn check(&mut self, monitor: &super::Monitor) -> Option<FrameSelection> {
        let threshold = self.threshold?;
        let batches = &monitor.history.batches;
        let Some(batch) = batches.back() else {
            self.last = Some(std::sync::Weak::new());
            self.pending.clear();
            return None;
        };
        let latest = Arc::downgrade(batch);
        // Start at the live edge on arm and resume. Never re-trigger on frozen history.
        let last = self.last.replace(latest.clone())?;
        // The HDR reader can trail the trace producer. Wait for the matching
        // column so the pin stays visible on all plots, including at startup.
        if !self.pending.is_empty() {
            return self.finish(monitor);
        }
        if latest.ptr_eq(&last) {
            return None;
        }
        for batch in batches
            .iter()
            .rev()
            .take_while(|p| !last.ptr_eq(&Arc::downgrade(p)))
        {
            for (index, (row, record)) in batch.records.iter().enumerate() {
                let TraceRecord::Frame(_, event) = record else {
                    continue;
                };
                let limit = if threshold == 0 {
                    batch.rows[*row].period
                } else {
                    threshold
                };
                if limit > 0 && event.received - event.acquired > limit {
                    self.pending.push((batch.clone(), index));
                }
            }
        }
        self.finish(monitor)
    }

    fn finish(&mut self, monitor: &super::Monitor) -> Option<FrameSelection> {
        let (batch, index) = self.pending.last()?;
        let (row, TraceRecord::Frame(g, e)) = &batch.records[*index] else {
            unreachable!()
        };
        let source = &batch.rows[*row];
        let h = monitor.sources.iter().find(|h| {
            h.current.node_id == source.node_id
                && h.current.group.replacen("Latency · ", "WFS · ", 1) == source.group
        });
        if let Some(h) = h
            && h.current.frame.as_ref().is_some_and(|f| f.generation == *g)
        {
            if h.latest() <= e.received {
                return None;
            }
        } else if monitor
            .history
            .batches
            .iter()
            .any(|p| Arc::ptr_eq(p, batch))
            && h.is_none()
        {
            return None;
        } else {
            self.pending.clear();
            return None;
        }
        Some(monitor.selection(std::mem::take(&mut self.pending), "Spike capture".into(), 0))
    }
}

impl super::Monitor {
    /// Find individual traced receipts in the selected interval and HDR cells.
    pub fn select_frames(
        &self,
        h: &Heatmap,
        from: u64,
        to: u64,
        bins: std::ops::RangeInclusive<usize>,
        width: BinWidth,
    ) -> Option<FrameSelection> {
        self.select_heat(h, from, to, bins, width, None)
    }

    pub fn select_chart(
        &self,
        chart: &super::HeatChart,
        from: u64,
        to: u64,
        bins: std::ops::RangeInclusive<usize>,
        width: BinWidth,
    ) -> Option<FrameSelection> {
        self.select_heat(
            &chart.map,
            from,
            to,
            bins,
            width,
            chart.traced.then_some(chart),
        )
    }

    fn select_heat(
        &self,
        h: &Heatmap,
        from: u64,
        to: u64,
        bins: std::ops::RangeInclusive<usize>,
        width: BinWidth,
        chart: Option<&super::HeatChart>,
    ) -> Option<FrameSelection> {
        let generation = h.current.frame.as_ref()?.generation;
        let group = h.current.group.replacen("Latency · ", "WFS · ", 1);
        let mut frames = Vec::new();
        let hdr = hdrhistogram::Histogram::<u8>::new(3).ok()?;
        // Group each displayed interval once, even when selecting thousands of
        // frames in a histogram bar. A gap never supplies a selectable bin.
        let mut observations = 0u64;
        let mut cells = std::collections::BTreeSet::new();
        for column in &h.columns {
            if column.is_gap() || column.end <= from || column.start >= to {
                continue;
            }
            for (bin, n) in column.counts(width) {
                if n > 0 && bins.contains(&bin) {
                    cells.insert((column.start, bin));
                    observations = observations.saturating_add(n);
                }
            }
        }
        if cells.is_empty() {
            return None;
        }
        let direct = h.has_intervals();
        for p in &self.history.batches {
            for (i, (row, rec)) in p.records.iter().enumerate() {
                let TraceRecord::Frame(g, e) = rec else {
                    continue;
                };
                let r = &p.rows[*row];
                if r.node_id != h.current.node_id
                    || r.group != group
                    || *g != generation
                    || e.received < from
                    || e.received >= to
                {
                    continue;
                }
                let bucket = hdr.lowest_equivalent(e.received - e.acquired);
                let durations = if let Some(chart) = chart {
                    let Some(values) = chart.samples.get(&[*g, e.sequence, e.published]) else {
                        continue;
                    };
                    values.as_slice()
                } else {
                    std::slice::from_ref(&bucket)
                };
                if let Some(c) = h
                    .columns
                    .get(h.columns.partition_point(|c| c.end <= e.received))
                    && c.start <= e.received
                    && durations.iter().any(|&ns| {
                        let bin = if direct {
                            (ns / (width.micros() * 1000)) as usize
                        } else {
                            super::histogram::coordinate(e.received - e.acquired) as usize
                        };
                        bins.contains(&bin) && cells.contains(&(c.start, bin))
                    })
                {
                    frames.push((p.clone(), i));
                }
            }
        }
        if frames.is_empty() {
            return None;
        }
        let axis = h.axis(width);
        let band = format!(
            "{}{}",
            chart.map_or(String::new(), |c| format!("{} · ", c.name)),
            axis.band(*bins.start(), *bins.end())
        );
        Some(self.selection(frames, band, observations))
    }
    fn selection(
        &self,
        mut frames: Vec<(Arc<Profile>, usize)>,
        band: String,
        observations: u64,
    ) -> FrameSelection {
        frames.sort_by_key(|(p, i)| match &p.records[*i].1 {
            TraceRecord::Frame(_, e) => std::cmp::Reverse((e.received - e.acquired, e.sequence)),
            _ => unreachable!(),
        });
        let mut selected = FrameSelection {
            history: self.history.clone(),
            frames,
            observations,
            band,
            index: 0,
            capture: Default::default(),
            reference: Default::default(),
        };
        selected.select(0);
        selected
    }
}

#[derive(Debug, Clone)]
struct StageTimes {
    span: u64,
    overlap: u64,
    to_receipt: u64,
}

// Count wall time covered by at least two host stages just once, even
// with nested calls. Device events have a different time origin.
fn stage_times(intervals: impl Iterator<Item = (u64, u64)>, receipt: u64) -> Option<StageTimes> {
    let mut edges = Vec::new();
    for (start, end) in intervals {
        edges.extend([(start, 1), (end, -1)]);
    }
    edges.sort_unstable();
    let first = edges.first()?.0;
    let mut previous = first;
    let mut active = 0;
    let mut overlap = 0;
    for (time, delta) in edges {
        if active >= 2 {
            overlap += time - previous;
        }
        active += delta;
        previous = time;
    }
    Some(StageTimes {
        span: previous - first,
        overlap,
        to_receipt: receipt - previous,
    })
}

impl FrameSelection {
    pub(super) fn record(&self) -> (&Timing, &TraceRecord) {
        let (batch, i) = &self.frames[self.index];
        let (source, record) = &batch.records[*i];
        (&batch.rows[*source], record)
    }

    pub fn count(&self) -> usize {
        self.frames.len()
    }
    pub fn select(&mut self, index: usize) {
        self.reference.take();
        self.index = index.min(self.frames.len() - 1);
        let (batch, i) = &self.frames[self.index];
        let (source, TraceRecord::Frame(g, e)) = &batch.records[*i] else {
            unreachable!()
        };
        self.capture = correlate(
            self.history.entries(self.history.batches.len()),
            &batch.rows[*source],
            batch.mode,
            *g,
            *e,
        );
    }

    /// Compare against a real acquisition, never a sum of per-stage percentiles.
    pub fn comparison(&self) -> Option<Arc<super::Comparison>> {
        self.reference
            .get_or_init(|| {
                let (root, TraceRecord::Frame(g, selected)) = self.record() else {
                    return None;
                };
                let entries = self.history.entries(usize::MAX);
                let stages: std::collections::HashSet<_> = entries
                    .clone()
                    .filter_map(|(r, rec)| {
                        if let TraceRecord::Stage(key, ..) = rec
                            && key[0] == *g
                        {
                            Some((*key, &r.group, &r.name))
                        } else {
                            None
                        }
                    })
                    .collect();
                let required: Vec<_> = self
                    .capture
                    .rows
                    .iter()
                    .filter(|r| r.role == Role::Stage)
                    .collect();
                let mut candidates: Vec<_> = entries
                    .clone()
                    .filter_map(|(r, record)| {
                        let TraceRecord::Frame(generation, event) = record else {
                            return None;
                        };
                        (generation == g
                            && r.node_id == root.node_id
                            && r.group == root.group
                            && event.published != selected.published
                            && required.iter().all(|stage| {
                                stages.contains(&(
                                    [*g, event.sequence, event.published],
                                    &stage.group,
                                    &stage.name,
                                ))
                            }))
                        .then_some(*event)
                    })
                    .collect();
                if candidates.is_empty() {
                    return None;
                }
                let mid = (candidates.len() - 1) / 2;
                let event = *candidates
                    .select_nth_unstable_by_key(mid, |e| (e.received - e.acquired, e.sequence))
                    .1;
                let reference = correlate(entries, root, self.capture.mode, *g, event);
                let mut durations = std::collections::BTreeMap::new();
                for span in super::sections(&reference).iter().flat_map(|s| &s.spans) {
                    let (a, b) = span.interval();
                    durations
                        .entry(span.key())
                        .and_modify(|d| *d = None)
                        .or_insert(Some(b.saturating_sub(a)));
                }
                Some(Arc::new(super::Comparison {
                    frame: event.sequence,
                    durations,
                }))
            })
            .clone()
    }

    pub fn fields(&self) -> Vec<TimingField> {
        self.capture.correlated_fields()
    }
}

fn correlate<'a>(
    records: impl Iterator<Item = (&'a Timing, &'a TraceRecord)> + Clone,
    root: &Timing,
    mode: super::ProfileMode,
    generation: u64,
    e: FrameEvent,
) -> Profile {
    let base = Profile {
        mode,
        rows: vec![root.clone()],
        ..Default::default()
    };
    let mut capture = super::monitor::late_capture(&base, e);
    // Never show the most recent cumulative counters on an older frame.
    capture.rows[0].frame = None;
    capture.parents = vec![None, Some(0), Some(0)];
    let key = [generation, e.sequence, e.published];
    // A stage marker has no PipeWire global ID for the camera. Refuse
    // the join if two observed sources published the same identity.
    if records.clone().any(|(r, record)| {
        matches!(record, TraceRecord::Frame(g, other) if
                [*g, other.sequence, other.published] == key && r.group != root.group)
    }) {
        return capture;
    }
    let mut calls = std::collections::BTreeMap::new();
    let mut activations = std::collections::BTreeMap::new();
    for (row, record) in records {
        if let TraceRecord::Activation(k, call, times) = record
            && *k == key
        {
            activations.insert((row.group.clone(), *call), *times);
        }
        let TraceRecord::Stage(k, call, [a, b], gpu) = record else {
            continue;
        };
        if *k != key || *a < e.published || *b > e.received {
            continue;
        }
        let mut stage = row.clone();
        stage.cycle = *call;
        stage.signal = *a;
        stage.start = *a;
        stage.end = *b;
        stage.gpu = gpu.as_deref().cloned();
        stage.status.clear();
        calls
            .entry((row.group.clone(), *call))
            .or_insert_with(Vec::new)
            .push(stage);
    }
    let mut calls: Vec<_> = calls.into_values().collect();
    calls.sort_by_key(|v| v[0].start);
    for mut stages in calls {
        stages.sort_by_key(|r| r.start);
        let a = stages[0].start;
        let b = stages.iter().map(|r| r.end).max().unwrap();
        let mut controller = stages[0].clone();
        controller.display_name = None;
        controller.nodes = Default::default();
        controller.gpu = None;
        controller.name = controller.source_name();
        if let Some((name, "filtergraph-rs" | "Julia FilterGraphs")) =
            controller.name.rsplit_once(" · ")
        {
            controller.display_name = Some(name.to_owned());
        }
        controller.end = b;
        if let Some([signal, awake]) = activations
            .get(&(controller.group.clone(), controller.cycle))
            .copied()
            && signal >= e.published
            && awake <= a
        {
            controller.role = Role::Follower;
            controller.signal = signal;
            controller.start = awake;
        } else {
            controller.role = Role::FramePhase;
        }
        let parent = capture.rows.len();
        capture.rows.push(controller);
        capture.parents.push(Some(2));
        for stage in stages {
            capture.rows.push(stage);
            capture.parents.push(Some(parent));
        }
    }
    capture
}

impl Profile {
    pub fn correlated_fields(&self) -> Vec<TimingField> {
        let Some(frame) = self.rows.first() else {
            return Vec::new();
        };
        let stages = stage_times(
            self.rows
                .iter()
                .filter(|r| r.role == Role::Stage)
                .map(|r| (r.start, r.end)),
            frame.end,
        );
        let mut fields = frame.trace_header();
        let elapsed = frame.end - frame.start;
        let late = frame.period > 0 && elapsed > frame.period;
        fields.push(TimingField::new(
            if late {
                "Late by · µs"
            } else {
                "Margin · µs"
            },
            if frame.period > 0 {
                us(frame.period.abs_diff(elapsed))
            } else {
                "—".into()
            },
            late,
        ));
        let stage = |label, value: fn(&StageTimes) -> u64| {
            TimingField::new(
                label,
                stages.as_ref().map_or_else(|| "—".into(), |s| us(value(s))),
                false,
            )
        };
        fields.push(stage("Stage span · µs", |s| s.span));
        fields.push(stage("Overlap · µs", |s| s.overlap));
        fields.push(stage("To receipt · µs", |s| s.to_receipt));
        fields
    }
}

impl FrameSelection {
    pub fn position(&self) -> String {
        if self.observations == 0 {
            return format!(
                "Spike · frame #{} · {} of {}",
                self.capture.rows[0].cycle,
                self.index + 1,
                self.count()
            );
        }
        format!(
            "Frame #{} · {} of {} traced · {} recorded",
            self.capture.rows[0].cycle,
            self.index + 1,
            self.count(),
            self.observations
        )
    }

    pub fn status(&self) -> String {
        let rows = &self.capture.rows;
        let detail = if !rows.iter().any(|r| r.role == Role::Stage) {
            "WFS phases only · no matched controller call"
        } else if !rows.iter().any(|r| r.role == Role::Follower) {
            "No matched PipeWire activation"
        } else if !rows.iter().any(|r| r.gpu.is_some()) {
            "Host timings"
        } else {
            "GPU offsets from replay start"
        };
        format!("{} · {} · {detail}", self.position(), self.band)
    }
}

#[test]
fn overlap_counts_wall_time_once_across_nested_and_adjacent_stages() {
    let times = stage_times(
        [(15, 19), (9, 13), (10, 20), (15, 17), (20, 25)].into_iter(),
        28,
    )
    .unwrap();
    assert_eq!((times.span, times.overlap, times.to_receipt), (16, 7, 3));
}
