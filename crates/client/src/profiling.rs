//! Host timestamps are monotonic nanoseconds. CUDA intervals have a local origin.
use serde::{Deserialize, Serialize};

mod axis;
mod breakdown;
pub use axis::{CountAxis, LatencyAxis, history_tick_seconds};
pub use breakdown::RangeBreakdown;
mod export;
pub use export::ProfileExport;
mod frames;
mod heatmap;
mod histogram;
pub use frames::{Comparison, FrameSelection, TraceRecord};
pub use heatmap::{FrameMarker, HeatChart, HeatOptions, HeatRange, HeatScale, HeatSetting};
mod monitor;
mod overview;
mod percentiles;
mod replay;
mod settings;
pub use monitor::{BinWidth, Heatmap, Inspection, Monitor, ProfileView, ScheduleRow, TraceKind};
pub use percentiles::{LineSetting, PercentileCurve, PercentileLine};
pub use settings::{ProfilePreferences, ProfileSetting, SavedProfile};
mod interval;
pub use interval::{LatencyInterval, LatencyWindow, LatencyWindows};
mod timeline;
pub use timeline::{TimeView, Timeline, time as timeline_time};
mod waterfall;
pub use histogram::{elapsed_counts, histogram_bars, histogram_tick};
pub(crate) use waterfall::Waterfall;
pub use waterfall::{
    Section as WaterfallSection, Span as WaterfallSpan, sections, waterfall_legend,
};

pub const MAX_ROWS: usize = 128;
pub const MAX_WIRE: usize = 256 * 1024;

/// Stable bridge IDs. Zero releases the subscription. Trace is the legacy
/// combined stream. Frame and cycle collection can also run independently.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[repr(i32)]
pub enum ProfileMode {
    #[default]
    Latency = 1,
    Cycles = 2,
    Trace = 3,
    Frames = 4,
}

impl ProfileMode {
    pub const ALL: [Self; 4] = [Self::Latency, Self::Cycles, Self::Frames, Self::Trace];

    pub fn label(self) -> &'static str {
        match self {
            Self::Latency => "Latency only",
            Self::Cycles => "PipeWire cycles",
            Self::Frames => "Detailed tracing",
            Self::Trace => "Tracing + cycles",
        }
    }

    pub fn frames(self) -> bool {
        matches!(self, Self::Frames | Self::Trace)
    }

    pub fn cycles(self) -> bool {
        matches!(self, Self::Cycles | Self::Trace)
    }

    pub fn property(self) -> &'static str {
        match self {
            Self::Latency => "latency",
            Self::Cycles => "cycles",
            Self::Trace => "trace",
            Self::Frames => "frames",
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Profile {
    /// Producer HDR totals have no invocation or place on the waterfall.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub histograms: Vec<Timing>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub records: Vec<(usize, TraceRecord)>,
    /// Parents in a selected frame. Populated only by the local correlator.
    #[serde(skip)]
    pub parents: Vec<Option<usize>>,
    pub mode: ProfileMode,
    pub notice: String,
    pub rows: Vec<Timing>,
    pub gaps: u64,
    pub omitted: u64,
    #[serde(default)]
    pub invalid_async: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Role {
    Driver,
    Follower,
    Async,
    Stage,
    Frame,
    FramePhase,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrameEvent {
    pub sequence: u64,
    pub acquired: u64,
    pub published: u64,
    pub received: u64,
}

/// A disjoint producer interval. Occupied HDR buckets use the lowest
/// equivalent nanosecond, preserving the library's linear iteration convention.
/// Absent buckets indicate an explicit loss of detail, distinct from zero frames.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HdrInterval {
    pub start: u64,
    pub end: u64,
    pub timed: u64,
    pub late: u64,
    pub missing: u64,
    pub overflow: u64,
    pub buckets: Option<std::sync::Arc<[(u64, u64)]>>,
}

/// Counts cover outcomes observed for one acquisition generation.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct FrameSummary {
    /// Producer histogram covering this generation, including earlier frames.
    #[serde(default)]
    pub cumulative: bool,
    /// Producer HDR summaries for the trailing 10 s and 60 s, in that order.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub windows: Option<Box<[LatencyInterval; 2]>>,
    /// Ordered oldest to newest. The next update can repeat recent intervals.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub intervals: Vec<HdrInterval>,
    /// Last observed over-period trace event in this generation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_late: Option<FrameEvent>,
    pub generation: u64,
    pub received: u64,
    pub late: u64,
    pub missing: u64,
    pub peaks: Vec<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AlgorithmNode {
    pub name: String,
    pub algorithm: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Timing {
    /// Logical instances in execution order. A grouped call has one measurement.
    #[serde(default, skip_serializing_if = "<[AlgorithmNode]>::is_empty")]
    pub nodes: std::sync::Arc<[AlgorithmNode]>,
    #[serde(default)]
    pub node_id: Option<u32>,
    #[serde(skip)]
    pub display_name: Option<String>,
    pub group: String,
    pub name: String,
    pub role: Role,
    pub cycle: u64,
    pub signal: u64,
    pub start: u64,
    pub end: u64,
    pub period: u64,
    pub xruns: u32,
    pub status: String,
    /// Normalized by elapsed.n at display time. Empty for older collectors.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub elapsed_bins: Vec<u64>,
    pub elapsed: Distribution,
    pub wait: Distribution,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu: Option<Replay>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame: Option<FrameSummary>,
}

/// A CUDA event pair from this exact host invocation. No clock conversion is implied.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Replay {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phases: Option<ReplayPhases>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub algorithms: Vec<AlgorithmSpan>,
    pub ns: u64,
    pub elapsed: Distribution,
    pub elapsed_bins: Vec<u64>,
}

/// Nanoseconds relative to the host dispatch (launch, synchronize) or
/// the paired CUDA event (setup, readback). The two clocks are independent.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ReplayPhases {
    pub launch: [u64; 2],
    pub synchronize: [u64; 2],
    pub setup: [u64; 2],
    pub readback: [u64; 2],
}

/// Offsets from the replay's CUDA start event. A fused launch covers a
/// half-open range of logical nodes. Parallel branches may overlap in time.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct AlgorithmSpan {
    pub first: usize,
    pub limit: usize,
    pub start: u64,
    pub end: u64,
    pub elapsed: Distribution,
    pub elapsed_bins: Vec<u64>,
}

