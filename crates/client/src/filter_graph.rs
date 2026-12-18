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

#[derive(Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Publication {
    schema_version: u32,
    graphs: Vec<Graph>,
}
#[derive(Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Graph {
    pub(crate) name: String,
    pub(crate) backend: String,
    pub(crate) nodes: Vec<Stage>,
    pub(crate) links: Vec<Link>,
    pub(crate) inputs: Vec<Boundary>,
    pub(crate) outputs: Vec<Boundary>,
    #[serde(default)]
    feedback: Vec<Feedback>,
}
#[derive(Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Feedback {
    output: String,
    input: String,
    delay_frames: u32,
}
#[derive(Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Stage {
    pub(crate) name: String,
    pub(crate) label: String,
}
#[derive(Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Link {
    pub(crate) output: String,
    pub(crate) input: String,
}
#[derive(Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Boundary {
    pub(crate) name: String,
    pub(crate) endpoint: String,
}

fn valid(s: &str) -> bool {
    !s.trim().is_empty() && s.len() <= 256 && !s.chars().any(char::is_control)
}

const PARAMETERS: &str = "pipewireao.rtc.session.graphs.parameters";
const PARAMETERS_DIGEST: &str = "pipewireao.rtc.session.graphs.parameters.sha256";

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct StageParameters {
    pub configuration: BTreeMap<String, serde_json::Value>,
    pub properties: BTreeMap<String, serde_json::Value>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Parameters {
    schema_version: u32,
    topology_sha256: String,
    graphs: BTreeMap<String, BTreeMap<String, StageParameters>>,
}

impl Parameters {
    fn read(endpoint: &NodeSnapshot, hash: &str, remaining: usize) -> Option<Self> {
        let props = &endpoint.info_properties;
        let data = props.get(PARAMETERS)?;
        if data.len() > remaining
            || props.get(PARAMETERS_DIGEST)? != &format!("{:x}", Sha256::digest(data.as_bytes()))
        {
            return None;
        }
        let parameters = serde_json::from_str::<Self>(data).ok()?;
        let scalar = |v: &serde_json::Value| v.is_number() || v.is_boolean();
        if parameters.schema_version != 1
            || parameters.topology_sha256 != hash
            || !parameters
                .graphs
                .values()
                .flat_map(|g| g.values())
                .all(|stage| {
                    stage.properties.iter().all(|(k, v)| valid(k) && scalar(v))
                        && stage.configuration.iter().all(|(k, v)| {
                            valid(k)
                                && (scalar(v)
                                    || v.as_array()
                                        .is_some_and(|a| a.len() == 2 && a.iter().all(scalar)))
                        })
                })
        {
            return None;
        }
        Some(parameters)
    }
}

pub struct Details {
    pub(crate) graph: std::sync::Arc<Graph>,
    pub title: String,
    pub rows: Vec<String>,
    pub expanded: bool,
    pub(crate) delayed_link: Option<usize>,
    pub(crate) parameters: BTreeMap<String, StageParameters>,
    pub(crate) open_stages: BTreeSet<usize>,
}

impl Graph {
    fn into_details(mut self) -> Option<Details> {
        // A v2 binding is already resolved to stage endpoints by the RTC.
        // Keep a single edge list for the text and graphical renderers.
        if self.feedback.len() > 1 {
            return None;
        }
        let delayed_link = if let Some(binding) = self.feedback.pop() {
            if binding.delay_frames != 1
                || self.links.iter().any(|link| link.input == binding.input)
                || self
                    .inputs
                    .iter()
                    .any(|port| port.endpoint == binding.input)
            {
                return None;
            }
            self.links.push(Link {
                output: binding.output,
                input: binding.input,
            });
            Some(self.links.len() - 1)
        } else {
            None
        };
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
        for (index, link) in self.links.iter().enumerate() {
            if !known(&link.output) || !known(&link.input) {
                return None;
            }
            let arrow = if delayed_link == Some(index) {
                "─ z⁻¹ →"
            } else {
                "→"
            };
            rows.push(format!("  {} {arrow} {}", link.output, link.input));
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
            delayed_link,
            graph: std::sync::Arc::new(self),
            rows,
            expanded: false,
            open_stages: BTreeSet::new(),
            parameters: BTreeMap::new(),
        })
    }
}

