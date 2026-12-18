//! Measure the existing egui blocks, then apply ELK's node and edge geometry.

use std::collections::{BTreeMap, BTreeSet};

use super::{Block, NODE_BOTTOM_PADDING, PORT_TOP_PADDING, Typography};
use crate::client::{ClientSnapshot, PortDirection, PortSnapshot};

#[derive(Clone, Debug, PartialEq)]
pub(super) struct NodeLayout {
    pub(super) rect: egui::Rect,
    pub(super) input_ports: Vec<u64>,
    pub(super) output_ports: Vec<u64>,
    pub(super) port_labels: BTreeMap<u64, String>,
    label_split: Option<f32>,
    pub(super) flow: std::sync::Arc<super::flow::Flow>,
}

impl NodeLayout {
    pub(super) fn label_rect(&self, direction: PortDirection) -> egui::Rect {
        let left = self.rect.left() + 6.0;
        let right = self.rect.right() - 6.0;
        if !self.flow.stages.is_empty() {
            let (left, right) = match direction {
                PortDirection::Input => (left, self.rect.left() + self.flow.margins[0]),
                PortDirection::Output => (self.rect.right() - self.flow.margins[1], right),
            };
            return egui::Rect::from_x_y_ranges(left..=right, self.rect.y_range());
        }
        let (left, right) = match (direction, self.label_split) {
            (PortDirection::Input, Some(split)) => (left, self.rect.left() + split - 4.0),
            (PortDirection::Output, Some(split)) => (self.rect.left() + split + 4.0, right),
            _ => (left, right),
        };
        egui::Rect::from_min_max(
            egui::pos2(left, self.rect.top()),
            egui::pos2(right, self.rect.bottom()),
        )
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Layout {
    pub(super) nodes: BTreeMap<u64, NodeLayout>,
    pub(super) port_positions: BTreeMap<u64, egui::Pos2>,
    pub(super) links: BTreeMap<u64, Vec<egui::Pos2>>,
    pub(super) size: egui::Vec2,
}

/// Owned measurement and engine input, also used as the cache's equality key.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Request {
    pub(super) graph: String,
    pub(super) nodes: BTreeMap<u64, NodeLayout>,
    pub(super) port_positions: BTreeMap<u64, egui::Pos2>,
    pub(super) links: BTreeMap<u64, (u64, u64)>,
}

impl Request {
    pub(super) fn layout(&self) -> Result<Layout, String> {
        super::engine::layout(self)
    }
}

#[cfg(test)]
pub(super) fn measure(
    snapshot: &ClientSnapshot,
    blocks: &[Block<'_>],
    typography: &Typography,
    show_all_ports: bool,
) -> Request {
    measure_with_graphs(
        snapshot,
        blocks,
        typography,
        show_all_ports,
        &Default::default(),
        &mut Default::default(),
    )
}

pub(super) fn measure_with_graphs(
    snapshot: &ClientSnapshot,
    blocks: &[Block<'_>],
    typography: &Typography,
    show_all_ports: bool,
    graphs: &crate::filter_graph::GraphExpansion,
    cache: &mut super::flow::Cache,
) -> Request {
    cache.retain(blocks);
    let visible_nodes = blocks
        .iter()
        .flat_map(|block| block.nodes().map(|node| node.object_id()))
        .collect::<BTreeSet<_>>();
    let connected_ports = snapshot
        .links
        .iter()
        .filter(|link| {
            visible_nodes.contains(&link.output_node_id)
                && visible_nodes.contains(&link.input_node_id)
        })
        .flat_map(|link| [link.input_port_id, link.output_port_id])
        .collect::<BTreeSet<_>>();
    let mut nodes = BTreeMap::new();
    let mut port_positions = BTreeMap::new();
    for block in blocks {
        let mut input_ports = ports_for_block(snapshot, block, PortDirection::Input);
        let mut output_ports = ports_for_block(snapshot, block, PortDirection::Output);
        if !show_all_ports {
            input_ports.retain(|port| connected_ports.contains(&port.id));
            output_ports.retain(|port| connected_ports.contains(&port.id));
        }
        sort_ports(&mut input_ports);
        sort_ports(&mut output_ports);
        let port_labels = input_ports
            .iter()
            .chain(&output_ports)
            .map(|port| (port.id, port_label(snapshot, block, port)))
            .collect::<BTreeMap<_, _>>();
        let label_width = |ports: &[&PortSnapshot]| {
            ports
                .iter()
                .map(|port| typography.text_width(&port_labels[&port.id], &typography.body))
                .fold(0.0_f32, f32::max)
        };
        let input_width = label_width(&input_ports);
        let output_width = label_width(&output_ports);
        let flow = cache.measure(
            block,
            graphs,
            typography,
            [&input_ports, &output_ports],
            [input_width, output_width],
            &snapshot.ports,
        );
        let both_sides = !input_ports.is_empty() && !output_ports.is_empty();
        let port_width = if both_sides {
            input_width + output_width + 24.0
        } else {
            input_width.max(output_width) + 16.0
        };
        let header_width = (typography.text_width(&block.name(), &typography.body)
            + typography.text_width(&block.ids(), &typography.monospace)
            + flow.header_offset(typography)
            + typography.padding * 3.0)
            .max(
                typography.text_width(&block.class(), &typography.body) + typography.padding * 2.0,
            );
        let width = header_width
            .max(port_width)
            .clamp(typography.node_width, typography.node_width.max(720.0))
            .max(flow.width);
        let mut height = flow.bottom + PORT_TOP_PADDING;
        for (ports, x) in [(&input_ports, 0.0), (&output_ports, width)] {
            let mut y = flow.bottom + PORT_TOP_PADDING;
            for port in ports {
                let center = flow.port_y.get(&port.id).copied().unwrap_or_else(|| {
                    y += typography.port_row_height();
                    y - typography.port_row_height() * 0.5
                });
                port_positions.insert(port.id, egui::pos2(x, center));
            }
            height = height.max(y);
        }
        if input_ports.is_empty() && output_ports.is_empty() && flow.stages.is_empty() {
            height += typography.port_row_height();
        }
        height += NODE_BOTTOM_PADDING;
        nodes.insert(
            block.primary().object_id(),
            NodeLayout {
                flow,
                rect: egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, height)),
                input_ports: input_ports.iter().map(|port| port.id).collect(),
                output_ports: output_ports.iter().map(|port| port.id).collect(),
                port_labels,
                label_split: both_sides.then(|| {
                    12.0 + (width - 24.0) * input_width / (input_width + output_width).max(1.0)
                }),
            },
        );
    }
    let links = snapshot
        .links
        .iter()
        .filter(|link| {
            port_positions.contains_key(&link.output_port_id)
                && port_positions.contains_key(&link.input_port_id)
        })
        .map(|link| (link.id, (link.output_port_id, link.input_port_id)))
        .collect();
    let graph = super::engine::graph(&nodes, &port_positions, &links);
    Request {
        graph,
        nodes,
        port_positions,
        links,
    }
}

#[cfg(test)]
pub(super) fn layout(
    snapshot: &ClientSnapshot,
    blocks: &[Block<'_>],
    typography: &Typography,
    show_all_ports: bool,
) -> Result<Layout, String> {
    measure(snapshot, blocks, typography, show_all_ports).layout()
}

fn ports_for_block<'a>(
    snapshot: &'a ClientSnapshot,
    block: &Block<'_>,
    direction: PortDirection,
) -> Vec<&'a PortSnapshot> {
    snapshot
        .ports
        .iter()
        .filter(|port| {
            block.nodes().any(|node| node.object_id() == port.node_id)
                && port.direction == direction
        })
        .collect()
}

