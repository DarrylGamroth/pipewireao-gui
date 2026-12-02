//! Browser metadata revisions include explicit RTC capability changes.
use crate::client::{ConnectionGeneration, NodeIdentity, NodeSnapshot, PropInfoSnapshot};
use std::collections::BTreeSet;

pub(super) const MAX_SOURCES: usize = 64;

pub(super) struct Sources {
    pub(super) all: BTreeSet<NodeIdentity>,
    pub(super) rtc: BTreeSet<NodeIdentity>,
}

/// Admit unique current identities for declared graphs independently of inspector selection.
/// Ambiguous or replaced graph nodes remain unavailable until explicitly resolved.
pub(super) fn sources(
    nodes: &[NodeSnapshot],
    generation: ConnectionGeneration,
    inspector: Option<NodeIdentity>,
    graphs: &[String],
) -> Result<Sources, String> {
    if graphs.len() > MAX_SOURCES || graphs.iter().any(|name| name.len() > 4096) {
        return Err("RTC graph control metadata exceeds its source limit".into());
    }
    let valid = |identity: NodeIdentity| {
        identity.connection_generation == generation && identity.object_serial.is_some()
    };
    let mut rtc = BTreeSet::new();
    for graph in graphs {
        let mut matches = nodes.iter().filter(|node| node.name == *graph);
        if let Some(node) = matches.next()
            && matches.next().is_none()
            && let Some(identity) = node.identity.filter(|identity| valid(*identity))
        {
            rtc.insert(identity);
        }
    }
    let mut all = rtc.clone();
    if let Some(inspector) = inspector.filter(|identity| valid(*identity))
        && nodes.iter().any(|node| node.identity == Some(inspector))
    {
        all.insert(inspector);
    }
    if all.len() > MAX_SOURCES {
        return Err("Control metadata source limit exceeded".into());
    }
    Ok(Sources { all, rtc })
}

#[derive(Default)]
pub(super) struct Controls {
    enabled: bool,
    // Presentation metadata identity only. Native Param revisions remain in
    // ControlCache and Registry and continue to correlate native read replies.
    revision: u64,
}

impl Controls {
    pub(super) fn set_enabled(&mut self, enabled: bool) -> Result<bool, String> {
        if self.enabled == enabled {
            return Ok(false);
        }
        self.changed()?;
        self.enabled = enabled;
        Ok(true)
    }

    pub(super) fn changed(&mut self) -> Result<(), String> {
        self.revision = self
            .revision
            .checked_add(1)
            .ok_or("browser control revision exhausted")?;
        Ok(())
    }

    pub(super) fn native_revision(
        &self,
        projected: u64,
        native: Option<u64>,
    ) -> Result<u64, String> {
        if projected != self.revision {
            return Err("Engineering property projection changed".into());
        }
        native.ok_or_else(|| "Native PropInfo revision is unavailable".into())
    }