impl AlgorithmSpan {
    fn members<'a>(&self, row: &'a Timing) -> &'a [AlgorithmNode] {
        row.nodes.get(self.first..self.limit).unwrap_or_default()
    }

    pub fn name(&self, row: &Timing) -> String {
        let members = self.members(row);
        let names = members
            .iter()
            .map(|node| node.name.as_str())
            .collect::<Vec<_>>();
        if names.len() > 1 {
            format!("Fused · {}", names.join(" + "))
        } else {
            names.join("")
        }
    }
}

impl Replay {
    /// Summarize recorded logical ranges, without inferring fusion from
    /// node labels or counting setup and readback as algorithm steps.
    pub fn execution_plan(&self, count: usize) -> Option<String> {
        let steps = self.algorithms.len();
        if steps == 0 {
            return None;
        }
        let mut next = 0;
        let mut fused = 0;
        for span in &self.algorithms {
            if span.first != next || span.limit <= next || span.limit > count {
                return Some("Partial GPU plan".into());
            }
            fused += usize::from(span.limit - next > 1);
            next = span.limit;
        }
        if next != count {
            return Some("Partial GPU plan".into());
        }
        let units = if steps == 1 { "step" } else { "steps" };
        let mut plan = format!("GPU plan · {steps} {units}");
        if fused > 0 {
            plan.push_str(&format!(" · {fused} fused"));
        }
        Some(plan)
    }

    pub fn valid_algorithms(&self, count: usize, host_ns: u64) -> bool {
        if let Some(p) = &self.phases
            && !(p.launch[0] <= p.launch[1]
                && p.launch[1] <= p.synchronize[0]
                && p.synchronize[0] <= p.synchronize[1]
                && p.synchronize[1] <= host_ns
                && p.setup[0] <= p.setup[1]
                && p.setup[1] <= p.readback[0]
                && p.readback[0] <= p.readback[1]
                && p.readback[1] <= self.ns)
        {
            return false;
        }
        let mut next = 0;
        for span in &self.algorithms {
            if span.first < next
                || span.first >= span.limit
                || span.limit > count
                || span.start > span.end
                || span.end > self.ns
                || !histogram::valid(&span.elapsed_bins, span.elapsed.n)
            {
                return false;
            }
            next = span.limit;
        }
        true
    }
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
pub struct Distribution {
    pub n: u64,
    pub p50: u64,
    pub p99: u64,
    pub p999: u64,
    pub max: u64,
    pub overflow: u64,
}

impl FrameSummary {
    pub fn valid_intervals(&self) -> bool {
        if self.intervals.is_empty() {
            return true;
        }
        if !self.cumulative || self.intervals.len() > 8 {
            return false;
        }
        let mut end = None;
        let mut received = self.received;
        let mut missing = self.missing;
        let mut late = self.late;
        for i in &self.intervals {
            if i.start >= i.end
                || end.is_some_and(|t| t != i.start)
                || i.timed > received
                || i.overflow > received - i.timed
                || i.late > late
                || i.late > i.timed + i.overflow
                || i.missing > missing
            {
                return false;
            }
            end = Some(i.end);
            received -= i.timed + i.overflow;
            missing -= i.missing;
            late -= i.late;
            if let Some(b) = &i.buckets
                && (b.len() > 1020
                    || b.windows(2).any(|w| w[0].0 >= w[1].0)
                    || b.iter().any(|&(v, n)| v > 10_000_000_000 || n == 0)
                    || b.iter().try_fold(0u64, |s, &(_, n)| s.checked_add(n)) != Some(i.timed))
            {
                return false;
            }
        }
        true
    }

