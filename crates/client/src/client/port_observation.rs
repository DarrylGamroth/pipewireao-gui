//! Exact graph-port selection of an existing bounded ndarray queue output.

use super::{
    ClientSnapshot, ConnectionGeneration, ConnectionStatus, GraphSnapshot, LinkSnapshot,
    NodeIdentity, NodeSnapshot, PortDirection, PortSnapshot,
};

struct PortRouteGraph<'a> {
    generation: Option<ConnectionGeneration>,
    status: ConnectionStatus,
    nodes: &'a [NodeSnapshot],
    ports: &'a [PortSnapshot],
    links: &'a [LinkSnapshot],
}

impl<'a> PortRouteGraph<'a> {
    fn from_client(snapshot: &'a ClientSnapshot) -> Self {
        Self {
            generation: snapshot.connection_generation,
            status: snapshot.connection_status,
            nodes: &snapshot.nodes,
            ports: &snapshot.ports,
            links: &snapshot.links,
        }
    }

    fn from_graph(snapshot: &'a GraphSnapshot, generation: ConnectionGeneration) -> Self {
        Self {
            generation: Some(generation),
            status: snapshot.connection_status,
            nodes: &snapshot.nodes,
            ports: &snapshot.ports,
            links: &snapshot.links,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PortObservation {
    pub node: NodeIdentity,
    pub port: PortSnapshot,
    pub source: NodeIdentity,
    pub output: PortSnapshot,
    queue_input: Option<(NodeIdentity, PortSnapshot)>,
    // Link registry ID and object serial for the selected producer route.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    link: Option<(u64, u64)>,
    queue_id: String,
}

impl PortObservation {
    /// Resolve only an existing queue output, never attach to the selected producer.
    pub fn resolve(snapshot: &ClientSnapshot, node: NodeIdentity, port_id: u64) -> Option<Self> {
        Self::resolve_in(PortRouteGraph::from_client(snapshot), node, port_id)
    }

    fn resolve_in(graph: PortRouteGraph<'_>, node: NodeIdentity, port_id: u64) -> Option<Self> {
        if graph.status != ConnectionStatus::Connected
            || graph.generation != Some(node.connection_generation)
            || node.object_serial.is_none()
        {
            return None;
        }
        let selected = unique(
            graph
                .nodes
                .iter()
                .filter(|current| current.identity == Some(node)),
        )?;
        let port = unique(graph.ports.iter().filter(|port| {
            port.id == port_id
                && port.node_id == node.object_id
                && port.direction == PortDirection::Output
        }))?;
        port.object_serial?;

        let (source, queue_input, link) = if queue_output(selected) {
            (selected, None, None)
        } else {
            let link = unique(graph.links.iter().filter(|link| {
                link.output_node_id == node.object_id
                    && link.output_port_id == port_id
                    && graph.nodes.iter().any(|candidate| {
                        candidate.object_id() == link.input_node_id
                            && candidate.device_api == "pipewireao.queue"
                            && candidate.media_class == "Data/Sink"
                    })
            }))?;
            let link_serial = link.object_serial?;
            let input = unique(graph.nodes.iter().filter(|candidate| {
                candidate.object_id() == link.input_node_id
                    && candidate.device_api == "pipewireao.queue"
                    && candidate.media_class == "Data/Sink"
                    && !candidate.queue_id.is_empty()
            }))?;
            let input_node = input.identity?;
            input_node.object_serial?;
            if input_node.connection_generation != node.connection_generation {
                return None;
            }
            let input_port = unique(graph.ports.iter().filter(|candidate| {
                candidate.id == link.input_port_id
                    && candidate.node_id == input_node.object_id
                    && candidate.direction == PortDirection::Input
            }))?;
            input_port.object_serial?;
            let output = unique(graph.nodes.iter().filter(|candidate| {
                queue_output(candidate) && candidate.queue_id == input.queue_id
            }))?;
            (
                output,
                Some((input_node, input_port.clone())),
                Some((link.id, link_serial)),
            )
        };
        // queue.id belongs to one module instance. Duplicate endpoints are ambiguous.
        let source =
            unique(graph.nodes.iter().filter(|candidate| {
                queue_output(candidate) && candidate.queue_id == source.queue_id
            }))?;
        let source_identity = source.identity?;
        source_identity.object_serial?;
        if source_identity.connection_generation != node.connection_generation {
            return None;
        }
        let output = unique(graph.ports.iter().filter(|candidate| {
            candidate.node_id == source_identity.object_id
                && candidate.direction == PortDirection::Output
        }))?;
        output.object_serial?;
        Some(Self {
            node,
            port: port.clone(),
            source: source_identity,
            output: output.clone(),
            queue_input,
            link,
            queue_id: source.queue_id.clone(),
        })
    }

    /// Project an observation proof onto a separately verified observer connection.
    /// This never validates the route; callers must recheck `is_current` there.
    pub fn for_connection(&self, generation: ConnectionGeneration) -> Self {
        let mut proof = self.clone();
        proof.node.connection_generation = generation;
        proof.source.connection_generation = generation;
        if let Some((node, _)) = &mut proof.queue_input {
            node.connection_generation = generation;
        }
        proof
    }

    /// A replaced object, changed mapping or ambiguous export invalidates the selection.
    pub fn is_current(&self, snapshot: &ClientSnapshot) -> bool {
        self.is_current_in(PortRouteGraph::from_client(snapshot))
    }

    pub(crate) fn is_current_in_graph(
        &self,
        snapshot: &GraphSnapshot,
        generation: ConnectionGeneration,
    ) -> bool {
        self.is_current_in(PortRouteGraph::from_graph(snapshot, generation))
    }

    fn is_current_in(&self, graph: PortRouteGraph<'_>) -> bool {
        Self::resolve_in(graph, self.node, self.port.id).as_ref() == Some(self)
    }
}

#[cfg(test)]
#[path = "port_observation/tests.rs"]
mod tests;

fn queue_output(node: &NodeSnapshot) -> bool {
    node.is_ndarray_source()
        && node.device_api == "pipewireao.queue"
        && !node.queue_id.is_empty()
        && node
            .info_properties
            .get("queue.storage")
            .is_some_and(|value| value == "copy")
        && node
            .info_properties
            .get("queue.overflow")
            .is_some_and(|value| value == "drop-oldest")
        && node
            .info_properties
            .get("queue.max-buffers")
            .is_some_and(|value| value == "1")
        && node
            .info_properties
            .get("node.reliable")
            .is_none_or(|value| matches!(value.as_str(), "false" | "0" | "no" | "off"))
}

fn unique<T>(mut matches: impl Iterator<Item = T>) -> Option<T> {
    let first = matches.next()?;
    matches.next().is_none().then_some(first)
}