    pub(super) fn project(&self, native: &[PropInfoSnapshot]) -> (u64, Vec<PropInfoSnapshot>) {
        let mut properties = native.to_vec();
        for info in &mut properties {
            info.writable &= self.enabled;
        }
        (self.revision, properties)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::*;
    use std::collections::BTreeMap;

    fn node(id: u64, name: &str) -> NodeSnapshot {
        NodeSnapshot {
            identity: Some(NodeIdentity::with_object_serial(
                ConnectionGeneration(1),
                id,
                Some(id + 100),
            )),
            name: name.into(),
            ..Default::default()
        }
    }

    #[test]
    fn rtc_graph_sources_are_independent_of_inspector_and_deduplicate_shared_identity() {
        let nodes = vec![
            node(3, "session"),
            node(42, "processing"),
            node(71, "camera"),
        ];
        let graph = nodes[1].identity.unwrap();
        let initial = sources(
            &nodes,
            ConnectionGeneration(1),
            nodes[0].identity,
            &["processing".into()],
        )
        .unwrap();
        assert_eq!(
            initial.all,
            BTreeSet::from([nodes[0].identity.unwrap(), graph])
        );
        assert_eq!(initial.rtc, BTreeSet::from([graph]));
        let moved = sources(
            &nodes,
            ConnectionGeneration(1),
            nodes[2].identity,
            &["processing".into()],
        )
        .unwrap();
        assert!(
            moved.rtc.contains(&graph),
            "changing inspector must retain declared RTC graph metadata"
        );
        assert!(!moved.all.contains(&nodes[0].identity.unwrap()));
        let same = sources(
            &nodes,
            ConnectionGeneration(1),
            Some(graph),
            &["processing".into()],
        )
        .unwrap();
        assert_eq!(same.all.len(), 1);
        let readonly = sources(&nodes, ConnectionGeneration(1), nodes[0].identity, &[]).unwrap();
        assert_eq!(readonly.all, BTreeSet::from([nodes[0].identity.unwrap()]));
        assert!(readonly.rtc.is_empty());
    }

    #[test]
    fn rtc_metadata_admission_rejects_ambiguity_stale_identity_and_capacity_overflow() {
        let mut nodes = vec![node(42, "processing")];
        assert!(
            sources(
                &nodes,
                ConnectionGeneration(2),
                None,
                &["processing".into()]
            )
            .unwrap()
            .all
            .is_empty()
        );
        nodes.push(node(43, "processing"));
        assert!(
            sources(
                &nodes,
                ConnectionGeneration(1),
                None,
                &["processing".into()]
            )
            .unwrap()
            .all
            .is_empty()
        );
        let graphs = (0..MAX_SOURCES)
            .map(|index| format!("graph-{index}"))
            .collect::<Vec<_>>();
        let mut nodes = graphs
            .iter()
            .enumerate()
            .map(|(index, name)| node(index as u64, name))
            .collect::<Vec<_>>();
        assert_eq!(
            sources(&nodes, ConnectionGeneration(1), None, &graphs)
                .unwrap()
                .all
                .len(),
            MAX_SOURCES
        );
        nodes.push(node(1000, "inspector"));
        assert!(
            sources(
                &nodes,
                ConnectionGeneration(1),
                nodes.last().unwrap().identity,
                &graphs
            )
            .is_err()
        );
        assert!(
            sources(
                &nodes,
                ConnectionGeneration(1),
                None,
                &vec!["processing".into(); MAX_SOURCES + 1]
            )
            .is_err()
        );
    }

    #[test]
    fn capability_changes_reach_real_reducer_at_unchanged_native_revisions() {
        let source = NodeIdentity::new(ConnectionGeneration(1), 42);
        let key = PropertyKey::Name("loop:gain".into());
        let info = PropInfoSnapshot {
            key: key.clone(),
            name: "loop:gain".into(),
            display_name: None,
            description: None,
            group: None,
            visibility: Some(PropertyVisibility::Beginner),
            shape: PropertyShape::Boolean { default: false },
            writable: true,
            role: PropertyRole::Value,
        };
        let mut metadata = Controls::default();
        metadata.changed().unwrap();
        let mut model = ClientModel::default();
        for (index, enabled) in [false, true, false].into_iter().enumerate() {
            metadata.set_enabled(enabled).unwrap();
            let (revision, properties) = metadata.project(std::slice::from_ref(&info));
            model.reduce_event(AdapterEvent::Graph {
                generation: ConnectionGeneration(1),
                revision: index as u64 + 1,
                snapshot: GraphSnapshot {
                    connection_status: ConnectionStatus::Connected,
                    nodes: vec![NodeSnapshot {
                        identity: Some(source),
                        name: "processing".into(),
                        has_controls: true,
                        ..Default::default()
                    }],
                    controls: vec![SourceControlObservation {
                        source,
                        prop_info_revision: revision,
                        properties,
                        props: Some(PropsObservation {
                            revision: 5,
                            kind: PropsObservationKind::CompleteSnapshot,
                            values: BTreeMap::from([(key.clone(), PropertyValue::Boolean(false))]),
                        }),
                        diagnostic: None,
                    }],
                    ..Default::default()
                },
            });
            let control = model.snapshot().controls_for(source).unwrap();
            assert_eq!(control.properties[0].info.writable, enabled);
            assert_eq!(
                control.properties[0].observed,
                ObservedPropertyValue::Value(PropertyValue::Boolean(false))
            );
        }
        assert!(
            info.writable,
            "projection must retain original native metadata"
        );
    }
}

#[cfg(test)]
mod engineering_tests {
    use super::*;
    #[test]
    fn projection_revisions_are_checked_locally_then_translated_to_native_counter() {
        let mut controls = Controls::default();
        controls.set_enabled(true).unwrap();
        assert_eq!(controls.native_revision(1, Some(40)).unwrap(), 40);
        controls.changed().unwrap();
        assert!(controls.native_revision(1, Some(40)).is_err());
        assert_eq!(controls.native_revision(2, Some(40)).unwrap(), 40);
    }
}
