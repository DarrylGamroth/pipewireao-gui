//! Presentation only: endpoint identities and the published topology stay intact.

use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
};

use crate::client::{ClientSnapshot, NodeIdentity, NodeSnapshot};

const GROUP_ID: &str = "pipewireao.graph.group.id";
const GROUP_NAME: &str = "pipewireao.graph.group.name";
const GROUP_CLASS: &str = "pipewireao.graph.group.class";

/// Display text is owner-published. Whitespace-only values are absent; all other
/// values retain their exact spelling, including leading/trailing whitespace.
fn property<'a>(node: &'a NodeSnapshot, key: &str) -> Option<&'a str> {
    node.info_properties
        .get(key)
        .map(String::as_str)
        .filter(|value| !value.trim().is_empty())
}

pub(super) fn node_name(node: &NodeSnapshot) -> &str {
    property(node, "node.description").unwrap_or(&node.name)
}

pub(super) fn node_class(node: &NodeSnapshot) -> &str {
    property(node, "media.class")
        .or_else(|| property(node, "media.category"))
        .or_else(|| (!node.media_class.trim().is_empty()).then_some(node.media_class.as_str()))
        .unwrap_or("")
}

pub(super) fn declares_group(node: &NodeSnapshot) -> bool {
    [GROUP_ID, GROUP_NAME, GROUP_CLASS]
        .iter()
        .any(|key| node.info_properties.contains_key(*key))
}

#[derive(Clone, Debug)]
pub(super) enum Block<'a> {
    Node(&'a NodeSnapshot),
    Group {
        name: &'a str,
        class: &'a str,
        nodes: Vec<&'a NodeSnapshot>,
    },
    Client {
        client_id: u64,
        name: Option<&'a str>,
        nodes: Vec<&'a NodeSnapshot>,
    },
}

impl<'a> Block<'a> {
    pub(super) fn primary(&self) -> &'a NodeSnapshot {
        match self {
            Self::Node(node) => node,
            Self::Group { nodes, .. } | Self::Client { nodes, .. } => nodes[0],
        }
    }

    pub(super) fn header_node(&self) -> &'a NodeSnapshot {
        self.nodes()
            .find(|node| node.has_controls)
            .unwrap_or_else(|| self.primary())
    }

    pub(super) fn nodes(&self) -> impl Iterator<Item = &'a NodeSnapshot> {
        let (first, rest) = match self {
            Self::Node(node) => (Some(*node), &[][..]),
            Self::Group { nodes, .. } | Self::Client { nodes, .. } => (None, nodes.as_slice()),
        };
        first.into_iter().chain(rest.iter().copied())
    }

    pub(super) fn contains(&self, identity: NodeIdentity) -> bool {
        self.nodes().any(|node| node.identity == Some(identity))
    }

    pub(super) fn name(&self) -> Cow<'a, str> {
        match self {
            Self::Node(node) => node_name(node).into(),
            Self::Group { name, .. } => (*name).into(),
            Self::Client {
                client_id, name, ..
            } => name.map_or_else(|| format!("Client {client_id}").into(), Cow::Borrowed),
        }
    }

    pub(super) fn class(&self) -> Cow<'a, str> {
        match self {
            Self::Node(node) => node_class(node).into(),
            Self::Group { class, .. } => (*class).into(),
            Self::Client { nodes, .. } => format!("{} nodes", nodes.len()).into(),
        }
    }

    pub(super) fn ids(&self) -> String {
        match self {
            Self::Client { .. } => String::new(),
            _ => self
                .nodes()
                .map(|node| node.object_id().to_string())
                .collect::<Vec<_>>()
                .join(" / "),
        }
    }
}