    // One log scale for the terminal and desktop. Small changes remain
    // legible even when the period greatly exceeds the typical latency.
    pub fn height(&self, ns: u64, upper: u64) -> f32 {
        let scaled = |v: u64| (v as f64 / 1000.).ln_1p();
        (scaled(ns) / scaled(upper.max(1))) as f32
    }
}

impl Profile {
    pub fn latency_only(&self) -> Self {
        let rows: Vec<_> = self
            .rows
            .iter()
            .filter(|row| row.frame.as_ref().is_some_and(|f| f.cumulative))
            .cloned()
            .collect();
        let notice = if rows.is_empty() && self.histograms.is_empty() && self.notice.is_empty() {
            "Waiting for a WFS latency monitor".into()
        } else {
            self.notice.clone()
        };
        Self {
            rows,
            histograms: self.histograms.clone(),
            notice,
            ..Default::default()
        }
    }

    /// Keep the live statistics flowing when the optional trace batch
    /// would exceed the bridge message limit. Never split an invocation.
    pub fn encode(&self) -> Result<Vec<u8>, String> {
        let bytes = serde_json::to_vec(self).map_err(|e| e.to_string())?;
        if bytes.len() <= MAX_WIRE || self.records.is_empty() {
            return Ok(bytes);
        }
        let mut summary = self.clone();
        summary.omitted = summary.omitted.saturating_add(summary.records.len() as u64);
        summary.records.clear();
        serde_json::to_vec(&summary).map_err(|e| e.to_string())
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() > MAX_WIRE {
            return Err("Profile too large".into());
        }
        let value: Self = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
        if value.rows.len() + value.histograms.len() > MAX_ROWS
            || value.records.len() > 4096
            || (!value.records.is_empty() && !value.mode.frames())
            || value
                .records
                .iter()
                .any(|(i, e)| !value.rows.get(*i).is_some_and(|r| e.valid(r)))
            || value.notice.chars().any(char::is_control)
            || value.rows.iter().any(|r| {
                !r.frame.as_ref().is_some_and(|f| f.cumulative)
                    && !r.elapsed_bins.is_empty()
                    && r.elapsed.n > 4096
            })
            || value.histograms.iter().any(|r| {
                r.role != Role::Stage
                    || r.node_id.is_none()
                    || r.gpu.is_some()
                    || r.start != 0
                    || r.end != 0
                    || r.elapsed.p50 > r.elapsed.p99
                    || r.elapsed.p99 > r.elapsed.p999
                    || r.elapsed.p999 > r.elapsed.max
                    || r.elapsed.max > 10_000_000_000
                    || (r.elapsed.n > 0 && r.elapsed_bins.is_empty())
            })
            || value.rows.iter().chain(&value.histograms).any(|r| {
                r.group.len() > 256
                    || r.name.len() > 256
                    || r.status.len() > 64
                    || r.nodes.len() > 64
                    || (r.role == Role::Frame) != r.frame.is_some()
                    || r.frame.as_ref().is_some_and(|f| {
                        f.generation == 0
                            || r.cycle == 0
                            || r.period == 0
                            || f.late > f.received
                            || !f.valid_windows(r)
                            || !f.valid_intervals()
                            || f.last_late.is_some_and(|e| {
                                f.cumulative
                                    || f.late == 0
                                    || e.sequence == 0
                                    || e.sequence > r.cycle
                                    || e.acquired == 0
                                    || e.acquired > e.published
                                    || e.published > e.received
                                    || e.received - e.acquired <= r.period
                            })
                            || (f.cumulative
                                && (r.elapsed.n.checked_add(r.elapsed.overflow)
                                    != Some(f.received)
                                    || r.elapsed.p50 > r.elapsed.p99
                                    || r.elapsed.p99 > r.elapsed.p999
                                    || r.elapsed.p999 > r.elapsed.max
                                    || r.elapsed.max > 10_000_000_000
                                    || (r.elapsed.n != 0 && r.elapsed_bins.is_empty())))
                            || f.peaks.len() > 64
                            || f.peaks.iter().any(|&v| v > 10_000_000_000)
                    })
                    || (!r.nodes.is_empty() && r.role != Role::Stage)
                    || r.nodes.iter().any(|node| {
                        node.name.is_empty()
                            || node.name.len() + node.algorithm.len() > 127
                            || node
                                .name
                                .chars()
                                .chain(node.algorithm.chars())
                                .any(char::is_control)
                    })
                    || !histogram::valid_total(&r.elapsed_bins, r.elapsed.n)
                    || r.gpu.as_ref().is_some_and(|gpu| {
                        r.role != Role::Stage
                            || !r.status.is_empty()
                            || r.start == 0
                            || !gpu.valid_algorithms(r.nodes.len(), r.end.saturating_sub(r.start))
                            || gpu.ns > 10_000_000_000
                            || !histogram::valid(&gpu.elapsed_bins, gpu.elapsed.n)
                    })
                    || [&r.name, &r.group, &r.status]
                        .iter()
                        .any(|s| s.chars().any(char::is_control))
                    || r.end < r.start
                    || r.start < r.signal
            })
        {
            return Err("Invalid profile".into());
        }
        Ok(value)
    }
}

/// A labelled value in a fixed column of a profiling panel.
pub struct TimingField {
    pub label: &'static str,
    pub value: String,
    pub alert: bool,
}

impl TimingField {
    fn new(label: &'static str, value: impl ToString, alert: bool) -> Self {
        Self {
            label,
            value: value.to_string(),
            alert,
        }
    }
}

impl Timing {
    /// The source and sequence refer to one recording domain only.
    pub fn trace_header(&self) -> Vec<TimingField> {
        let field = TimingField::new;
        let (source, name, sequence) = match self.role {
            Role::Frame | Role::FramePhase => ("WFS", self.source_name(), "Frame"),
            Role::Stage => ("Controller", self.source_name(), "Call"),
            Role::Driver => ("Driver", self.label(), "Cycle"),
            Role::Async => ("Async node", self.label(), "Previous cycle"),
            Role::Follower => ("Node", self.label(), "Cycle"),
        };
        let mut fields = vec![
            field(source, name, false),
            field(sequence, self.cycle.to_string(), false),
        ];
        if matches!(self.role, Role::Frame | Role::Driver) {
            let elapsed = self.end.saturating_sub(self.start);
            let valid = self.status.is_empty() && self.end > 0;
            let late = valid && self.period > 0 && elapsed > self.period;
            let duration = if valid || !self.status.is_empty() {
                self.duration()
            } else {
                "—".into()
            };
            fields.push(field("Elapsed · µs", duration, late || !valid));
            fields.push(field(
                "Period · µs",
                if self.period > 0 {
                    us(self.period)
                } else {
                    "—".into()
                },
                false,
            ));
        }
        fields
    }