pub(super) fn port_label(
    snapshot: &ClientSnapshot,
    block: &Block<'_>,
    port: &PortSnapshot,
) -> String {
    if let Block::Client { .. } = block
        && let Some(node) = block.nodes().find(|node| node.object_id() == port.node_id)
    {
        return if snapshot
            .ports
            .iter()
            .filter(|other| other.node_id == port.node_id)
            .count()
            == 1
        {
            super::super::blocks::node_name(node).to_owned()
        } else {
            format!("{}: {}", super::super::blocks::node_name(node), port.name)
        };
    }
    port.name.clone()
}

fn sort_ports(ports: &mut Vec<&PortSnapshot>) {
    ports.sort_by(|left, right| left.name.cmp(&right.name).then(left.id.cmp(&right.id)));
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::client::{ConnectionGeneration, LinkSnapshot, NodeIdentity, NodeSnapshot};
    use crate::graph_panel::blocks::{blocks, group_clients};
    use crate::test_ui::HeadlessContext as _;

    fn node(id: u64) -> NodeSnapshot {
        NodeSnapshot {
            identity: Some(NodeIdentity::new(ConnectionGeneration(1), id)),
            name: format!("endpoint-{id}"),
            ..Default::default()
        }
    }

    fn snapshot(ids: &[u64], edges: &[(u64, u64)]) -> ClientSnapshot {
        let links = edges
            .iter()
            .enumerate()
            .map(|(index, &(output, input))| LinkSnapshot {
                id: index as u64 + 100,
                object_serial: Some(index as u64 + 1000),
                output_node_id: output,
                output_port_id: index as u64 * 2,
                input_node_id: input,
                input_port_id: index as u64 * 2 + 1,
                state: "active".into(),
            })
            .collect::<Vec<_>>();
        let ports = links
            .iter()
            .flat_map(|link| {
                [
                    PortSnapshot {
                        id: link.output_port_id,
                        node_id: link.output_node_id,
                        name: format!("output-{}", link.id),
                        direction: PortDirection::Output,
                        object_serial: Some(link.output_port_id + 2000),
                    },
                    PortSnapshot {
                        id: link.input_port_id,
                        node_id: link.input_node_id,
                        name: format!("input-{}", link.id),
                        direction: PortDirection::Input,
                        object_serial: Some(link.input_port_id + 2000),
                    },
                ]
            })
            .collect();
        ClientSnapshot {
            connection_generation: Some(ConnectionGeneration(1)),
            nodes: ids.iter().copied().map(node).collect(),
            links,
            ports,
            ..Default::default()
        }
    }

    pub(crate) fn assert_geometry(geometry: &Layout) {
        let canvas = egui::Rect::from_min_size(egui::Pos2::ZERO, geometry.size);
        let nodes = geometry.nodes.values().collect::<Vec<_>>();
        for (index, node) in nodes.iter().enumerate() {
            assert!(canvas.contains_rect(node.rect), "block exceeds ELK canvas");
            for other in &nodes[index + 1..] {
                assert!(
                    !node.rect.shrink(0.01).intersects(other.rect.shrink(0.01)),
                    "ELK blocks overlap"
                );
            }
            for &port in &node.input_ports {
                assert!((geometry.port_positions[&port].x - node.rect.left()).abs() < 0.01);
            }
            for &port in &node.output_ports {
                assert!((geometry.port_positions[&port].x - node.rect.right()).abs() < 0.01);
            }
        }
        for (&link_id, path) in &geometry.links {
            assert!(path.len() >= 2);
            assert!(
                path.iter().all(|&point| canvas.contains(point)),
                "ELK route exceeds canvas"
            );
            for edge in path.windows(2) {
                for node in &nodes {
                    assert!(
                        !crosses(edge[0], edge[1], node.rect),
                        "painted ELK link {link_id} crosses {:?}: {edge:?}",
                        node.rect
                    );
                }
                assert!(
                    super::super::routing::path_distance(edge[0].lerp(edge[1], 0.5), path) < 0.001
                );
            }
        }
    }

    fn crosses(start: egui::Pos2, end: egui::Pos2, rect: egui::Rect) -> bool {
        let rect = rect.shrink(0.05);
        let delta = end - start;
        let (mut enter, mut leave) = (0.0_f32, 1.0_f32);
        for (position, direction, minimum, maximum) in [
            (start.x, delta.x, rect.left(), rect.right()),
            (start.y, delta.y, rect.top(), rect.bottom()),
        ] {
            if direction.abs() < f32::EPSILON {
                if position < minimum || position > maximum {
                    return false;
                }
            } else {
                let (a, b) = (
                    (minimum - position) / direction,
                    (maximum - position) / direction,
                );
                enter = enter.max(a.min(b));
                leave = leave.min(a.max(b));
                if enter > leave {
                    return false;
                }
            }
        }
        enter <= leave
    }

    #[test]
    fn elk_owns_chain_fork_cycle_feedback_and_long_edge_geometry() {
        for edges in [
            vec![(1, 2), (2, 3), (3, 4)],
            vec![(1, 2), (1, 3), (2, 4), (3, 4)],
            vec![(1, 2), (2, 3), (3, 1), (1, 3), (3, 4)],
            vec![(1, 2), (2, 3), (3, 4), (1, 4), (4, 1), (2, 2)],
        ] {
            let snapshot = snapshot(&[1, 2, 3, 4], &edges);
            let context = egui::Context::default();
            let _ = context.run_test_ui(Default::default(), |ui| {
                let request = measure(&snapshot, &blocks(&snapshot), &Typography::new(ui), true);
                let geometry = request.layout().expect("ELK layout");
                assert_geometry(&geometry);
                assert_eq!(geometry.nodes.len(), 4);
                assert_eq!(geometry.port_positions.len(), snapshot.ports.len());
                assert_eq!(geometry.links.len(), snapshot.links.len());
                for link in &snapshot.links {
                    let path = &geometry.links[&link.id];
                    assert_eq!(path[0], geometry.port_positions[&link.output_port_id]);
                    assert_eq!(
                        *path.last().unwrap(),
                        geometry.port_positions[&link.input_port_id]
                    );
                }
                // Re-running the published engine with stable inputs is deterministic.
                assert_eq!(geometry, request.layout().unwrap());
            });
        }
    }

    #[test]
    fn request_and_layout_are_stable_under_snapshot_reordering() {
        let original = snapshot(
            &[1, 20, 10, 30, 40],
            &[(1, 20), (20, 10), (10, 30), (30, 20), (10, 40)],
        );
        let mut reordered = original.clone();
        reordered.nodes.reverse();
        reordered.links.reverse();
        reordered.ports.reverse();
        let context = egui::Context::default();
        let _ = context.run_test_ui(Default::default(), |ui| {
            let typography = Typography::new(ui);
            let before = measure(&original, &blocks(&original), &typography, true);
            let after = measure(&reordered, &blocks(&reordered), &typography, true);
            assert_eq!(before, after);
            assert_eq!(before.layout().unwrap(), after.layout().unwrap());
            let mut metadata = original.clone();
            metadata.links[0].state = "paused".into();
            assert_eq!(
                before,
                measure(&metadata, &blocks(&metadata), &typography, true)
            );
        });
    }

    #[test]
    fn measured_labels_and_real_unused_ports_survive_engine_placement() {
        let mut snapshot = snapshot(&[1, 2, 3, 4], &[(1, 2), (2, 3), (1, 3)]);
        snapshot.ports[0].name = "a visible long advertised output port label".into();
        snapshot.ports[1].name = "a longer advertised input label".into();
        snapshot.nodes[3].name =
            "an independently advertised endpoint with a considerably longer header".into();
        for index in 0..17 {
            snapshot.ports.push(PortSnapshot {
                id: 1000 + index,
                node_id: 1,
                object_serial: Some(2000 + index),
                name: format!("unused-{index:02}"),
                direction: PortDirection::Input,
            });
        }
        let context = egui::Context::default();
        let _ = context.run_test_ui(Default::default(), |ui| {
            let typography = Typography::new(ui);
            let request = measure(&snapshot, &blocks(&snapshot), &typography, true);
            let geometry = request.layout().unwrap();
            assert_geometry(&geometry);
            assert_eq!(geometry.port_positions.len(), snapshot.ports.len());
            assert_eq!(geometry.nodes[&1].input_ports.len(), 17);
            for (&id, measured) in &request.nodes {
                let placed = &geometry.nodes[&id];
                assert_eq!(measured.rect.size(), placed.rect.size());
                assert_eq!(measured.port_labels, placed.port_labels);
                for port in measured.input_ports.iter().chain(&measured.output_ports) {
                    assert!(
                        geometry.port_positions[port]
                            .distance(placed.rect.min + request.port_positions[port].to_vec2())
                            < 0.01
                    );
                }
            }
            let middle = &geometry.nodes[&2];
            let input = middle.label_rect(PortDirection::Input);
            let output = middle.label_rect(PortDirection::Output);
            assert!(input.right() + 8.0 <= output.left());
            assert!(
                typography.text_width(&snapshot.ports[1].name, &typography.body) <= input.width()
            );
            let compact = measure(&snapshot, &blocks(&snapshot), &typography, false)
                .layout()
                .unwrap();
            assert_eq!(compact.port_positions.len(), snapshot.links.len() * 2);
            assert!(compact.nodes[&1].input_ports.is_empty());
        });
    }

    #[test]
    fn single_sided_labels_use_full_width_and_extreme_labels_are_bounded() {
        let mut snapshot = snapshot(&[1, 2], &[(1, 2)]);
        snapshot.ports[0].name = "a long advertised output port label".into();
        let context = egui::Context::default();
        let _ = context.run_test_ui(Default::default(), |ui| {
            let typography = Typography::new(ui);
            let geometry = measure(&snapshot, &blocks(&snapshot), &typography, true)
                .layout()
                .unwrap();
            let source = &geometry.nodes[&1];
            assert!(
                (source.label_rect(PortDirection::Output).width() - (source.rect.width() - 12.0))
                    .abs()
                    < 0.01
            );
            assert!(
                typography.text_width(&snapshot.ports[0].name, &typography.body)
                    < source.label_rect(PortDirection::Output).width()
            );
        });
        snapshot.ports[0].name = "long ".repeat(1000);
        snapshot.nodes[0].name = "header ".repeat(1000);
        let _ = context.run_test_ui(Default::default(), |ui| {
            let typography = Typography::new(ui);
            let request = measure(&snapshot, &blocks(&snapshot), &typography, true);
            assert_eq!(
                request.nodes[&1].rect.width(),
                typography.node_width.max(720.0)
            );
        });
    }

    #[test]
    fn grouped_clients_and_explicit_groups_keep_every_real_port_and_internal_link() {
        let mut snapshot = snapshot(
            &[1, 2, 3, 4, 5, 6],
            &[(1, 2), (2, 3), (3, 4), (5, 6), (6, 2)],
        );
        for node in &mut snapshot.nodes[1..3] {
            node.client_id = Some(91);
        }
        for node in &mut snapshot.nodes[3..5] {
            node.info_properties = std::sync::Arc::new(std::collections::BTreeMap::from([
                ("pipewireao.graph.group.id".into(), "owner-id".into()),
                (
                    "pipewireao.graph.group.name".into(),
                    "Published group".into(),
                ),
                (
                    "pipewireao.graph.group.class".into(),
                    "Published class".into(),
                ),
            ]));
        }
        let original = snapshot.clone();
        let grouped = group_clients(&snapshot, blocks(&snapshot));
        let context = egui::Context::default();
        let _ = context.run_test_ui(Default::default(), |ui| {
            let geometry = measure(&snapshot, &grouped, &Typography::new(ui), true)
                .layout()
                .unwrap();
            assert_geometry(&geometry);
            assert_eq!(
                geometry.nodes.keys().copied().collect::<Vec<_>>(),
                vec![1, 2, 4, 6]
            );
            assert_eq!(geometry.port_positions.len(), snapshot.ports.len());
            assert_eq!(geometry.links.len(), snapshot.links.len());
            let mut default_spacing = measure(&snapshot, &grouped, &Typography::new(ui), true);
            let mut input: serde_json::Value =
                serde_json::from_str(&default_spacing.graph).unwrap();
            input["layoutOptions"]
                .as_object_mut()
                .unwrap()
                .remove("elk.spacing.nodeSelfLoop");
            default_spacing.graph = input.to_string();
            let before = default_spacing.layout().unwrap();
            let self_loop = &before.links[&snapshot.links[1].id];
            assert!(
                self_loop
                    .windows(2)
                    .any(|edge| crosses(edge[0], edge[1], before.nodes[&2].rect)),
                "ELK's default spacing reproduces the self-loop corner collision"
            );
            let internal = &snapshot.links[1];
            assert_eq!(
                geometry.links[&internal.id][0],
                geometry.port_positions[&internal.output_port_id]
            );
            assert_eq!(
                *geometry.links[&internal.id].last().unwrap(),
                geometry.port_positions[&internal.input_port_id]
            );
        });
        assert_eq!(snapshot.ports, original.ports);
        assert_eq!(snapshot.links, original.links);
        assert_eq!(snapshot.nodes, original.nodes);
    }

    #[test]
    fn self_loop_clearance_scales_with_fonts_and_many_real_ports() {
        for font_size in [14.0, 28.0, 42.0] {
            for extra_ports in [17, 40] {
                let mut snapshot = snapshot(&[1, 2, 3, 4], &[(1, 2), (2, 3), (3, 4), (4, 2)]);
                snapshot.nodes[1].client_id = Some(91);
                snapshot.nodes[2].client_id = Some(91);
                for index in 0..extra_ports {
                    snapshot.ports.push(PortSnapshot {
                        id: 1000 + index,
                        node_id: 2,
                        object_serial: Some(2000 + index),
                        name: format!("unused-{index:02}"),
                        direction: PortDirection::Input,
                    });
                }
                let grouped = group_clients(&snapshot, blocks(&snapshot));
                let context = egui::Context::default();
                context.global_style_mut(|style| {
                    style
                        .text_styles
                        .insert(egui::TextStyle::Body, egui::FontId::proportional(font_size));
                });
                let _ = context.run_test_ui(Default::default(), |ui| {
                    let request = measure(&snapshot, &grouped, &Typography::new(ui), true);
                    let geometry = request.layout().unwrap();
                    assert_geometry(&geometry);
                    assert_eq!(geometry.port_positions.len(), snapshot.ports.len());
                    assert_eq!(geometry.links.len(), snapshot.links.len());
                });
            }
        }
    }

    #[test]
    fn empty_and_unlinked_graphs_keep_actual_nodes_and_ports() {
        let context = egui::Context::default();
        let _ = context.run_test_ui(Default::default(), |ui| {
            let typography = Typography::new(ui);
            let empty = ClientSnapshot::default();
            assert!(
                measure(&empty, &blocks(&empty), &typography, true)
                    .layout()
                    .unwrap()
                    .nodes
                    .is_empty()
            );
            let mut unlinked = snapshot(&[1, 2], &[(1, 2)]);
            unlinked.links.clear();
            let geometry = measure(&unlinked, &blocks(&unlinked), &typography, true)
                .layout()
                .unwrap();
            assert_geometry(&geometry);
            assert_eq!(geometry.nodes.len(), 2);
            assert_eq!(geometry.port_positions.len(), 2);
            assert!(geometry.links.is_empty());
        });
    }
}
