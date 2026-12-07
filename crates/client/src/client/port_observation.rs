//! Exact graph-port selection of an existing bounded ndarray queue output.

use super::{
    ClientSnapshot, ConnectionStatus, NodeIdentity, NodeSnapshot, PortDirection, PortSnapshot,
};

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
        if snapshot.connection_status != ConnectionStatus::Connected
            || snapshot.connection_generation != Some(node.connection_generation)
            || node.object_serial.is_none()
        {
            return None;
        }
        let selected = unique(
            snapshot
                .nodes
                .iter()
                .filter(|current| current.identity == Some(node)),
        )?;
        let port = unique(snapshot.ports.iter().filter(|port| {
            port.id == port_id
                && port.node_id == node.object_id
                && port.direction == PortDirection::Output
        }))?;
        port.object_serial?;

        let (source, queue_input, link) = if queue_output(selected) {
            (selected, None, None)
        } else {
            let link = unique(snapshot.links.iter().filter(|link| {
                link.output_node_id == node.object_id
                    && link.output_port_id == port_id
                    && snapshot.nodes.iter().any(|candidate| {
                        candidate.object_id() == link.input_node_id
                            && candidate.device_api == "pipewireao.queue"
                            && candidate.media_class == "Data/Sink"
                    })
            }))?;
            let link_serial = link.object_serial?;
            let input = unique(snapshot.nodes.iter().filter(|candidate| {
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
            let input_port = unique(snapshot.ports.iter().filter(|candidate| {
                candidate.id == link.input_port_id
                    && candidate.node_id == input_node.object_id
                    && candidate.direction == PortDirection::Input
            }))?;
            input_port.object_serial?;
            let output = unique(snapshot.nodes.iter().filter(|candidate| {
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
            unique(snapshot.nodes.iter().filter(|candidate| {
                queue_output(candidate) && candidate.queue_id == source.queue_id
            }))?;
        let source_identity = source.identity?;
        source_identity.object_serial?;
        if source_identity.connection_generation != node.connection_generation {
            return None;
        }
        let output = unique(snapshot.ports.iter().filter(|candidate| {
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
    pub fn for_connection(&self, generation: super::ConnectionGeneration) -> Self {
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
        Self::resolve(snapshot, self.node, self.port.id).as_ref() == Some(self)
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