    pub fn heatmap_fields(&self, window: &str) -> [TimingField; 6] {
        [
            TimingField::new("WFS", self.source_name(), false),
            TimingField::new("Frame", self.cycle, false),
            TimingField::new("Statistics", window, false),
            TimingField::new(
                "Period · µs",
                if self.period > 0 {
                    timeline_time(self.period)
                } else {
                    "—".into()
                },
                false,
            ),
            TimingField::new(
                "p99 margin · µs",
                if self.period > 0 && self.elapsed.n > 0 {
                    format!(
                        "{:+.2}",
                        (self.period as f64 - self.elapsed.p99 as f64) / 1000.
                    )
                } else {
                    "—".into()
                },
                self.period > 0 && self.elapsed.p99 > self.period,
            ),
            TimingField::new(
                "Late rate",
                self.frame
                    .as_ref()
                    .filter(|f| f.received > 0 && self.period > 0)
                    .map_or_else(
                        || "—".into(),
                        |f| {
                            let rate = 100. * f.late as f64 / f.received as f64;
                            if f.late > 0 && rate < 0.001 {
                                "<0.001%".into()
                            } else {
                                format!("{rate:.3}%")
                            }
                        },
                    ),
                self.frame.as_ref().is_some_and(|f| f.late > 0),
            ),
        ]
    }