/// Collapse only visible endpoints with a current client ID and no explicit
/// group declaration. Invalid declarations stay individually inspectable.
pub(super) fn group_clients<'a>(
    snapshot: &'a ClientSnapshot,
    blocks: Vec<Block<'a>>,
) -> Vec<Block<'a>> {
    let mut clients = BTreeMap::<u64, Vec<&NodeSnapshot>>::new();
    let client_id = |block: &Block<'_>| match block {
        Block::Node(node) if !declares_group(node) => node.identity.and_then(|identity| {
            (snapshot.connection_generation == Some(identity.connection_generation))
                .then_some(node.client_id)
                .flatten()
                .filter(|id| *id < u64::from(u32::MAX))
        }),
        _ => None,
    };
    for block in &blocks {
        if let Some(id) = client_id(block) {
            clients.entry(id).or_default().push(block.primary());
        }
    }
    for nodes in clients.values_mut() {
        nodes.sort_by_key(|node| node.object_id());
    }
    blocks
        .into_iter()
        .filter_map(|block| {
            let Some(id) = client_id(&block) else {
                return Some(block);
            };
            let nodes = clients.remove(&id)?;
            if nodes.len() == 1 {
                Some(block)
            } else {
                Some(Block::Client {
                    client_id: id,
                    name: snapshot
                        .clients
                        .iter()
                        .find(|client| client.id == id)
                        .and_then(|client| {
                            [
                                "application.name",
                                "application.id",
                                "application.process.binary",
                            ]
                            .into_iter()
                            .find_map(|key| {
                                client
                                    .info_properties
                                    .get(key)
                                    .map(String::as_str)
                                    .filter(|value| !value.trim().is_empty())
                            })
                        }),
                    nodes,
                })
            }
        })
        .collect()
}

