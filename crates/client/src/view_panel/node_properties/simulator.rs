//! A source acknowledgement and immutable plant metadata, independent of the RTC lifecycle.
use super::{NodePropertiesPanel, SNAPSHOT_PREFIX, property_value};
use crate::{
    client::{ClientSnapshot, NodeSnapshot},
    operator_view::NodePropertiesView,
    units::DisplayUnit,
};
use web_time::Instant;

const MODEL: &str = "aos.simulation.";
const MAX_INTERVAL: f64 = 10.0;

impl NodePropertiesView {
    /// Recognize the simulator contract without relying on an instrument or panel ID.
    pub fn is_simulator(&self) -> bool {
        let fields = || self.properties.iter().chain(&self.settings_properties);
        fields().any(|p| p.name.starts_with(MODEL))
            && ["running", "sequence", "generation"]
                .iter()
                .all(|key| fields().any(|p| p.name.strip_prefix(SNAPSHOT_PREFIX) == Some(*key)))
    }
}

/// Values and labels for the two renderers. The RTC session owns lifecycle commands.
pub struct SimulatorSummary {
    pub status: &'static str,
    pub rows: Vec<(&'static str, String)>,
    pub details: Vec<(String, String)>,
    pub configuration: Vec<(String, String)>,
}

impl SimulatorSummary {
    pub const NOTE: &'static str = "Last acknowledged snapshot";
    pub const HELP: &'static str = "Acquisition is the last source reply. Refresh requests RTC status. Start, Stop and Reset affect the entire RTC session. Model time uses the sequence and model period. Progress estimates use successive running replies received within 10 s, including query delays.";
}

#[derive(Clone, Copy)]
struct Sample {
    instance: i64,
    generation: u64,
    token: i64,
    sequence: u64,
    at: Instant,
}

/// NodePropertiesPanel already pins the exact object serial within a connection.
#[derive(Default)]
pub(super) struct Progress {
    last: Option<Sample>,
    rate: Option<f64>,
}

impl Progress {
    fn observe(&mut self, sample: Option<Sample>) {
        let Some(new) = sample else {
            *self = Self::default();
            return;
        };
        if let Some(old) = self.last
            && old.instance == new.instance
            && old.generation == new.generation
            && old.sequence <= new.sequence
        {
            if new.token == old.token {
                return;
            }
            let seconds = new.at.saturating_duration_since(old.at).as_secs_f64();
            self.rate = (0.1..=MAX_INTERVAL)
                .contains(&seconds)
                .then(|| (new.sequence - old.sequence) as f64 / seconds);
        } else {
            self.rate = None;
        }
        self.last = Some(new);
    }

    pub(super) fn rate(&self, now: Instant) -> Option<f64> {
        let age = now.saturating_duration_since(self.last?.at).as_secs_f64();
        self.rate.filter(|_| age <= MAX_INTERVAL)
    }
}

#[derive(Default)]
struct Acquisition {
    instance: Option<i64>,
    generation: Option<u64>,
    token: Option<i64>,
    sequence: Option<u64>,
    running: Option<bool>,
    completed: Option<bool>,
    result: Option<i32>,
}

impl Acquisition {
    fn read(snapshot: &ClientSnapshot, node: &NodeSnapshot) -> Self {
        let get = |key: &str| property_value(snapshot, node, &format!("{SNAPSHOT_PREFIX}{key}"));
        if get("version").is_some_and(|version| version != "1") {
            return Self::default();
        }
        Self {
            instance: get("instance").and_then(|s| s.parse().ok()),
            generation: get("generation").and_then(|s| s.parse().ok()),
            token: get("completed-token").and_then(|s| s.parse().ok()),
            sequence: get("sequence").and_then(|s| s.parse().ok()),
            running: get("running").and_then(|s| s.parse().ok()),
            completed: get("completed").and_then(|s| s.parse().ok()),
            result: get("result").and_then(|s| s.parse().ok()),
        }
    }

    fn status(&self) -> &'static str {
        match (self.result, self.token, self.completed, self.running) {
            (Some(code), ..) if code != 0 => "Source request failed",
            (_, Some(0), ..) => "Awaiting acknowledgement",
            (_, _, Some(true), _) => "Acquisition complete",
            (_, _, _, Some(true)) => "Acquisition running",
            (_, _, _, Some(false)) => "Acquisition paused",
            _ => "Acquisition unavailable",
        }
    }

    fn sample(&self, at: Instant) -> Option<Sample> {
        if self.running != Some(true)
            || self.completed != Some(false)
            || self.result != Some(0)
            || self.token? == 0
        {
            return None;
        }
        Some(Sample {
            instance: self.instance?,
            generation: self.generation?,
            sequence: self.sequence?,
            token: self.token?,
            at,
        })
    }
}

fn quantity(value: f64, unit: &str) -> String {
    let scale = DisplayUnit::for_range(unit, value);
    let number = format!("{:.3}", scale.to_display(value));
    format!(
        "{} {}",
        number.trim_end_matches('0').trim_end_matches('.'),
        scale.label()
    )
}

impl NodePropertiesPanel {
    pub(in crate::view_panel) fn observe_progress(
        &mut self,
        snapshot: &ClientSnapshot,
        view: &NodePropertiesView,
        now: Instant,
    ) {
        let sample = self
            .node(snapshot, &view.source)
            .and_then(|node| Acquisition::read(snapshot, node).sample(now));
        self.progress.observe(sample);
    }

