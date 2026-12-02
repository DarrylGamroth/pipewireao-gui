//! Presentation categories derived from advertised roles and observed links.

use std::collections::{BTreeMap, BTreeSet};

use crate::client::{ClientSnapshot, NodeSnapshot, PortDirection};

use super::blocks::Block;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Category {
    DataFlow,
    Observation,
    Infrastructure,
}

#[derive(Default)]
pub(super) struct Visibility {
    pub all_nodes: bool,
    pub observation: bool,
    pub infrastructure: bool,
}

impl Visibility {
    pub fn includes(&self, category: Category) -> bool {
        self.all_nodes
            || match category {
                Category::DataFlow => true,
                Category::Observation => self.observation,
                Category::Infrastructure => self.infrastructure,
            }
    }
}

pub(super) fn categories(
    snapshot: &ClientSnapshot,
    blocks: &[Block<'_>],
) -> BTreeMap<u64, Category> {
    let mut categories = snapshot
        .nodes
        .iter()
        .filter(|node| node.identity.is_some())
        .map(|node| (node.object_id(), node_category(snapshot, node)))
        .collect::<BTreeMap<_, _>>();
    let observation_sinks = categories
        .iter()
        .filter_map(|(id, category)| (*category == Category::Observation).then_some(*id))
        .collect::<BTreeSet<_>>();

    for block in blocks {
        let Block::Group { nodes, .. } = block else {
            continue;
        };
        let members = nodes
            .iter()
            .map(|node| node.object_id())
            .collect::<BTreeSet<_>>();
        // Observation is an explicit role on every member. Only independent
        // input-only Analysis sinks qualify as external observation consumers;
        // another group or an unknown consumer keeps processing flow visible.
        let observation = nodes.iter().all(|node| {
            node.info_properties.get("media.role").map(String::as_str) == Some("Analysis")
        }) && snapshot
            .links
            .iter()
            .filter(|link| {
                members.contains(&link.output_node_id) && !members.contains(&link.input_node_id)
            })
            .all(|link| observation_sinks.contains(&link.input_node_id));
        for node in nodes {
            categories.insert(
                node.object_id(),
                if observation {
                    Category::Observation
                } else {
                    Category::DataFlow
                },
            );
        }
    }
    categories
}

fn node_category(snapshot: &ClientSnapshot, node: &NodeSnapshot) -> Category {
    // Explicit declarations are classified as a complete group below. Partial
    // or conflicting declarations remain visible for inspection.
    if super::blocks::declares_group(node) {
        return Category::DataFlow;
    }
    let mut ports = snapshot
        .ports
        .iter()
        .filter(|port| port.node_id == node.object_id())
        .peekable();
    if ports.peek().is_none() {
        // Do not mistake a processing source's node.driver flag or run-control
        // advertisement for a standalone scheduler/control endpoint.
        if node.media_class == "Control"
            || node
                .info_properties
                .get("pipewireao.rtc-control.protocol")
                .map(String::as_str)
                == Some("pipewireao.rtc-control/1")
            || node.info_properties.get("factory.name").map(String::as_str)
                == Some("support.node.driver")
        {
            return Category::Infrastructure;
        }
    } else if node.info_properties.get("media.role").map(String::as_str) == Some("Analysis")
        && ports.all(|port| port.direction == PortDirection::Input)
    {
        return Category::Observation;
    }
    // Unrecognised nodes stay visible, including devices from other RTCs.
    Category::DataFlow
}

#[cfg(test)]
mod tests;