/// Group only complete, consistent declarations from the current connection.
/// Group IDs have no meaning across connection generations.
pub(super) fn blocks(snapshot: &ClientSnapshot) -> Vec<Block<'_>> {
    let mut candidates = BTreeMap::<&str, Vec<&NodeSnapshot>>::new();
    for node in &snapshot.nodes {
        if node.identity.is_some_and(|identity| {
            snapshot.connection_generation == Some(identity.connection_generation)
        }) && let Some(id) = property(node, GROUP_ID)
        {
            candidates.entry(id).or_default().push(node);
        }
    }
    let mut groups = BTreeMap::new();
    for nodes in candidates.values_mut() {
        nodes.sort_by_key(|node| node.object_id());
        let first = nodes[0];
        let (Some(name), Some(class)) = (property(first, GROUP_NAME), property(first, GROUP_CLASS))
        else {
            continue;
        };
        if nodes.iter().any(|node| {
            property(node, GROUP_NAME) != Some(name) || property(node, GROUP_CLASS) != Some(class)
        }) || nodes
            .iter()
            .map(|node| node.object_id())
            .collect::<BTreeSet<_>>()
            .len()
            != nodes.len()
        {
            continue;
        }
        groups.insert(
            first.object_id(),
            Block::Group {
                name,
                class,
                nodes: nodes.clone(),
            },
        );
    }
    let grouped = groups
        .values()
        .flat_map(Block::nodes)
        .map(NodeSnapshot::object_id)
        .collect::<BTreeSet<_>>();
    snapshot
        .nodes
        .iter()
        .filter(|node| node.identity.is_some())
        .filter_map(|node| {
            // A stale node sharing an object ID must not consume a current group.
            if node.identity.is_some_and(|identity| {
                snapshot.connection_generation == Some(identity.connection_generation)
            }) {
                if let Some(group) = groups.remove(&node.object_id()) {
                    return Some(group);
                }
                if grouped.contains(&node.object_id()) {
                    return None;
                }
            }
            Some(Block::Node(node))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::ConnectionGeneration;

    fn node(id: u64, client_id: Option<u64>) -> NodeSnapshot {
        NodeSnapshot {
            identity: Some(NodeIdentity::new(ConnectionGeneration(1), id)),
            client_id,
            name: format!("arbitrary-{id}"),
            ..Default::default()
        }
    }

    #[test]
    fn grouping_uses_client_ids_and_preserves_all_endpoint_identities() {
        let snapshot = ClientSnapshot {
            connection_generation: Some(ConnectionGeneration(1)),
            nodes: vec![
                node(30, Some(91)),
                node(40, Some(92)),
                node(10, Some(91)),
                node(50, None),
                node(20, Some(91)),
                node(60, None),
            ],
            ..Default::default()
        };
        let grouped = group_clients(&snapshot, blocks(&snapshot));
        assert_eq!(grouped.len(), 4);
        let client = grouped
            .iter()
            .find(|block| matches!(block, Block::Client { client_id: 91, .. }))
            .unwrap();
        assert_eq!(client.name(), "Client 91");
        assert_eq!(client.class(), "3 nodes");
        assert_eq!(
            client
                .nodes()
                .map(NodeSnapshot::object_id)
                .collect::<Vec<_>>(),
            vec![10, 20, 30]
        );
        for id in [10, 20, 30] {
            assert!(client.contains(NodeIdentity::new(ConnectionGeneration(1), id)));
        }
        assert!(!client.contains(snapshot.nodes[1].identity.unwrap()));
    }

    #[test]
    fn grouping_requires_current_generation_and_leaves_explicit_declarations_separate() {
        let base = ClientSnapshot {
            connection_generation: Some(ConnectionGeneration(1)),
            nodes: vec![node(10, Some(91)), node(11, Some(91))],
            ..Default::default()
        };
        for case in 0..6 {
            let mut snapshot = base.clone();
            match case {
                0 => snapshot.connection_generation = None,
                1 => snapshot.connection_generation = Some(ConnectionGeneration(2)),
                2 => {
                    snapshot.nodes[1].identity =
                        Some(NodeIdentity::new(ConnectionGeneration(2), 11))
                }
                3 => snapshot.nodes[1].identity = None,
                4 => set_properties(&mut snapshot.nodes[1], &[(GROUP_ID, "partial")]),
                5 => {
                    for node in &mut snapshot.nodes {
                        node.client_id = Some(u64::from(u32::MAX));
                    }
                }
                _ => unreachable!(),
            }
            assert!(
                group_clients(&snapshot, blocks(&snapshot))
                    .iter()
                    .all(|block| !matches!(block, Block::Client { .. })),
                "case {case}"
            );
        }
        let mut snapshot = base;
        for node in &mut snapshot.nodes {
            node.queue_id = "transport-only".into();
        }
        assert!(matches!(
            group_clients(&snapshot, blocks(&snapshot)).as_slice(),
            [Block::Client { .. }]
        ));
    }

    fn set_properties(node: &mut NodeSnapshot, properties: &[(&str, &str)]) {
        node.info_properties = std::sync::Arc::new(
            properties
                .iter()
                .map(|(key, value)| ((*key).into(), (*value).into()))
                .collect(),
        );
    }

    #[test]
    fn explicit_groups_preserve_published_labels_classes_ids_and_unknown_plugins() {
        for label in [
            "Fixture",
            "Auxiliary",
            "Bench",
            "Demo",
            "  unknown plugin / v2  ",
        ] {
            let mut snapshot = ClientSnapshot {
                connection_generation: Some(ConnectionGeneration(1)),
                nodes: vec![node(11, Some(91)), node(10, Some(91)), node(12, Some(91))],
                ..Default::default()
            };
            for node in &mut snapshot.nodes {
                node.media_class = "Unrecognized/Plugin".into();
                set_properties(
                    node,
                    &[
                        (GROUP_ID, "owner-specific-id"),
                        (GROUP_NAME, label),
                        (GROUP_CLASS, "  Published / class  "),
                    ],
                );
            }
            let grouped = group_clients(&snapshot, blocks(&snapshot));
            assert!(matches!(grouped.as_slice(), [Block::Group { .. }]));
            assert_eq!(grouped[0].name(), label);
            assert_eq!(grouped[0].class(), "  Published / class  ");
            assert_eq!(grouped[0].ids(), "10 / 11 / 12");
            for node in &snapshot.nodes {
                assert!(grouped[0].contains(node.identity.unwrap()));
            }
            assert!(!grouped[0].contains(NodeIdentity::new(ConnectionGeneration(2), 11)));
            assert!(!grouped[0].contains(NodeIdentity::with_object_serial(
                ConnectionGeneration(1),
                11,
                Some(999)
            )));
        }
    }

    #[test]
    fn partial_or_conflicting_metadata_is_never_repaired_from_names_or_client_ids() {
        for case in 0..7 {
            let mut snapshot = ClientSnapshot {
                connection_generation: Some(ConnectionGeneration(1)),
                nodes: vec![node(10, Some(91)), node(11, Some(91))],
                ..Default::default()
            };
            for node in &mut snapshot.nodes {
                set_properties(
                    node,
                    &[
                        (GROUP_ID, "same"),
                        (GROUP_NAME, "published"),
                        (GROUP_CLASS, "Plugin"),
                    ],
                );
            }
            let props = std::sync::Arc::make_mut(&mut snapshot.nodes[1].info_properties);
            match case {
                0 => {
                    props.remove(GROUP_NAME);
                }
                1 => {
                    props.remove(GROUP_CLASS);
                }
                2 => {
                    props.insert(GROUP_NAME.into(), "different".into());
                }
                3 => {
                    props.insert(GROUP_CLASS.into(), "different".into());
                }
                4 => {
                    props.insert(GROUP_NAME.into(), " ".into());
                }
                5 => {
                    props.insert(GROUP_CLASS.into(), "\t".into());
                }
                6 => {
                    snapshot.nodes.push(snapshot.nodes[1].clone());
                }
                _ => unreachable!(),
            }
            let grouped = group_clients(&snapshot, blocks(&snapshot));
            assert!(
                grouped.iter().all(|block| matches!(block, Block::Node(_))),
                "case {case}"
            );
        }
    }

    #[test]
    fn absent_or_empty_group_ids_leave_declared_nodes_separate() {
        for id in [None, Some(""), Some("  ")] {
            let mut snapshot = ClientSnapshot {
                connection_generation: Some(ConnectionGeneration(1)),
                nodes: vec![node(10, Some(91)), node(11, Some(91))],
                ..Default::default()
            };
            for node in &mut snapshot.nodes {
                node.queue_id = "transport-only".into();
                set_properties(
                    node,
                    &[(GROUP_NAME, "Published group"), (GROUP_CLASS, "Plugin")],
                );
                if let Some(id) = id {
                    std::sync::Arc::make_mut(&mut node.info_properties)
                        .insert(GROUP_ID.into(), id.into());
                }
            }
            assert!(
                group_clients(&snapshot, blocks(&snapshot))
                    .iter()
                    .all(|block| matches!(block, Block::Node(_)))
            );
        }
    }

    #[test]
    fn group_ids_are_connection_local_and_stale_members_do_not_join() {
        let mut snapshot = ClientSnapshot {
            connection_generation: Some(ConnectionGeneration(1)),
            nodes: vec![node(10, None), node(11, None)],
            ..Default::default()
        };
        for node in &mut snapshot.nodes {
            set_properties(
                node,
                &[
                    (GROUP_ID, "same"),
                    (GROUP_NAME, "published"),
                    (GROUP_CLASS, "Plugin"),
                ],
            );
        }
        snapshot.nodes[1].identity = Some(NodeIdentity::new(ConnectionGeneration(2), 11));
        let grouped = blocks(&snapshot);
        assert_eq!(grouped.len(), 2);
        assert_eq!(grouped[0].nodes().count(), 1);
        assert!(matches!(grouped[1], Block::Node(_)));
        snapshot.connection_generation = None;
        assert!(
            blocks(&snapshot)
                .iter()
                .all(|block| matches!(block, Block::Node(_)))
        );
        snapshot.connection_generation = Some(ConnectionGeneration(2));
        assert!(matches!(
            blocks(&snapshot).as_slice(),
            [Block::Node(_), Block::Group { .. }]
        ));
    }

    #[test]
    fn node_display_uses_description_and_published_class_or_category_exactly() {
        let mut node = node(10, None);
        node.name = "machine-name-input".into();
        node.media_name = "never a graph title".into();
        for label in [
            "Fixture",
            "Auxiliary",
            "Bench",
            "Demo",
            "  unknown plug-in  ",
        ] {
            set_properties(
                &mut node,
                &[
                    ("node.description", label),
                    ("media.category", "  Processing  "),
                ],
            );
            assert_eq!(Block::Node(&node).name(), label);
            assert_eq!(Block::Node(&node).class(), "  Processing  ");
        }
        set_properties(
            &mut node,
            &[
                ("node.description", " "),
                ("media.class", "Vendor/Unknown"),
                ("media.category", "ignored"),
            ],
        );
        assert_eq!(Block::Node(&node).name(), "machine-name-input");
        assert_eq!(Block::Node(&node).class(), "Vendor/Unknown");
        set_properties(&mut node, &[]);
        assert_eq!(Block::Node(&node).class(), "");
    }

    #[test]
    fn client_titles_use_published_metadata_and_refresh_without_name_rules() {
        use crate::client::ClientInfoSnapshot;
        use std::sync::Arc;
        let mut snapshot = ClientSnapshot {
            connection_generation: Some(ConnectionGeneration(1)),
            nodes: vec![node(1, Some(42)), node(2, Some(42))],
            clients: vec![ClientInfoSnapshot {
                id: 42,
                object_serial: Some(142),
                info_properties: Arc::new(BTreeMap::from([(
                    "application.name".into(),
                    "Arbitrary plant".into(),
                )])),
            }],
            ..Default::default()
        };
        assert_eq!(
            group_clients(&snapshot, blocks(&snapshot))[0].name(),
            "Arbitrary plant"
        );
        snapshot.clients[0].info_properties = Arc::new(BTreeMap::from([(
            "application.id".into(),
            "org.example.control".into(),
        )]));
        assert_eq!(
            group_clients(&snapshot, blocks(&snapshot))[0].name(),
            "org.example.control"
        );
        snapshot.clients.clear();
        assert_eq!(
            group_clients(&snapshot, blocks(&snapshot))[0].name(),
            "Client 42"
        );
    }
}
