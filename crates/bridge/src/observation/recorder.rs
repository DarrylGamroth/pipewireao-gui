//! Optional, read-only leases for the configured charts on the default remote.
//! The shared observation worker copies samples. This thread only reconciles leases.
use super::*;
use crate::backend::{Profile, SubscriptionRequest, observation::admit_subscription};
use pipewireao_gui::operator_view::{OperatorViewDocument, OperatorViewSpec};
use std::{sync::mpsc, thread};

pub(crate) struct Recorder {
    stop: mpsc::Sender<()>,
    join: Option<thread::JoinHandle<()>>,
}

#[derive(Default, Copy, Clone)]
pub(super) struct Clocks {
    pub pts: bool,
    pub period: Option<f64>,
}
type Bindings = BTreeMap<(String, String), Clocks>;

fn bindings(doc: &OperatorViewDocument) -> Bindings {
    let mut wanted = Bindings::new();
    for view in doc.views() {
        let OperatorViewSpec::TimeSeries(chart) = view else {
            continue;
        };
        let b = &chart.source;
        if chart.egui.as_ref().is_some_and(|p| p.indicator.is_some())
            || chart.expected_schema == pipewireao_gui::schemas::WELCH_PSD_F64_V1
            || b.trigger_state.is_some()
            || b.optical_classification.is_some()
        {
            continue;
        }
        let clocks = wanted
            .entry((b.node_name.clone(), b.media_name.clone()))
            .or_default();
        if let Some(period) = chart.sample_period_seconds {
            clocks.period = Some(clocks.period.map_or(period, |dt| dt.min(period)));
        } else {
            clocks.pts = true;
        }
    }
    wanted
}
impl Recorder {
    pub(crate) fn start(
        owner: Arc<SharedObservations>,
        doc: &OperatorViewDocument,
        seconds: f64,
    ) -> Result<Option<Arc<Self>>, String> {
        let wanted = bindings(doc);
        if wanted.is_empty() {
            return Ok(None);
        }
        if wanted.len() > MAX_SOURCES / 2 {
            return Err("Too many chart history sources (maximum 8)".into());
        }
        let (stop, rx) = mpsc::channel();
        let join = thread::Builder::new()
            .name("chart-history".into())
            .spawn(move || {
                let mut leases = BTreeMap::new();
                let mut registry = None;
                loop {
                    if registry.is_none() {
                        registry = owner.read_only_registry().ok();
                    }
                    if let Some(s) = registry.as_ref().map(|r| r.snapshot()) {
                        if owner.ready(&s) && s.connection_status == ConnectionStatus::Connected {
                            let requests = requests(&s, &wanted);
                            leases.retain(|id, l: &mut Observation| {
                                requests.contains_key(id)
                                    && l.verify_context(&s).is_ok()
                                    && l.poll().is_ok()
                            });
                            for (id, (request, clocks)) in requests {
                                if let std::collections::btree_map::Entry::Vacant(slot) =
                                    leases.entry(id)
                                    && let Ok(lease) = owner.subscribe_selected(&s, &request, true)
                                {
                                    lease.retain_history(seconds, clocks);
                                    slot.insert(lease);
                                }
                            }
                        } else {
                            leases.clear();
                            if s.connection_status == ConnectionStatus::Disconnected {
                                registry = None;
                            }
                        }
                    }
                    if !matches!(
                        rx.recv_timeout(Duration::from_millis(500)),
                        Err(mpsc::RecvTimeoutError::Timeout)
                    ) {
                        break;
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Some(Arc::new(Self {
            stop,
            join: Some(join),
        })))
    }
}
fn requests(
    s: &GraphSnapshot,
    wanted: &Bindings,
) -> BTreeMap<NodeIdentity, (SubscriptionRequest, Clocks)> {
    wanted
        .iter()
        .filter_map(|((name, media), clocks)| {
            let mut matches = s
                .nodes
                .iter()
                .filter(|n| n.name == *name && n.media_name == *media);
            let n = matches.next()?;
            if matches.next().is_some() {
                return None;
            }
            let source = NodeIdentity::with_object_serial(
                ConnectionGeneration(s.generation),
                u64::from(n.id),
                n.object_serial,
            );
            let request = SubscriptionRequest {
                source,
                kind: ObservationKind::NdArray,
                period: POLL,
                port: None,
                selection: Default::default(),
            };
            admit_subscription(s, Profile::Full, &request).ok()?;
            Some((source, (request, *clocks)))
        })
        .collect()
}
impl Drop for Recorder {
    fn drop(&mut self) {
        let _ = self.stop.send(());
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipewire_worker::NodeSnapshot;
    use pipewireao_gui::operator_view::{ConfigLimits, parse_and_validate};

    fn charts(nodes: impl IntoIterator<Item = String>) -> OperatorViewDocument {
        let mut yaml = String::from("schema_version: 11\nview:\n");
        for (id, node) in nodes.into_iter().enumerate() {
            yaml.push_str(&format!(
                r#"- id: chart-{id}
  title: Chart {id}
  kind: time_series
  source: {{node_name: {node}, media_name: values}}
  expected_schema: measurements/1
  units: nm
  channels: [{{index: 0, title: X}}]
"#
            ));
        }
        parse_and_validate(&yaml, ConfigLimits::DEFAULT).unwrap()
    }

    #[test]
    fn recorder_reserves_half_the_readers_and_releases_its_owner_on_stop() {
        let owner = Arc::new(SharedObservations::new("chart-test-absent".into()));
        let sources = |count| charts((0..count).map(|i| format!("owner-{i}")));
        let limit = MAX_SOURCES / 2;
        assert!(Recorder::start(owner.clone(), &sources(limit + 1), 10.).is_err());
        assert_eq!(Arc::strong_count(&owner), 1);
        let recorder = Recorder::start(owner.clone(), &sources(limit), 10.)
            .unwrap()
            .unwrap();
        assert_eq!(Arc::strong_count(&owner), 2);
        drop(recorder);
        assert_eq!(Arc::strong_count(&owner), 1);
    }

    #[test]
    fn history_uses_the_union_of_shared_chart_clocks() {
        let source = r#"  source: {node_name: sensor, media_name: signal}
  expected_schema: measurements/1
  units: nm
  channels: [{index: 0, title: X}]"#;
        let mut yaml = String::from("schema_version: 11\nview:\n");
        for (index, period) in [Some(0.004), Some(0.002), None].into_iter().enumerate() {
            yaml.push_str(&format!(
                "- id: v{index}\n  kind: time_series\n  title: Test\n{source}\n"
            ));
            if let Some(dt) = period {
                yaml.push_str(&format!("  sample_period_seconds: {dt}\n"));
            }
        }
        let doc = parse_and_validate(&yaml, ConfigLimits::DEFAULT).unwrap();
        let map = bindings(&doc);
        assert_eq!(map.len(), 1);
        let clocks = map.values().next().unwrap();
        assert_eq!(clocks.period, Some(0.002));
        assert!(clocks.pts);
    }

    #[test]
    fn only_unique_current_chart_bindings_create_read_only_demands() {
        let doc = charts(["owner".into(), "owner".into()]);
        let wanted = bindings(&doc);
        assert_eq!(wanted.len(), 1);
        let mut graph = GraphSnapshot {
            generation: 11,
            connection_status: ConnectionStatus::Connected,
            nodes: vec![NodeSnapshot {
                id: 3,
                object_serial: Some(9),
                media_class: "Data/Source".into(),
                name: "owner".into(),
                media_name: "values".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let current = requests(&graph, &wanted);
        let key = NodeIdentity::with_object_serial(ConnectionGeneration(11), 3, Some(9));
        assert_eq!(current[&key].0.kind, ObservationKind::NdArray);
        assert!(current[&key].0.selection.is_raw());
        graph.nodes.push(graph.nodes[0].clone());
        assert!(requests(&graph, &wanted).is_empty());
        graph.nodes.pop();
        graph.nodes[0].object_serial = None;
        assert!(requests(&graph, &wanted).is_empty());
        graph.nodes[0].object_serial = Some(10);
        assert!(!requests(&graph, &wanted).contains_key(&key));
        graph.connection_status = ConnectionStatus::Disconnected;
        assert!(requests(&graph, &wanted).is_empty());
    }

    #[test]
    fn history_recorder_trims_existing_and_new_samples_without_consuming_another_reader() {
        use pipewireao_gui::client::{
            HistoryReader, NdArrayElementType, NdArrayFrameSnapshot, NdArrayLayout, SampleBytes,
            SampleHeader,
        };
        let hub = SharedObservations::new("test".into());
        let source = NodeIdentity::with_object_serial(ConnectionGeneration(1), 3, Some(9));
        let frame = |seq: u64| NdArrayFrameSnapshot {
            source,
            sample_revision: seq,
            header: Some(SampleHeader {
                sequence: seq,
                timestamp_nanoseconds: Some(seq as i64 * 1_000_000_000),
                offset: 0,
                flags: 0,
                discontinuity: false,
                corrupted: false,
            }),
            acquisition: None,
            optical_classification: None,
            trigger_classification: None,
            metadata_records: vec![],
            native_shape: vec![1],
            native_rank: 1,
            rows: 1,
            columns: 1,
            element_type: NdArrayElementType::U8,
            layout: NdArrayLayout::RowMajor,
            schema: "recording/test".into(),
            bytes: Arc::new(SampleBytes::new(vec![seq as u8])),
        };
        let sample = |n| SampleSnapshot::NdArray(frame(n));
        let subscribe = || {
            hub.subscribe_owned_for_test(
                source,
                ObservationKind::NdArray,
                POLL,
                (1..=3).map(sample),
            )
            .unwrap()
        };
        let user = subscribe();
        let recorder = subscribe();
        let mut reader = HistoryReader::new(true);
        recorder.retain_history(
            1.,
            Clocks {
                pts: true,
                period: None,
            },
        );
        let prefix = user.history(&frame(3), &mut reader);
        assert_eq!(prefix.len(), 18);
        assert_eq!(prefix[17], 2);
        let publish = |n| {
            user.entry
                .state
                .lock()
                .unwrap()
                .publish_raw(Arc::new(sample(n)))
        };
        publish(4);
        assert!(user.history(&frame(4), &mut reader).is_empty());
        let late = subscribe();
        assert_eq!(
            late.history(&frame(4), &mut HistoryReader::new(true))[17],
            3
        );
        drop(recorder);
        publish(5);
        assert_eq!(
            late.history(&frame(5), &mut HistoryReader::new(true)).len(),
            36
        );
        assert_eq!(user.poll().unwrap().unwrap().sample_revision(), 5);
    }
}
