//! Read-only expansion of RTC-owned filter graphs embedded in PipeWire nodes.
use crate::{
    client::{ClientSnapshot, ConnectionGeneration, ConnectionStatus, NodeIdentity, NodeSnapshot},
    rtc::RtcSnapshot,
};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

const PROPERTY: &str = "pipewireao.rtc.session.graphs";
const DIGEST: &str = "pipewireao.rtc.session.graphs.sha256";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Publication {
    schema_version: u32,
    graphs: Vec<Graph>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Graph {
    name: String,
    backend: String,
    nodes: Vec<Stage>,
    links: Vec<Link>,
    inputs: Vec<Boundary>,
    outputs: Vec<Boundary>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Stage {
    name: String,
    label: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Link {
    output: String,
    input: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Boundary {
    name: String,
    endpoint: String,
}

fn valid(s: &str) -> bool {
    !s.trim().is_empty() && s.len() <= 256 && !s.chars().any(char::is_control)
}

pub struct Details {
    pub title: String,
    pub rows: Vec<String>,
    pub expanded: bool,
}

impl Graph {
    fn details(&self) -> Option<Details> {
        if !valid(&self.name)
            || !matches!(self.backend.as_str(), "Julia" | "FGN")
            || self.nodes.is_empty()
        {
            return None;
        }
        let mut names = BTreeSet::new();
        let mut rows = Vec::new();
        for node in &self.nodes {
            if !valid(&node.name) || !valid(&node.label) || !names.insert(node.name.as_str()) {
                return None;
            }
            rows.push(format!("{} · {}", node.name, node.label));
        }
        let known = |s: &str| {
            valid(s)
                && match s.split_once(':') {
                    Some((stage, port)) => names.contains(stage) && !port.is_empty(),
                    None => names.contains(s),
                }
        };
        if !self.links.is_empty() {
            rows.push("Links".into());
        }
        for link in &self.links {
            if !known(&link.output) || !known(&link.input) {
                return None;
            }
            rows.push(format!("  {} → {}", link.output, link.input));
        }
        for (heading, ports) in [("Inputs", &self.inputs), ("Outputs", &self.outputs)] {
            if !ports.is_empty() {
                rows.push(heading.into());
            }
            for port in ports {
                if !valid(&port.name) || !known(&port.endpoint) {
                    return None;
                }
                let (a, b) = if heading == "Inputs" {
                    (&port.name, &port.endpoint)
                } else {
                    (&port.endpoint, &port.name)
                };
                rows.push(format!("  {a} → {b}"));
            }
        }
        Some(Details {
            title: format!(
                "{} · {} · {} stages",
                self.name,
                self.backend,
                self.nodes.len()
            ),
            rows,
            expanded: false,
        })
    }
}

#[derive(Default)]
pub struct GraphExpansion {
    revision: Option<(ConnectionGeneration, u64, u64, String)>,
    publication: Option<(NodeIdentity, String)>,
    details: BTreeMap<NodeIdentity, Details>,
}
impl GraphExpansion {
    pub fn view(&self, node: &NodeSnapshot) -> Option<&Details> {
        self.details.get(&node.identity?)
    }
    pub fn toggle(&mut self, id: NodeIdentity) {
        if let Some(info) = self.details.get_mut(&id) {
            info.expanded = !info.expanded;
        }
    }
    pub fn sync(&mut self, snapshot: &ClientSnapshot, rtc: &RtcSnapshot, session_matches: bool) {
        let (Some(generation), Some(session)) = (
            snapshot.connection_generation,
            rtc.session_id.as_deref().filter(|s| {
                !s.is_empty()
                    && session_matches
                    && rtc.connected
                    && rtc.fresh_status
                    && snapshot.connection_status == ConnectionStatus::Connected
            }),
        ) else {
            *self = Self::default();
            return;
        };
        if self.revision.as_ref().is_some_and(|(g, r, t, id)| {
            (*g, *r, *t, id.as_str())
                == (generation, snapshot.graph_revision, rtc.generation, session)
        }) {
            return;
        }
        let same_session = self.revision.as_ref().is_some_and(|(g, _, t, id)| {
            (*g, *t, id.as_str()) == (generation, rtc.generation, session)
        });
        self.revision = Some((
            generation,
            snapshot.graph_revision,
            rtc.generation,
            session.into(),
        ));
        let old = std::mem::take(&mut self.details);
        let previous = self.publication.take();
        let mut endpoints = snapshot.nodes.iter().filter(|node| {
            let props = &node.info_properties;
            props
                .get("pipewireao.rtc-control.profile")
                .is_some_and(|v| v == "pipewireao.rtc.session/1")
                && props
                    .get("pipewireao.rtc.session.session-uuid")
                    .is_some_and(|v| v == session)
        });
        let Some(endpoint) = endpoints.next() else {
            return;
        };
        let current = |id: &NodeIdentity| {
            id.connection_generation == generation && id.object_serial.is_some()
        };
        let Some(owner) = endpoint.identity.filter(current) else {
            return;
        };
        if endpoints.next().is_some() {
            return;
        }
        let props = &endpoint.info_properties;
        let (Some(json), Some(hash)) = (props.get(PROPERTY), props.get(DIGEST)) else {
            return;
        };
        if json.len() > 65536 || hash != &format!("{:x}", Sha256::digest(json.as_bytes())) {
            return;
        }
        let Ok(publication) = serde_json::from_str::<Publication>(json) else {
            return;
        };
        if publication.schema_version != 1 {
            return;
        }
        let key = (owner, hash.clone());
        let retain = same_session && previous.as_ref() == Some(&key);
        let mut details = BTreeMap::new();
        let mut names = BTreeSet::new();
        for graph in &publication.graphs {
            let Some(mut info) = graph.details() else {
                return;
            };
            if !names.insert(&graph.name) {
                return;
            }
            let mut nodes = snapshot.nodes.iter().filter(|node| node.name == graph.name);
            let Some(id) = nodes.next().and_then(|node| node.identity).filter(current) else {
                continue;
            };
            if nodes.next().is_some() || id == owner {
                continue;
            }
            info.expanded = retain && old.get(&id).is_some_and(|d| d.expanded);
            details.insert(id, info);
        }
        self.publication = Some(key);
        self.details = details;
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::Arc;
    pub(crate) const SAMPLE: &str = r#"{"schema_version":1,"graphs":[{"name":"compute","backend":"Julia","nodes":[{"name":"a","label":"Gain"},{"name":"b","label":"Sink"}],"links":[{"output":"a:x","input":"b:y"}],"inputs":[{"name":"raw","endpoint":"a:raw"}],"outputs":[{"name":"result","endpoint":"b:out"}]}]}"#;
    pub(crate) fn fixture(json: &str, name: &str) -> (ClientSnapshot, RtcSnapshot) {
        let generation = ConnectionGeneration(2);
        let node = |name: &str, id| NodeSnapshot {
            name: name.into(),
            identity: Some(NodeIdentity::with_object_serial(
                generation,
                id,
                Some(id + 20),
            )),
            ..Default::default()
        };
        let mut owner = node("owner", 1);
        owner.info_properties = Arc::new(BTreeMap::from([
            (
                "pipewireao.rtc-control.profile".into(),
                "pipewireao.rtc.session/1".into(),
            ),
            (
                "pipewireao.rtc.session.session-uuid".into(),
                "session".into(),
            ),
            (PROPERTY.into(), json.into()),
            (
                DIGEST.into(),
                format!("{:x}", Sha256::digest(json.as_bytes())),
            ),
        ]));
        let snapshot = ClientSnapshot {
            connection_generation: Some(generation),
            connection_status: ConnectionStatus::Connected,
            nodes: vec![owner, node(name, 2)],
            ..Default::default()
        };
        let rtc = RtcSnapshot {
            session_id: Some("session".into()),
            connected: true,
            fresh_status: true,
            ..Default::default()
        };
        (snapshot, rtc)
    }
    #[test]
    fn verified_topology_tracks_identified_nodes() {
        let (mut snapshot, mut rtc) = fixture(SAMPLE, "compute");
        let mut graphs = GraphExpansion::default();
        graphs.sync(&snapshot, &rtc, true);
        graphs.toggle(snapshot.nodes[1].identity.unwrap());
        snapshot.graph_revision += 1;
        graphs.sync(&snapshot, &rtc, true);
        let info = graphs.view(&snapshot.nodes[1]).unwrap();
        assert!(info.expanded);
        assert_eq!(
            info.rows,
            [
                "a · Gain",
                "b · Sink",
                "Links",
                "  a:x → b:y",
                "Inputs",
                "  raw → a:raw",
                "Outputs",
                "  b:out → result"
            ]
        );
        snapshot.graph_revision += 1;
        snapshot.nodes[1].identity.as_mut().unwrap().object_serial = Some(100);
        graphs.sync(&snapshot, &rtc, true);
        assert!(!graphs.view(&snapshot.nodes[1]).unwrap().expanded);
        rtc.fresh_status = false;
        graphs.sync(&snapshot, &rtc, true);
        assert!(graphs.details.is_empty());
        rtc.fresh_status = true;
        snapshot.nodes.push(snapshot.nodes[1].clone());
        graphs.sync(&snapshot, &rtc, true);
        assert!(graphs.details.is_empty());
    }
    #[test]
    fn invalid_and_unverified_publications_do_not_attach() {
        for json in [
            SAMPLE.replace("b:y", "c:y"),
            SAMPLE.replace("Julia", "unknown"),
            SAMPLE.replace("schema_version\":1", "schema_version\":2"),
            SAMPLE.replace("Gain", ""),
            " ".repeat(65537),
        ] {
            let (snapshot, rtc) = fixture(&json, "compute");
            let mut graphs = GraphExpansion::default();
            graphs.sync(&snapshot, &rtc, true);
            assert!(graphs.details.is_empty());
        }
        let (mut snapshot, rtc) = fixture(&SAMPLE.replace("Julia", "FGN"), "compute");
        let mut graphs = GraphExpansion::default();
        graphs.sync(&snapshot, &rtc, false);
        assert!(graphs.details.is_empty());
        graphs.sync(&snapshot, &rtc, true);
        assert!(
            graphs
                .view(&snapshot.nodes[1])
                .unwrap()
                .title
                .contains("FGN")
        );
        snapshot.graph_revision += 1;
        Arc::make_mut(&mut snapshot.nodes[0].info_properties).insert(DIGEST.into(), "wrong".into());
        graphs.sync(&snapshot, &rtc, true);
        assert!(graphs.details.is_empty());
    }
}
