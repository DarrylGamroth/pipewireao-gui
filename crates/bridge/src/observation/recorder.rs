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

fn bindings(doc: &OperatorViewDocument) -> BTreeSet<(String, String)> {
    doc.views()
        .iter()
        .filter_map(|v| {
            let OperatorViewSpec::TimeSeries(chart) = v else {
                return None;
            };
            let b = &chart.source;
            (chart.egui.as_ref().is_none_or(|p| p.indicator.is_none())
                && chart.expected_schema != pipewireao_gui::schemas::WELCH_PSD_F64_V1
                && b.trigger_state.is_none()
                && b.optical_classification.is_none())
            .then(|| (b.node_name.clone(), b.media_name.clone()))
        })
        .collect()
}
impl Recorder {
    pub(crate) fn start(
        owner: Arc<SharedObservations>,
        doc: &OperatorViewDocument,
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
                            for (id, request) in requests {
                                if let std::collections::btree_map::Entry::Vacant(slot) =
                                    leases.entry(id)
                                    && let Ok(lease) = owner.subscribe_selected(&s, &request, true)
                                {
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
    wanted: &BTreeSet<(String, String)>,
) -> BTreeMap<NodeIdentity, SubscriptionRequest> {
    wanted
        .iter()
        .filter_map(|(name, media)| {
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
            Some((source, request))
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
        assert!(Recorder::start(owner.clone(), &sources(limit + 1)).is_err());
        assert_eq!(Arc::strong_count(&owner), 1);
        let recorder = Recorder::start(owner.clone(), &sources(limit))
            .unwrap()
            .unwrap();
        assert_eq!(Arc::strong_count(&owner), 2);
        drop(recorder);
        assert_eq!(Arc::strong_count(&owner), 1);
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
        assert_eq!(current[&key].kind, ObservationKind::NdArray);
        assert!(current[&key].selection.is_raw());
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
}