    pub fn frame_fields(&self, f: &FrameSummary) -> [TimingField; 8] {
        let d = self.elapsed;
        let time = |label, ns, min| {
            let value = if d.n >= min {
                format!("{:.3}", ns as f64 / 1000.)
            } else {
                "—".into()
            };
            TimingField::new(label, value, false)
        };
        [
            time("p50 · µs", d.p50, 1),
            time("p99 · µs", d.p99, 1),
            time("p99.9 · µs", d.p999, 1000),
            time("Max · µs", d.max, 1),
            TimingField::new("Received", f.received, false),
            TimingField::new("Late", f.late, f.late > 0),
            TimingField::new("Missing", f.missing, f.missing > 0),
            TimingField::new("Overflow", d.overflow, d.overflow > 0),
        ]
    }
}

fn us(ns: u64) -> String {
    format!("{:.2}", ns as f64 / 1000.0)
}

impl Distribution {
    fn display(&self, value: u64) -> String {
        if self.n == 0 { "—".into() } else { us(value) }
    }
}

impl AlgorithmNode {
    fn description(&self) -> String {
        if self.algorithm.is_empty() {
            self.name.clone()
        } else {
            format!("{}  ·  {}", self.name, self.algorithm)
        }
    }
}

impl Timing {
    /// Keep both trace phases, but prefer the all-frame distribution for the same WFS.
    pub fn duplicates_monitor<'a>(&self, mut sources: impl Iterator<Item = &'a Timing>) -> bool {
        let Some(frame) = self.frame.as_ref().filter(|f| !f.cumulative) else {
            return false;
        };
        self.node_id.is_some()
            && sources.any(|r| {
                r.node_id == self.node_id
                    && r.frame
                        .as_ref()
                        .is_some_and(|f| f.cumulative && f.generation == frame.generation)
            })
    }

    /// Keep the producer key (including its object serial) intact for matching.
    pub fn source_name(&self) -> String {
        let Some((kind, rest)) = self.group.split_once(" · ") else {
            return self.group.clone();
        };
        let owner = rest
            .rsplit_once(" · ")
            .filter(|(_, serial)| serial.parse::<u64>().is_ok())
            .map_or(rest, |(name, _)| name);
        match kind {
            "FGN" => format!("{owner} · filtergraph-rs"),
            "Julia" => format!("{owner} · Julia FilterGraphs"),
            "WFS" | "Latency" => owner.to_owned(),
            _ => self.group.clone(),
        }
    }