    pub(in crate::view_panel) fn summary(
        &self,
        snapshot: &ClientSnapshot,
        view: &NodePropertiesView,
    ) -> SimulatorSummary {
        let node = self.node(snapshot, &view.source);
        let get = |name: &str| property_value(snapshot, node?, name);
        let acq = node
            .map(|n| Acquisition::read(snapshot, n))
            .unwrap_or_default();
        let status = if node.is_some() {
            acq.status()
        } else {
            "Simulator unavailable"
        };
        let mut rows = Vec::new();
        if let Some(result) = acq.result.filter(|r| *r != 0) {
            rows.push(("Source result", result.to_string()));
        }
        if let Some(sequence) = acq.sequence {
            rows.push(("Sequence", sequence.to_string()));
        }
        if let Some(generation) = acq.generation {
            rows.push(("Generation", generation.to_string()));
        }
        let nanos = |key| {
            get(key)?
                .parse::<u64>()
                .ok()
                .filter(|&n| n > 0)
                .map(|n| n as f64)
        };
        let period = nanos("aos.simulation.model-period-ns");
        if let Some(ns) = period {
            if let Some(sequence) = acq.sequence {
                rows.push(("Model time", quantity(sequence as f64 * ns * 1e-9, "s")));
            }
            rows.push(("Model rate", quantity(1e9 / ns, "Hz")));
            rows.push(("Model period", quantity(ns, "ns")));
        }
        if let Some(ns) = nanos("aos.simulation.exposure-ns") {
            rows.push(("Exposure", quantity(ns, "ns")));
        }
        if acq.sample(Instant::now()).is_some()
            && let Some(rate) = self.progress.rate(Instant::now())
        {
            rows.push(("Est. progress", format!("{rate:.1} frames/s")));
            if let Some(ns) = period {
                rows.push(("Est. real time", format!("{:.3}×", rate * ns * 1e-9)));
            }
        }

        for (name, title) in [
            ("mode", "Model"),
            ("profile", "Profile"),
            ("backend", "Backend"),
            ("device", "Device"),
        ] {
            if let Some(text) = get(&format!("{MODEL}{name}")) {
                rows.push((title, text));
            }
        }
        let fields = |properties: &[crate::operator_view::NodePropertySpec]| {
            properties
                .iter()
                .filter(|p| {
                    !matches!(
                        p.name.as_str(),
                        "pipewireao.source-snapshot.running"
                            | "pipewireao.source-snapshot.sequence"
                            | "pipewireao.source-snapshot.generation"
                            | "aos.simulation.backend"
                            | "aos.simulation.device"
                            | "aos.simulation.profile"
                            | "aos.simulation.mode"
                            | "aos.simulation.exposure-ns"
                            | "aos.simulation.model-period-ns"
                    )
                })
                .map(|p| {
                    let text = get(&p.name).map_or_else(
                        || "Unavailable".into(),
                        |v| match &p.units {
                            Some(unit) => format!("{v} {}", crate::units::compact_units(unit)),
                            None => v,
                        },
                    );
                    (p.title.clone(), text)
                })
                .collect()
        };
        SimulatorSummary {
            status,
            rows,
            details: fields(&view.properties),
            configuration: fields(&view.settings_properties),
        }
    }
}

impl crate::view_panel::ViewPanel {
    /// Wake an otherwise idle terminal once when its estimate expires.
    pub fn expire_simulator_progress(&mut self, now: Instant) -> bool {
        if let crate::view_panel::ViewState::NodeProperties { panel, .. } = &mut self.state
            && panel.progress.rate.is_some()
            && panel.progress.rate(now).is_none()
        {
            panel.progress.rate = None;
            return true;
        }
        false
    }

    pub fn is_simulator(&self) -> bool {
        matches!(&self.state, crate::view_panel::ViewState::NodeProperties {spec,..} if spec.is_simulator())
    }

    pub fn simulator_summary(&self, snapshot: &ClientSnapshot) -> Option<SimulatorSummary> {
        match &self.state {
            crate::view_panel::ViewState::NodeProperties { spec, panel, .. }
                if spec.is_simulator() =>
            {
                Some(panel.summary(snapshot, spec))
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn only_distinct_running_replies_with_a_common_epoch_produce_a_rate() {
        let start = Instant::now();
        let first = Sample {
            instance: 1,
            generation: 1,
            token: 3,
            sequence: 10,
            at: start,
        };
        let next = Sample {
            token: 4,
            sequence: 30,
            at: start + Duration::from_secs(2),
            ..first
        };
        let mut progress = Progress::default();
        progress.observe(Some(first));
        progress.observe(Some(Sample {
            at: start + Duration::from_secs(1),
            ..first
        }));
        assert_eq!(progress.rate(next.at), None);
        progress.observe(Some(next));
        assert_eq!(progress.rate(next.at), Some(10.0));
        let stale = next.at + Duration::from_secs(11);
        progress.observe(Some(Sample { at: stale, ..next }));
        assert_eq!(progress.rate(stale), None);
        for discontinuity in [
            Sample {
                instance: 2,
                ..next
            },
            Sample {
                generation: 2,
                ..next
            },
            Sample {
                sequence: 9,
                ..next
            },
            Sample { at: stale, ..next },
        ] {
            progress.observe(None);
            progress.observe(Some(first));
            progress.observe(Some(discontinuity));
            assert_eq!(progress.rate(discontinuity.at), None);
        }
        let held = Acquisition {
            token: Some(0),
            ..Default::default()
        };
        assert_eq!(held.status(), "Awaiting acknowledgement");
        assert!(held.sample(start).is_none());
    }
}
