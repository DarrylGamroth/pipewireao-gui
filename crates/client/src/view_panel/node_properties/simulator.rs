//! Acknowledged plant state and optional frame-based progress, independent of RTC lifecycle.
use super::{NodePropertiesPanel, SNAPSHOT_PREFIX, property_value};
use crate::{
    client::{ClientIntent, ClientSnapshot, NodeIdentity, NodeSnapshot, ObservationKind},
    operator_view::{NodePropertiesView, OperatorViewDocument, OperatorViewSpec},
    units::DisplayUnit,
    view_panel::{ViewBinding, request_observation_intent, stop_observation_intent},
};
use web_time::Instant;

const MODEL: &str = "aos.simulation.";
const RMS_SCHEMA: &str = "pipewireao/pupil-opd-rms-nm-f32/1";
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

/// Shared display rows. The RTC session owns lifecycle commands.
pub struct SimulatorSummary {
    pub status: &'static str,
    pub rows: Vec<(&'static str, String)>,
    pub details: Vec<(String, String)>,
    pub configuration: Vec<(String, String)>,
}

impl SimulatorSummary {
    pub const NOTE: &'static str = "Last acknowledged snapshot";
    pub const HELP: &'static str = "Acquisition is the last source reply. Refresh requests RTC status. Start, Stop and Reset affect the entire RTC session. Model time uses the sequence and model period. Progress uses the configured wavefront RMS frame sequence when available, otherwise successive running replies. Estimates expire after 10 s.";
}

#[derive(Clone, Copy)]
struct Sample {
    instance: i64,
    generation: u64,
    token: i64,
    stream: Option<NodeIdentity>,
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
            && old.stream == new.stream
            && old.sequence <= new.sequence
        {
            if new.stream.is_some() && new.sequence == old.sequence
                || new.stream.is_none() && new.token == old.token
            {
                return;
            }
            let seconds = new.at.saturating_duration_since(old.at).as_secs_f64();
            // Accumulate fast frames over a wall-clock interval. Multiple frames
            // can be delivered in a single poll, including at identical times.
            if seconds < 0.1 {
                return;
            }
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
            stream: None,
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
    /// Only pair an unambiguous simulator and a model-clock RMS chart in its group.
    pub(in crate::view_panel) fn configure_progress(
        &mut self,
        document: &OperatorViewDocument,
        view: &NodePropertiesView,
    ) {
        if !view.is_simulator() || view.group.is_none() {
            return;
        }
        let mut clocks = document.views().iter().filter_map(|spec| match spec {
            OperatorViewSpec::TimeSeries(chart)
                if chart.group == view.group
                    && chart.expected_schema == RMS_SCHEMA
                    && chart.source.trigger_state.is_none()
                    && chart.source.optical_classification.is_none() =>
            {
                Some(chart)
            }
            _ => None,
        });
        if let Some(clock) = clocks.next()
            && clocks.next().is_none()
            && let Some(period) = clock.sample_period_seconds
            && !document.views().iter().any(|spec| {
                matches!(spec, OperatorViewSpec::NodeProperties(other)
                if other.id != view.id && other.group == view.group && other.is_simulator())
            })
        {
            self.progress_binding = Some((clock.source.clone(), period));
        }
    }

    pub(in crate::view_panel) fn request_progress(
        &self,
        id: &str,
        intents: &mut Vec<ClientIntent>,
    ) {
        if self.progress_binding.is_some() {
            intents.push(match self.progress_source {
                Some(source) => request_observation_intent(
                    id,
                    ViewBinding::Source,
                    ObservationKind::NdArray,
                    source,
                ),
                None => stop_observation_intent(id, ViewBinding::Source, ObservationKind::NdArray),
            });
        }
    }

    pub(in crate::view_panel) fn stop_progress(
        &mut self,
        id: &str,
        intents: &mut Vec<ClientIntent>,
    ) {
        if self.progress_binding.is_some() {
            intents.push(stop_observation_intent(
                id,
                ViewBinding::Source,
                ObservationKind::NdArray,
            ));
            self.progress = Progress::default();
        }
    }

    pub(in crate::view_panel) fn observe_progress(
        &mut self,
        snapshot: &ClientSnapshot,
        view: &NodePropertiesView,
        now: Instant,
    ) {
        let node = self.node(snapshot, &view.source);
        self.progress_source = self
            .progress_binding
            .as_ref()
            .and_then(|(binding, period)| {
                let nanos = property_value(snapshot, node?, "aos.simulation.model-period-ns")?
                    .parse::<u64>()
                    .ok()?;
                if nanos == 0 || (period * 1e9 - nanos as f64).abs() >= 0.5 {
                    return None;
                }
                snapshot.resolve_ndarray_source(binding)?.identity
            });
        let sample = node
            .and_then(|node| Acquisition::read(snapshot, node).sample(now))
            .and_then(|mut sample| {
                if let Some(source) = self.progress_source {
                    let frame = snapshot.ndarray_frame(source)?;
                    let header = frame.header.as_ref()?;
                    if frame.schema != RMS_SCHEMA || header.corrupted {
                        return None;
                    }
                    sample.stream = Some(source);
                    sample.sequence = header.sequence;
                }
                Some(sample)
            });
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
        let now = Instant::now();
        let rate = acq.sample(now).and_then(|_| self.progress.rate(now));
        rows.push((
            "Est. progress",
            rate.map_or_else(|| "—".into(), |rate| format!("{rate:.1} frames/s")),
        ));
        rows.push((
            "Est. real time",
            rate.zip(period).map_or_else(
                || "—".into(),
                |(rate, ns)| format!("{:.3}×", rate * ns * 1e-9),
            ),
        ));

        for (name, title) in [
            ("mode", "Model"),
            ("profile", "Profile"),
            ("backend", "Backend"),
            ("device", "Device"),
        ] {
            let key = format!("{MODEL}{name}");
            if let Some(text) = get(&key) {
                rows.push((title, crate::property_display::value(&key, text)));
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
                    (
                        crate::property_display::title(p).to_owned(),
                        crate::property_display::readout(p, get(&p.name)),
                    )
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
            stream: None,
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