    pub fn measurement(&self) -> &'static str {
        match self.role {
            Role::Frame => "WFS frame ready to receipt of all matching commands.",
            Role::FramePhase if self.name == "Publication to receipt" => {
                "From publication of the final WFS block to receipt of all matching commands."
            }
            Role::FramePhase
                if self.group.starts_with("FGN · ") || self.group.starts_with("Julia · ") =>
            {
                "First traced stage start to last traced stage finish in this controller invocation."
            }
            Role::FramePhase => {
                "From the frame or first row block becoming available to publication of the final WFS block."
            }
            Role::Driver => {
                "Entire PipeWire cycle, from driver signal to graph completion, including synchronous followers."
            }
            Role::Follower
                if self.group.starts_with("FGN · ") || self.group.starts_with("Julia · ") =>
            {
                "Controller wake-up to last traced stage finish, excluding the delay before wake-up."
            }
            Role::Follower => {
                "Node processing from wake-up to finish. Excludes the delay before wake-up."
            }
            Role::Async => {
                "Processing time for a previous activation of this asynchronous PipeWire node. It is outside the current synchronous cycle."
            }
            Role::Stage if self.start == 0 && self.name == "Scheduling delay" => {
                "PipeWire signal to controller wake-up, over active callbacks since startup."
            }
            Role::Stage if self.start == 0 && self.name == "Controller processing" => {
                "Controller callback entry to return, excluding scheduling delay."
            }
            Role::Stage => "Elapsed host time for this controller stage, including any preemption.",
        }
    }

    pub fn label(&self) -> String {
        if self.role == Role::FramePhase {
            match self.name.as_str() {
                "Ready to publication" | "Acquisition to publication" => {
                    return "Frame ready to WFS publication".into();
                }
                "Publication to receipt" => return "WFS publication to command receipt".into(),
                _ => {}
            }
        }
        if self.role == Role::Stage && !self.nodes.is_empty() {
            return match &*self.nodes {
                [one] => one.name.clone(),
                nodes if self.start == 0 => nodes
                    .iter()
                    .map(|n| n.name.as_str())
                    .collect::<Vec<_>>()
                    .join(" + "),
                nodes => format!("{} · {}", self.name, nodes.len()),
            };
        }
        let raw = if self.role == Role::Stage {
            self.name.as_str()
        } else {
            self.name
                .split_once(" · ")
                .filter(|(prefix, _)| self.node_id.is_some() && prefix.parse().ok() == self.node_id)
                .map_or(self.name.as_str(), |(_, name)| name)
        };
        let name = self.display_name.clone().unwrap_or_else(|| {
            if raw
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '_'))
            {
                let mut name = raw.replace(['-', '_'], " ");
                if let Some(first) = name.get_mut(..1) {
                    first.make_ascii_uppercase();
                }
                name
            } else {
                raw.to_owned()
            }
        });
        if self.role == Role::Async {
            format!("Async · {name}")
        } else {
            name
        }
    }
    fn frame_counts(&self, f: &FrameSummary) -> String {
        format!(
            "{} received  ·  {} over period  ·  {} missing",
            f.received, f.late, f.missing
        )
    }

    fn frame_stats(&self) -> String {
        let d = self.elapsed;
        let value = |ns: u64| {
            if d.n == 0 {
                "—".into()
            } else {
                format!("{:.3}", ns as f64 / 1000.)
            }
        };
        let tail = if d.n >= 1000 {
            value(d.p999)
        } else {
            "—".into()
        };
        format!(
            "p50 {}  p99 {}  p99.9 {}  max {} µs  n {}",
            value(d.p50),
            value(d.p99),
            tail,
            value(d.max),
            d.n
        )
    }

    fn wait_time(&self) -> String {
        if self.status.is_empty() && matches!(self.role, Role::Follower | Role::Async) {
            us(self.start.saturating_sub(self.signal))
        } else {
            "—".into()
        }
    }
    fn duration(&self) -> String {
        if self.status.is_empty() {
            us(self.end.saturating_sub(self.start))
        } else {
            self.status.clone()
        }
    }
}

impl Profile {
    /// Accounting for the profiling stream, independent of WFS command losses.
    pub fn collection_counters(&self) -> impl Iterator<Item = (&'static str, u64, &'static str)> {
        [
            (
                "Cycle gaps",
                self.gaps,
                "Skipped PipeWire driver sequence numbers. Sampling can cause gaps.",
            ),
            (
                "Omitted records",
                self.omitted,
                "Overwritten, malformed or excess profiling records.",
            ),
            (
                "Invalid async timings",
                self.invalid_async,
                "Previous async activations with unusable timestamps.",
            ),
        ]
        .into_iter()
        .filter(|(_, n, _)| *n != 0)
    }

    pub fn summary(&self) -> String {
        self.summary_for(LatencyWindow::SinceReset)
    }

    pub fn summary_for(&self, window: LatencyWindow) -> String {
        if !self.notice.is_empty() {
            return self.notice.clone();
        }
        format!(
            "{} · {} counter gaps · {} omitted · {} overflow{}",
            if self.rows.is_empty() && !self.histograms.is_empty() {
                "Controller histograms since startup"
            } else if self.rows.is_empty() {
                match self.mode {
                    ProfileMode::Latency => "Waiting for a WFS latency monitor",
                    ProfileMode::Frames => "Waiting for WFS frames or controller stages",
                    _ => "Waiting for cycles",
                }
            } else if self
                .rows
                .iter()
                .any(|r| r.frame.as_ref().is_some_and(|f| f.cumulative))
            {
                if window != LatencyWindow::SinceReset {
                    if self.mode == ProfileMode::Latency {
                        "WFS to command · rolling HDR"
                    } else {
                        "Rolling WFS HDR · traces up to 4,096 samples"
                    }
                } else if self.mode == ProfileMode::Latency {
                    "WFS to command receipt · since reset"
                } else {
                    "Latency since reset · traces up to 4,096 samples"
                }
            } else {
                "Last 4,096 valid samples per row"
            },
            self.gaps,
            self.omitted,
            self.rows
                .iter()
                .chain(&self.histograms)
                .map(|r| r.elapsed.overflow.saturating_add(r.wait.overflow))
                .fold(0u64, u64::saturating_add),
            if self.invalid_async == 0 {
                String::new()
            } else {
                format!(" · {} invalid async timestamps", self.invalid_async)
            }
        )
    }

