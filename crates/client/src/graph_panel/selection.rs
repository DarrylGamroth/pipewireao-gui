//! Selection is tied to the observed connection and physical object identities.

use crate::client::{ClientSnapshot, ConnectionGeneration, NodeIdentity, PortDirection};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Port {
    pub node: NodeIdentity,
    pub id: u64,
    pub serial: Option<u64>,
}

impl Port {
    fn resolve(snapshot: &ClientSnapshot, id: u64) -> Option<Self> {
        let port = snapshot.ports.iter().find(|port| port.id == id)?;
        let node = snapshot
            .nodes
            .iter()
            .find(|node| node.object_id() == port.node_id)?
            .identity?;
        (snapshot.connection_generation == Some(node.connection_generation)).then_some(Self {
            node,
            id,
            serial: port.object_serial,
        })
    }

    fn is_current(self, snapshot: &ClientSnapshot) -> bool {
        Self::resolve(snapshot, self.id) == Some(self)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Link {
    pub generation: ConnectionGeneration,
    pub id: u64,
    pub serial: Option<u64>,
    pub output: Port,
    pub input: Port,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Selection {
    Node(NodeIdentity),
    Port(Port),
    Link(Link),
}

impl Selection {
    pub fn node(self) -> Option<NodeIdentity> {
        match self {
            Self::Node(node) => Some(node),
            Self::Port(port) => Some(port.node),
            Self::Link(_) => None,
        }
    }

    pub fn port(snapshot: &ClientSnapshot, id: u64) -> Option<Self> {
        Port::resolve(snapshot, id).map(Self::Port)
    }

    pub fn link(snapshot: &ClientSnapshot, id: u64) -> Option<Self> {
        let link = snapshot.links.iter().find(|link| link.id == id)?;
        let output = Port::resolve(snapshot, link.output_port_id)?;
        let input = Port::resolve(snapshot, link.input_port_id)?;
        if output.node.object_id != link.output_node_id
            || input.node.object_id != link.input_node_id
            || !snapshot
                .ports
                .iter()
                .any(|port| port.id == output.id && port.direction == PortDirection::Output)
            || !snapshot
                .ports
                .iter()
                .any(|port| port.id == input.id && port.direction == PortDirection::Input)
        {
            return None;
        }
        Some(Self::Link(Link {
            generation: snapshot.connection_generation?,
            id,
            serial: link.object_serial,
            output,
            input,
        }))
    }

    pub fn is_current(self, snapshot: &ClientSnapshot) -> bool {
        match self {
            Self::Node(node) => {
                snapshot.connection_generation == Some(node.connection_generation)
                    && snapshot
                        .nodes
                        .iter()
                        .any(|current| current.identity == Some(node))
            }
            Self::Port(port) => port.is_current(snapshot),
            Self::Link(link) => Self::link(snapshot, link.id) == Some(Self::Link(link)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::{LinkSnapshot, NodeSnapshot, PortSnapshot};

    fn fixture() -> ClientSnapshot {
        ClientSnapshot {
            connection_generation: Some(ConnectionGeneration(1)),
            nodes: (1..=2)
                .map(|id| NodeSnapshot {
                    identity: Some(NodeIdentity::with_object_serial(
                        ConnectionGeneration(1),
                        id,
                        Some(id + 10),
                    )),
                    ..Default::default()
                })
                .collect(),
            ports: vec![
                PortSnapshot {
                    id: 3,
                    object_serial: Some(13),
                    node_id: 1,
                    name: "out".into(),
                    direction: PortDirection::Output,
                },
                PortSnapshot {
                    id: 4,
                    object_serial: Some(14),
                    node_id: 2,
                    name: "in".into(),
                    direction: PortDirection::Input,
                },
            ],
            links: vec![LinkSnapshot {
                id: 5,
                object_serial: Some(15),
                output_node_id: 1,
                output_port_id: 3,
                input_node_id: 2,
                input_port_id: 4,
                state: "active".into(),
            }],
            ..Default::default()
        }
    }

    #[test]
    fn selections_follow_live_state_but_do_not_follow_reused_objects() {
        let original = fixture();
        let port = Selection::port(&original, 3).unwrap();
        let link = Selection::link(&original, 5).unwrap();
        let mut changed = original.clone();
        changed.links[0].state = "paused".into();
        assert!(link.is_current(&changed));
        assert!(port.is_current(&changed));
        for case in 0..7 {
            let mut changed = original.clone();
            match case {
                0 => changed.connection_generation = Some(ConnectionGeneration(2)),
                1 => changed.ports[0].object_serial = Some(999),
                2 => changed.nodes[0].identity.as_mut().unwrap().object_serial = Some(999),
                3 => changed.ports.clear(),
                4 => changed.ports[0].node_id = 2,
                5 => changed.links[0].object_serial = Some(999),
                6 => changed.links.clear(),
                _ => unreachable!(),
            }
            assert!(!link.is_current(&changed), "case {case}");
            if case < 5 {
                assert!(!port.is_current(&changed), "case {case}");
            }
        }
    }
}
