//! Partition the selected host interval. A stage call can contain several
//! fused nodes. Only the whole call has measured boundaries.
use super::{Role, Timeline, WaterfallSection, timeline_time as time};
use std::collections::BTreeSet;

#[derive(Default)]
pub struct RangeBreakdown {
    pub solo: u64,
    pub overlap: u64,
    pub unaccounted: u64,
    stages: Vec<Stage>,
    intervals: Vec<Interval>,
}

struct Stage {
    name: String,
    start: u64,
    end: u64,
    shared: u64,
}

struct Interval {
    start: u64,
    end: u64,
    active: Vec<usize>,
}

impl Timeline {
    /// Ignore search and folded state. A filter only affects presentation.
    pub fn breakdown(&self, section: &WaterfallSection<'_>) -> Option<RangeBreakdown> {
        let (start, end) = self.range()?;
        let (origin, _) = section.bounds();
        let mut result = RangeBreakdown::default();
        for span in &section.spans {
            let row = span.row;
            if row.role != Role::Stage
                || span.gpu.is_some()
                || span.phase.is_some()
                || row.start == 0
                || !row.status.is_empty()
            {
                continue;
            }
            let a = start.max(row.start.saturating_sub(origin));
            let b = end.min(row.end.saturating_sub(origin));
            if a < b {
                let name = if row.nodes.len() > 1 {
                    row.nodes
                        .iter()
                        .map(|n| n.name.as_str())
                        .collect::<Vec<_>>()
                        .join(" + ")
                } else {
                    span.name()
                };
                result.stages.push(Stage {
                    name,
                    start: a,
                    end: b,
                    shared: 0,
                });
            }
        }
        result.stages.sort_by_key(|s| s.start);
        // Half-open intervals. Process all edges at the same timestamp
        // without attributing any wall time to intermediate states.
        let mut edges = Vec::with_capacity(2 * result.stages.len());
        for (i, s) in result.stages.iter().enumerate() {
            edges.extend([(s.start, true, i), (s.end, false, i)]);
        }
        edges.sort_unstable();
        let mut active = BTreeSet::new();
        let mut previous = start;
        for (t, begin, index) in edges {
            result.record(previous, t, &active);
            if begin {
                active.insert(index);
            } else {
                active.remove(&index);
            }
            previous = t;
        }
        result.record(previous, end, &active);
        Some(result)
    }
}

impl RangeBreakdown {
    fn record(&mut self, start: u64, end: u64, active: &BTreeSet<usize>) {
        if start == end {
            return;
        }
        let ns = end - start;
        match active.len() {
            0 => self.unaccounted += ns,
            1 => {
                self.solo += ns;
                return;
            }
            _ => {
                self.overlap += ns;
                for &i in active {
                    self.stages[i].shared += ns;
                }
            }
        }
        self.intervals.push(Interval {
            start,
            end,
            active: active.iter().copied().collect(),
        });
    }

    pub fn fields(&self) -> [super::TimingField; 3] {
        let field = super::TimingField::new;
        [
            field("Solo · µs", time(self.solo), false),
            field("Overlap · µs", time(self.overlap), false),
            field("Unaccounted · µs", time(self.unaccounted), false),
        ]
    }

    pub const HEADERS: [&'static str; 5] = [
        "Stage or interval · µs",
        "Start",
        "End",
        "In range",
        "Shared",
    ];

    /// Inclusive stage times, followed by a chronological list of overlaps
    /// and gaps. The Shared column is already included in In range.
    pub fn rows(&self) -> impl Iterator<Item = [String; 5]> + '_ {
        let stages = self.stages.iter().map(|s| {
            [
                s.name.clone(),
                time(s.start),
                time(s.end),
                time(s.end - s.start),
                time(s.shared),
            ]
        });
        let intervals = self.intervals.iter().map(|s| {
            let label = if s.active.is_empty() {
                "Unaccounted".to_owned()
            } else {
                let names = s
                    .active
                    .iter()
                    .map(|&i| self.stages[i].name.as_str())
                    .collect::<Vec<_>>();
                format!("Overlap · {}", names.join(" / "))
            };
            [
                label,
                time(s.start),
                time(s.end),
                time(s.end - s.start),
                String::new(),
            ]
        });
        stages.chain(intervals)
    }
}