    // Only compare spans from the same observation. Async followers describe
    // the preceding activation, so they get an independent scale.
    fn position(&self, row: &Timing) -> [f32; 3] {
        let mut low = row.signal;
        let mut high = row.end;
        if row.role != Role::Async {
            for other in &self.rows {
                if other.group == row.group
                    && other.cycle == row.cycle
                    && other.role != Role::Async
                    && matches!(row.role, Role::Frame | Role::FramePhase)
                        == matches!(other.role, Role::Frame | Role::FramePhase)
                    && other.signal > 0
                {
                    low = low.min(other.signal);
                    high = high.max(other.end);
                }
            }
        }
        [row.signal, row.start, row.end]
            .map(|t| t.saturating_sub(low) as f32 / high.saturating_sub(low).max(1) as f32)
    }

    fn ordered(&self) -> Vec<&Timing> {
        let mut rows: Vec<_> = self.rows.iter().collect();
        rows.sort_by_key(|r| {
            (
                !matches!(r.role, Role::Frame | Role::FramePhase),
                &r.group,
                r.cycle,
                r.role == Role::FramePhase,
                r.role != Role::Driver,
                r.role == Role::Async,
                r.signal,
            )
        });
        rows
    }

    pub fn lines(&self) -> Vec<String> {
        let mut lines = vec![
            self.summary(),
            "Timeline · ░ scheduling delay  █ elapsed · async uses its own scale".into(),
        ];
        let mut key = None;
        for r in self.ordered() {
            if let Some(f) = &r.frame {
                lines.push(format!(
                    "{}  generation {}  frame #{}",
                    r.group, f.generation, r.cycle
                ));
                lines.push(format!(
                    "{} µs period  ·  {}",
                    us(r.period),
                    r.frame_counts(f)
                ));
                if !f.peaks.is_empty() {
                    let bars: String = f
                        .peaks
                        .iter()
                        .map(|&ns| {
                            if ns > r.period {
                                '!'
                            } else {
                                ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█']
                                    [((f.height(ns, r.period) * 8.) as usize).min(7)]
                            }
                        })
                        .collect();
                    lines.push(format!("Peak/64 {bars} ! late"));
                }
                key = Some((&r.group, r.cycle));
            }
            if key != Some((&r.group, r.cycle)) {
                lines.push(format!(
                    "{}  #{}  {}",
                    r.group,
                    r.cycle,
                    if r.period > 0 {
                        format!("period {} µs", us(r.period))
                    } else {
                        String::new()
                    }
                ));
                key = Some((&r.group, r.cycle));
            }
            let [a, b, c] = self.position(r).map(|v| (v * 24.) as usize);
            let bars: String = (0..24)
                .map(|i| {
                    if i < a || r.end == 0 || !r.status.is_empty() {
                        ' '
                    } else if i < b {
                        '░'
                    } else if i < c.max(b + 1) {
                        '█'
                    } else {
                        ' '
                    }
                })
                .collect();
            let d = r.elapsed;
            lines.push(format!(
                "{:<23.23} {}  wait {}  {}",
                if r.role == Role::Driver {
                    format!("Cycle · {}", r.label())
                } else {
                    r.label()
                },
                bars,
                r.wait_time(),
                r.duration()
            ));
            if r.role == Role::Frame {
                lines.push(format!("  {}", r.frame_stats()));
                continue;
            }
            let xruns = if matches!(r.role, Role::Stage | Role::FramePhase) {
                String::new()
            } else {
                format!("  xruns {}", r.xruns)
            };
            lines.push(format!(
                "  p50 {}  p99 {}  max {}  n {}{}",
                d.display(d.p50),
                d.display(d.p99),
                d.display(d.max),
                d.n,
                xruns
            ));
            for node in r.nodes.iter() {
                lines.push(format!("    {}", node.description()));
            }
            if let Some(gpu) = &r.gpu {
                let d = gpu.elapsed;
                lines.push(format!(
                    "    GPU replay {} µs  p50 {}  p99 {}  max {}  n {}",
                    us(gpu.ns),
                    d.display(d.p50),
                    d.display(d.p99),
                    d.display(d.max),
                    d.n
                ));
                if let Some(plan) = gpu.execution_plan(r.nodes.len()) {
                    lines.push(format!("    {plan}"));
                }
                for span in &gpu.algorithms {
                    let d = span.elapsed;
                    lines.push(format!(
                        "      {}  +{} µs  {} µs  p50 {}  p99 {}  n {}",
                        span.name(r),
                        us(span.start),
                        us(span.end - span.start),
                        d.display(d.p50),
                        d.display(d.p99),
                        d.n
                    ));
                }
            }
        }
        lines
    }
}