#[derive(Default)]
pub struct GraphExpansion {
    pub(crate) selected_stage: Option<(NodeIdentity, usize)>,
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
    pub(crate) fn toggle_stage(&mut self, id: NodeIdentity, index: usize) {
        if let Some(info) = self.details.get_mut(&id)
            && info.expanded
            && index < info.graph.nodes.len()
            && !info.open_stages.remove(&index)
        {
            info.open_stages.insert(index);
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
        let selected = self.selected_stage.take();
        let mut old = std::mem::take(&mut self.details);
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
        let has_feedback = publication.graphs.iter().any(|g| !g.feedback.is_empty());
        if !matches!(
            (publication.schema_version, has_feedback),
            (1, false) | (2, true)
        ) {
            return;
        }
        let mut parameters = Parameters::read(endpoint, hash, 65536 - json.len());
        let key = (owner, hash.clone());
        let retain = same_session && previous.as_ref() == Some(&key);
        let mut details = BTreeMap::new();
        let mut names = BTreeSet::new();
        for graph in publication.graphs {
            if !names.insert(graph.name.clone()) {
                return;
            }
            let mut nodes = snapshot.nodes.iter().filter(|node| node.name == graph.name);
            let Some(id) = nodes.next().and_then(|node| node.identity).filter(current) else {
                continue;
            };
            if nodes.next().is_some() || id == owner {
                continue;
            }
            let Some(mut info) = graph.into_details() else {
                return;
            };
            if let Some(values) = parameters
                .as_mut()
                .and_then(|p| p.graphs.remove(&info.graph.name))
            {
                info.parameters = values;
            }
            if retain && let Some(previous) = old.remove(&id) {
                info.expanded = previous.expanded;
                info.open_stages = previous.open_stages;
            }
            details.insert(id, info);
        }
        self.selected_stage =
            selected.filter(|(id, _)| details.get(id).is_some_and(|d| d.expanded));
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
        graphs.toggle_stage(snapshot.nodes[1].identity.unwrap(), 1);
        snapshot.graph_revision += 1;
        graphs.sync(&snapshot, &rtc, true);
        let info = graphs.view(&snapshot.nodes[1]).unwrap();
        assert!(info.expanded);
        assert!(info.open_stages.contains(&1));
        graphs.toggle_stage(snapshot.nodes[1].identity.unwrap(), 1);
        let info = graphs.view(&snapshot.nodes[1]).unwrap();
        assert!(info.open_stages.is_empty());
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
    fn only_declared_one_frame_feedback_is_displayed() {
        let mut doc: serde_json::Value = serde_json::from_str(SAMPLE).unwrap();
        let pair = serde_json::json!({"output":"b:return","input":"a:previous","delay_frames":1});
        for (version, feedback, valid) in [
            (2, serde_json::json!([pair]), true),
            (1, serde_json::json!([pair]), false),
            (2, serde_json::json!([pair, pair]), false),
            (
                2,
                serde_json::json!([{"output":"b:return","input":"a:previous","delay_frames":2}]),
                false,
            ),
            (
                2,
                serde_json::json!([{"output":"c:return","input":"a:previous","delay_frames":1}]),
                false,
            ),
            (
                2,
                serde_json::json!([{"output":"b:return","input":"a:raw","delay_frames":1}]),
                false,
            ),
        ] {
            doc["schema_version"] = version.into();
            doc["graphs"][0]["feedback"] = feedback;
            let (snapshot, rtc) = fixture(&doc.to_string(), "compute");
            let mut graphs = GraphExpansion::default();
            graphs.sync(&snapshot, &rtc, true);
            let details = graphs.view(&snapshot.nodes[1]);
            assert_eq!(details.is_some(), valid);
            if let Some(info) = details {
                assert!(
                    info.rows
                        .iter()
                        .any(|row| row.trim() == "b:return ─ z⁻¹ → a:previous")
                );
            }
        }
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