/// Consume a startup request once the initial connection has a generation.
pub fn startup_profile(
    pending: &mut bool,
    graph: &crate::client::ClientModel,
) -> Option<crate::client::ClientIntent> {
    use crate::client::{ClientIntent, ConnectionStatus};
    let snapshot = graph.snapshot();
    if !*pending || snapshot.connection_generation.is_none() {
        return None;
    }
    match snapshot.connection_status {
        ConnectionStatus::Connecting => None,
        status => {
            *pending = false;
            (status == ConnectionStatus::Connected)
                .then_some(ClientIntent::Profile(Some(ProfileMode::Latency)))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_ui::HeadlessContext as _;

    #[test]
    fn timeline_scales_and_bounded_wire_round_trip() {
        let mut profile = Profile::default();
        assert!(profile.lines()[0].contains("Waiting"));
        for role in [Role::Async, Role::Driver, Role::Follower, Role::Stage] {
            profile.rows.push(Timing {
                node_id: Some(1),
                display_name: None,
                frame: None,
                nodes: Default::default(),
                gpu: None,
                role,
                name: "stage".into(),
                group: if role == Role::Stage {
                    "Julia"
                } else {
                    "Driver"
                }
                .into(),
                cycle: 12,
                signal: match role {
                    Role::Async => 10,
                    Role::Driver => 100,
                    _ => 150,
                },
                start: if role == Role::Driver { 100 } else { 200 },
                end: if role == Role::Driver { 300 } else { 250 },
                xruns: 2,
                period: 1000,
                status: if role == Role::Stage { "Deferred" } else { "" }.into(),
                elapsed_bins: elapsed_counts(
                    std::iter::once(1).chain(std::iter::repeat_n(50, 999)),
                ),
                elapsed: Distribution {
                    n: 1000,
                    p99: 50,
                    ..Default::default()
                },
                wait: Default::default(),
            });
        }
        let mut sorted = profile.clone();
        sorted.rows[3].elapsed.p99 = 500;
        let lines = sorted.histogram_lines();
        assert!(lines[3].starts_with("Julia /"));
        let round_trip = |profile: &Profile| Profile::decode(&serde_json::to_vec(profile).unwrap());
        let decoded = round_trip(&profile).unwrap();
        assert_eq!(decoded.position(&decoded.rows[2]), [0.25, 0.5, 0.75]);
        assert_eq!(decoded.position(&decoded.rows[0])[2], 1.);
        let text = decoded.lines().join("\n");
        for value in ["░", "█", "Stage", "Deferred", "p99 0.05", "xruns 2"] {
            assert!(text.contains(value));
        }
        let output = egui::Context::default().run_test_ui(Default::default(), |ui| {
            Waterfall::default().show(ui, &decoded)
        });
        assert!(!output.shapes.is_empty());
        let output = egui::Context::default().run_test_ui(Default::default(), |ui| {
            decoded.show_histogram(ui, Default::default(), true)
        });
        assert!(!output.shapes.is_empty());
        assert!(decoded.histogram_lines().join(" ").contains("p99"));
        for width in [328., 990.] {
            let mut histogram = egui_kittest::Harness::builder()
                .with_size(egui::vec2(width, 540.))
                .build_ui(|ui| decoded.show_histogram(ui, Default::default(), true));
            histogram.run_steps(2);
            let mut markers = 0;
            for shape in &histogram.output().shapes {
                if let egui::Shape::Circle(dot) = &shape.shape {
                    assert!(dot.center.x < width);
                    markers += 1;
                }
            }
            assert!(markers > 0);
            for x in [80., 250.] {
                histogram.hover_at(egui::pos2(x, 150.));
                histogram.run_steps(4);
            }
        }
        assert_eq!(Profile::default().histogram_lines().len(), 1);
        profile.rows[0].elapsed_bins[0] -= 1;
        assert!(round_trip(&profile).is_err());
        profile.rows[0].elapsed_bins.clear();
        profile.rows[0].name.push('\x1b');
        assert!(round_trip(&profile).is_err());
        profile.rows[0].name.pop();
        profile.rows[0].end = 1;
        assert!(round_trip(&profile).is_err());
        assert!(Profile::decode(&vec![0; MAX_WIRE + 1]).is_err());
    }
}
