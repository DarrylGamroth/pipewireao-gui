//! Read-only layout and rendering for the observed PipeWire topology.

use super::blocks::Block;
#[cfg(test)]
use super::blocks::blocks;
use super::selection::Selection;

use std::collections::{BTreeMap, BTreeSet};

use crate::client::{ClientSnapshot, PortDirection, PortObservation};

const NODE_WIDTH: f32 = 220.0;
const PORT_TOP_PADDING: f32 = 8.0;
const NODE_BOTTOM_PADDING: f32 = 8.0;
const CANVAS_PADDING: f32 = 24.0;
const COLUMN_GAP: f32 = 100.0;
const ROW_GAP: f32 = 28.0;
const GRID_SPACING: f32 = 32.0;

struct Typography {
    context: egui::Context,
    body: egui::FontId,
    monospace: egui::FontId,
    body_height: f32,
    title_height: f32,
    padding: f32,
    node_width: f32,
}

impl Typography {
    fn new(ui: &egui::Ui) -> Self {
        let body = egui::TextStyle::Body.resolve(ui.style());
        let monospace = egui::TextStyle::Monospace.resolve(ui.style());
        let body_height = ui.fonts_mut(|fonts| fonts.row_height(&body));
        let title_height = body_height.max(ui.fonts_mut(|fonts| fonts.row_height(&monospace)));
        Self {
            context: ui.ctx().clone(),
            node_width: NODE_WIDTH.max(body.size.max(monospace.size) * 16.0),
            body,
            monospace,
            body_height,
            title_height,
            padding: ui.spacing().item_spacing.y.max(6.0),
        }
    }

    fn text_width(&self, text: &str, font: &egui::FontId) -> f32 {
        self.context.fonts_mut(|fonts| {
            fonts
                .layout_no_wrap(text.to_owned(), font.clone(), egui::Color32::WHITE)
                .size()
                .x
        })
    }

    fn header_height(&self) -> f32 {
        self.title_height + self.body_height + self.padding * 3.0
    }

    fn port_row_height(&self) -> f32 {
        self.body_height + self.padding
    }
}

mod engine;
mod flow;
mod layout;
mod routing;
/// ELK runs only when the visible topology or measured geometry changes.
#[derive(Default)]
pub(super) struct Cache {
    flows: flow::Cache,
    entry: Option<(layout::Request, Result<Layout, String>)>,
    #[cfg(test)]
    runs: usize,
}

impl Cache {
    fn get(&mut self, request: layout::Request) -> Result<&Layout, &str> {
        if self
            .entry
            .as_ref()
            .is_none_or(|(previous, _)| previous != &request)
        {
            let result = request.layout();
            self.entry = Some((request, result));
            #[cfg(test)]
            {
                self.runs += 1;
            }
        }
        match &self.entry.as_ref().expect("layout request was evaluated").1 {
            Ok(layout) => Ok(layout),
            Err(error) => Err(error),
        }
    }
}
#[cfg(test)]
use crate::client::NodeIdentity;
use layout::{Layout, NodeLayout};
#[cfg(test)]
use layout::{layout, port_label};
use routing::path_distance;

#[allow(clippy::too_many_arguments)]
pub(super) fn show(
    ui: &mut egui::Ui,
    snapshot: &ClientSnapshot,
    blocks: &[Block<'_>],
    selected_node: &mut Option<Selection>,
    port_observation: &mut Option<PortObservation>,
    scroll_id: egui::Id,
    show_all_ports: bool,
    cache: &mut Cache,
    graphs: &mut crate::filter_graph::GraphExpansion,
) -> bool {
    let typography = Typography::new(ui);
    let request = layout::measure_with_graphs(
        snapshot,
        blocks,
        &typography,
        show_all_ports,
        graphs,
        &mut cache.flows,
    );
    let layout = match cache.get(request) {
        Ok(layout) => layout,
        Err(error) => {
            ui.colored_label(ui.visuals().error_fg_color, "Graph layout unavailable");
            ui.label(error);
            return false;
        }
    };
    let linked_ports = snapshot
        .links
        .iter()
        .flat_map(|link| [link.input_port_id, link.output_port_id])
        .collect::<BTreeSet<_>>();
    if layout.nodes.is_empty() {
        ui.weak("No nodes are visible in this view.");
        return false;
    }

    let mut toggle = None;
    let mut port_menu_opened = false;
    let viewport_height = viewport_height(ui.available_height());
    egui::Frame::canvas(ui.style()).show(ui, |ui| {
        egui::ScrollArea::both()
            .id_salt(scroll_id)
            .scroll_source(egui::scroll_area::ScrollSource::ALL)
            .on_hover_cursor(egui::CursorIcon::Grab)
            .on_drag_cursor(egui::CursorIcon::Grabbing)
            .max_height(viewport_height)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let canvas_size = egui::vec2(
                    layout.size.x.max(ui.available_width()),
                    layout.size.y.max(viewport_height),
                );
                let (response, painter) = ui.allocate_painter(canvas_size, egui::Sense::click());
                paint_grid(&painter, response.rect, ui.visuals());

                let origin = response.rect.min.to_vec2();
                let pointer = ui.input(|input| input.pointer.hover_pos())
                    .filter(|point| response.rect.contains(*point))
                    .map(|point| point - origin);
                let mut hovered = None::<(f32, u64)>;
                for link in &snapshot.links {
                    let Some(points) = layout.links.get(&link.id) else { continue; };
                    let distance = pointer.filter(|point| !layout.nodes.values().any(|node| node.rect.contains(*point)))
                        .map(|point| path_distance(point, points));
                    if let Some(distance) = distance.filter(|distance| *distance <= 6.0)
                        && hovered.is_none_or(|(best, id)| distance < best || (distance == best && link.id < id))
                    { hovered = Some((distance, link.id)); }
                    let color = match link.state.as_str() {
                        "active" => ui.visuals().hyperlink_color,
                        "paused" => ui.visuals().warn_fg_color,
                        state if state.starts_with("error") => ui.visuals().error_fg_color,
                        _ => ui.visuals().weak_text_color(),
                    };
                    let selected = matches!(selected_node, Some(Selection::Link(selected)) if selected.id == link.id && selected.serial == link.object_serial);
                    paint_link(&painter, points, origin, color, selected, distance.is_some_and(|d| d <= 6.0));
                }
                if let Some((_, id)) = hovered {
                    if response.clicked() { *selected_node = Selection::link(snapshot, id); }
                    if let Some(link) = snapshot.links.iter().find(|link| link.id == id) {
                        response.clone().on_hover_text(format!("{} to {} · {} · link {}", super::node_label(snapshot, link.output_node_id), super::node_label(snapshot, link.input_node_id), link.state, id));
                    }
                }

                let ports = snapshot
                    .ports
                    .iter()
                    .map(|port| (port.id, port))
                    .collect::<BTreeMap<_, _>>();
                for block in blocks {
                    let node = block.primary();
                    let identity = node.identity.expect("identified block");
                    let Some(geometry) = layout.nodes.get(&identity.object_id) else {
                        continue;
                    };
                    let rect = geometry.rect.translate(origin);
                    let selected = selected_node.and_then(Selection::node).is_some_and(|identity| block.contains(identity));
                    let node_response = ui.interact(
                        rect,
                        ui.scope_id().with(("pipewire-topology-node", identity)),
                        egui::Sense::click(),
                    );
                    if node_response.clicked() {
                        let node = selected_node.and_then(Selection::node).filter(|node| block.contains(*node))
                            .or(block.header_node().identity);
                        *selected_node = node.map(Selection::Node);
                        graphs.selected_stage = None;
                    }
                    if geometry.flow.stages.is_empty() { node_response.on_hover_text(match block {
                        Block::Node(node) => format!("{} · {} · {}", super::blocks::node_name(node), super::blocks::node_class(node), node.state),
                        Block::Group { nodes, .. } | Block::Client { nodes, .. } => nodes.iter().map(|node| format!("{} ({}) · {} · {}", super::blocks::node_name(node), node.object_id(), super::blocks::node_class(node), node.state)).collect::<Vec<_>>().join("\n"),
                    }); }

                    let fill = if selected && geometry.flow.stages.is_empty() {
                        ui.visuals().selection.bg_fill
                    } else {
                        ui.visuals().widgets.noninteractive.bg_fill
                    };
                    let stroke = if selected {
                        ui.visuals().selection.stroke
                    } else {
                        ui.visuals().widgets.noninteractive.bg_stroke
                    };
                    paint_node(&painter, rect, fill, stroke);
                    painter.line_segment(
                        [
                            egui::pos2(rect.left(), rect.top() + typography.header_height()),
                            egui::pos2(rect.right(), rect.top() + typography.header_height()),
                        ],
                        ui.visuals().widgets.noninteractive.bg_stroke,
                    );

                    let node_painter = painter.with_clip_rect(rect.shrink(typography.padding));
                    let name_pos = rect.left_top() + egui::vec2(
                        typography.padding + geometry.flow.header_offset(&typography), typography.padding);
                    let ids = block.ids();
                    let id_width = painter
                        .layout_no_wrap(
                            ids.clone(),
                            typography.monospace.clone(),
                            ui.visuals().weak_text_color(),
                        )
                        .size()
                        .x;
                    let name_painter = painter.with_clip_rect(egui::Rect::from_min_max(
                        name_pos,
                        egui::pos2(
                            rect.right() - id_width - typography.padding * 2.0,
                            rect.top() + typography.padding + typography.title_height,
                        ),
                    ));
                    name_painter.text(
                        name_pos,
                        egui::Align2::LEFT_TOP,
                        block.name(),
                        typography.body.clone(),
                        ui.visuals().text_color(),
                    );
                    node_painter.text(
                        rect.left_top()
                            + egui::vec2(
                                typography.padding,
                                typography.title_height + typography.padding * 2.0,
                            ),
                        egui::Align2::LEFT_TOP,
                        block.class(),
                        typography.body.clone(),
                        ui.visuals().weak_text_color(),
                    );
                    node_painter.text(
                        rect.right_top() + egui::vec2(-typography.padding, typography.padding),
                        egui::Align2::RIGHT_TOP,
                        ids,
                        typography.monospace.clone(),
                        ui.visuals().weak_text_color(),
                    );

                    if let Some(id) = geometry.flow.show(ui, rect, &typography, graphs.selected_stage) {
                        toggle = Some(id);
                    }
                    paint_ports(
                        &painter,
                        geometry,
                        &layout.port_positions,
                        &linked_ports,
                        origin,
                        ui.visuals(),
                        &typography.body,
                    );
                    for port_id in geometry.input_ports.iter().chain(&geometry.output_ports) {
                        let Some(position) = layout.port_positions.get(port_id) else { continue; };
                        let Some(port_node) = ports.get(port_id).and_then(|port| {
                            snapshot.nodes.iter().find(|node| node.object_id() == port.node_id)
                        }).and_then(|node| node.identity) else { continue; };
                        let center = *position + origin;
                        let half_height = typography.port_row_height() * 0.5;
                        let direction = if geometry.output_ports.contains(port_id) { PortDirection::Output } else { PortDirection::Input };
                        let label_rect = geometry.label_rect(direction).translate(origin);
                        let (left, right) = if direction == PortDirection::Output {
                            (label_rect.left(), center.x + 10.0)
                        } else { (center.x - 10.0, label_rect.right()) };
                        let rect = egui::Rect::from_min_max(
                            egui::pos2(left, center.y - half_height),
                            egui::pos2(right, center.y + half_height),
                        );
                        let response = ui.interact(rect, ui.scope_id().with(("pipewire-topology-port", port_node, port_id)), egui::Sense::click());
                        if matches!(selected_node, Some(Selection::Port(selected)) if selected.node == port_node && selected.id == *port_id) {
                            painter.circle_stroke(center, 7.0, ui.visuals().selection.stroke);
                        }
                        if response.clicked() { *selected_node = Selection::port(snapshot, *port_id); }
                        let mut description = format!("{} ({}) · {} ({})", block.nodes().find(|node| node.identity == Some(port_node)).expect("block port owner").name, port_node.object_id, ports[port_id].name, port_id);
                        if !linked_ports.contains(port_id) {
                            description.push_str("\nNo PipeWire link; this does not establish whether the owner has bound parameter data.");
                        }
                        response.clone().on_hover_text(description);
                        let menu = response.context_menu(|ui| {
                            let target = PortObservation::resolve(snapshot, port_node, *port_id);
                            if ui.add_enabled(target.is_some(), egui::Button::new("View ndarray"))
                                .on_disabled_hover_text("No unambiguous bounded ndarray observation queue for this port.")
                                .clicked()
                            {
                                *selected_node = Selection::port(snapshot, *port_id);
                                *port_observation = target;
                                ui.close();
                            }
                        });
                        port_menu_opened |= response.secondary_clicked() && menu.is_some();
                    }
                }
            });
    });
    if !matches!(selected_node, Some(Selection::Node(_))) {
        graphs.selected_stage = None;
    }
    if let Some(action) = toggle {
        match action {
            flow::Action::Controller(id) => {
                graphs.toggle(id);
                graphs.selected_stage = None;
                *selected_node = Some(Selection::Node(id));
            }
            flow::Action::Inspect(id, index) | flow::Action::Ports(id, index) => {
                if matches!(action, flow::Action::Ports(..)) {
                    graphs.toggle_stage(id, index);
                }
                graphs.selected_stage = Some((id, index));
                *selected_node = Some(Selection::Node(id));
            }
        }
        ui.ctx().request_repaint();
    }
    port_menu_opened
}

fn viewport_height(available_height: f32) -> f32 {
    if available_height.is_finite() {
        available_height.max(1.0)
    } else {
        320.0
    }
}

fn paint_grid(painter: &egui::Painter, rect: egui::Rect, visuals: &egui::Visuals) {
    let stroke = egui::Stroke::new(
        1.0_f32,
        visuals
            .widgets
            .noninteractive
            .bg_stroke
            .color
            .gamma_multiply(0.35),
    );
    let mut x = rect.left();
    while x <= rect.right() {
        painter.line_segment(
            [egui::pos2(x, rect.top()), egui::pos2(x, rect.bottom())],
            stroke,
        );
        x += GRID_SPACING;
    }
    let mut y = rect.top();
    while y <= rect.bottom() {
        painter.line_segment(
            [egui::pos2(rect.left(), y), egui::pos2(rect.right(), y)],
            stroke,
        );
        y += GRID_SPACING;
    }
}

fn paint_node(
    painter: &egui::Painter,
    rect: egui::Rect,
    fill: egui::Color32,
    stroke: egui::Stroke,
) {
    painter.rect_filled(rect, 5.0, fill);
    painter.rect_stroke(rect, 5.0, stroke, egui::StrokeKind::Inside);
}

fn paint_link(
    painter: &egui::Painter,
    points: &[egui::Pos2],
    origin: egui::Vec2,
    color: egui::Color32,
    selected: bool,
    hovered: bool,
) {
    let width = if selected {
        4.0
    } else if hovered {
        3.0
    } else {
        2.0
    };
    painter.add(egui::Shape::line(
        points.iter().map(|point| *point + origin).collect(),
        egui::Stroke::new(width, color),
    ));
}

fn paint_socket(
    painter: &egui::Painter,
    position: egui::Pos2,
    linked: bool,
    visuals: &egui::Visuals,
) {
    if linked {
        painter.circle_filled(position, 4.0, visuals.hyperlink_color);
    } else {
        painter.circle_stroke(
            position,
            4.0,
            egui::Stroke::new(1.5, visuals.weak_text_color()),
        );
    }
}

fn paint_ports(
    painter: &egui::Painter,
    node: &NodeLayout,
    port_positions: &BTreeMap<u64, egui::Pos2>,
    linked_ports: &BTreeSet<u64>,
    origin: egui::Vec2,
    visuals: &egui::Visuals,
    font: &egui::FontId,
) {
    let input_text =
        painter.with_clip_rect(node.label_rect(PortDirection::Input).translate(origin));
    let output_text =
        painter.with_clip_rect(node.label_rect(PortDirection::Output).translate(origin));
    for port_id in &node.input_ports {
        let (Some(position), Some(label)) =
            (port_positions.get(port_id), node.port_labels.get(port_id))
        else {
            continue;
        };
        let position = *position + origin;
        paint_socket(painter, position, linked_ports.contains(port_id), visuals);
        input_text.text(
            position + egui::vec2(8.0, 0.0),
            egui::Align2::LEFT_CENTER,
            label,
            font.clone(),
            visuals.text_color(),
        );
    }
    for port_id in &node.output_ports {
        let (Some(position), Some(label)) =
            (port_positions.get(port_id), node.port_labels.get(port_id))
        else {
            continue;
        };
        let position = *position + origin;
        paint_socket(painter, position, linked_ports.contains(port_id), visuals);
        output_text.text(
            position - egui::vec2(8.0, 0.0),
            egui::Align2::RIGHT_CENTER,
            label,
            font.clone(),
            visuals.text_color(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::{ConnectionGeneration, LinkSnapshot, NodeSnapshot, PortSnapshot};

    #[test]
    fn filter_graph_expands_inside_its_node_and_collapses() {
        use crate::filter_graph::{
            GraphExpansion,
            tests::{SAMPLE, fixture},
        };
        let (snapshot, rtc) = fixture(SAMPLE, "compute");
        let mut graphs = GraphExpansion::default();
        graphs.sync(&snapshot, &rtc, true);
        let context = egui::Context::default();
        let mut cache = Cache::default();
        let mut selection = None;
        let selected = std::cell::Cell::new(None);
        let mut frame = |events| {
            context.run_test_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1200., 900.),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    show(
                        ui,
                        &snapshot,
                        &blocks(&snapshot),
                        &mut selection,
                        &mut None,
                        egui::Id::unique("graph"),
                        true,
                        &mut cache,
                        &mut graphs,
                    );
                    selected.set(graphs.selected_stage);
                },
            )
        };
        let find = |output: &egui::FullOutput, label: &str| {
            output.shapes.iter().find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text() == label => {
                    Some(text.pos + text.galley.size() * 0.5)
                }
                _ => None,
            })
        };
        let mut click = |title: &str, icon: bool| {
            let before = frame(vec![]);
            let pos = before
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.text() == title => Some(egui::pos2(
                        if icon {
                            text.pos.x - 13.
                        } else {
                            text.pos.x + text.galley.size().x * 0.5
                        },
                        text.pos.y + text.galley.size().y * 0.5,
                    )),
                    _ => None,
                })
                .expect("controller header");
            frame(vec![egui::Event::PointerMoved(pos)]);
            for pressed in [true, false] {
                frame(vec![egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Default::default(),
                }]);
            }
            frame(vec![])
        };
        let expanded = click("compute", true);
        let a = find(&expanded, "a").expect("source stage");
        let b = find(&expanded, "b").expect("sink stage");
        assert!(a.x < b.x);
        assert!(find(&expanded, "raw").unwrap().x < a.x);
        assert!(find(&expanded, "result").unwrap().x > b.x);
        assert!(
            !expanded
                .shapes
                .iter()
                .any(|s| matches!(&s.shape, egui::Shape::Text(t)
            if t.galley.text().contains("Collapse") || t.galley.text().contains('→')))
        );
        assert!(find(&expanded, "x").is_none());
        let inspected = click("b", false);
        assert_eq!(
            selected.get(),
            Some((snapshot.nodes[1].identity.unwrap(), 1))
        );
        assert!(find(&inspected, "y").is_none());
        let ports = click("a", true);
        assert_eq!(
            selected.get(),
            Some((snapshot.nodes[1].identity.unwrap(), 0))
        );
        assert!(find(&ports, "x").is_some());
        assert!(find(&ports, "y").is_none());
        let both = click("b", true);
        assert!(find(&both, "x").unwrap().x < find(&both, "y").unwrap().x);
        assert!(find(&both, "out").is_some());
        let collapsed = click("compute", true);
        assert_eq!(selected.get(), None);
        assert!(find(&collapsed, "a").is_none());
        assert!(find(&collapsed, "compute").is_some());
        assert!(find(&collapsed, "Expand compute · Julia · 2 stages").is_none());
    }

    #[test]
    fn layout_cache_reuses_geometry_until_topology_or_measurements_change() {
        let context = egui::Context::default();
        let mut snapshot = group_snapshot();
        let mut cache = Cache::default();
        let _ = context.run_test_ui(Default::default(), |ui| {
            let typography = Typography::new(ui);
            let request = |snapshot: &ClientSnapshot| {
                layout::measure(snapshot, &blocks(snapshot), &typography, true)
            };
            cache.get(request(&snapshot)).unwrap();
            cache.get(request(&snapshot)).unwrap();
            snapshot.links[0].state = "paused".into();
            snapshot.nodes[0].state = "idle".into();
            cache.get(request(&snapshot)).unwrap();
            assert_eq!(
                cache.runs, 1,
                "repainting and observed state do not rerun ELK"
            );

            snapshot.ports[0].name = "longer published port label ".repeat(5);
            cache.get(request(&snapshot)).unwrap();
            assert_eq!(
                cache.runs, 2,
                "new measured label width invalidates geometry"
            );
            snapshot.links.pop();
            cache.get(request(&snapshot)).unwrap();
            assert_eq!(cache.runs, 3, "removed links invalidate geometry");

            ui.style_mut()
                .text_styles
                .get_mut(&egui::TextStyle::Body)
                .unwrap()
                .size *= 1.5;
            cache
                .get(layout::measure(
                    &snapshot,
                    &blocks(&snapshot),
                    &Typography::new(ui),
                    true,
                ))
                .unwrap();
            assert_eq!(cache.runs, 4, "font measurements invalidate geometry");
        });
    }
    use crate::test_ui::HeadlessContext as _;

    fn node(object_id: u64, name: &str) -> NodeSnapshot {
        NodeSnapshot {
            identity: Some(NodeIdentity::new(ConnectionGeneration(1), object_id)),
            name: name.into(),
            ..NodeSnapshot::default()
        }
    }

    fn link(id: u64, output_node_id: u64, input_node_id: u64) -> LinkSnapshot {
        LinkSnapshot {
            object_serial: None,
            id,
            output_node_id,
            output_port_id: id * 2,
            input_node_id,
            input_port_id: id * 2 + 1,
            state: "active".into(),
        }
    }

    fn group_properties() -> std::sync::Arc<std::collections::BTreeMap<String, String>> {
        std::sync::Arc::new(std::collections::BTreeMap::from([
            ("pipewireao.graph.group.id".into(), "owner-instance".into()),
            (
                "pipewireao.graph.group.name".into(),
                "Published group".into(),
            ),
            (
                "pipewireao.graph.group.class".into(),
                "Published class".into(),
            ),
        ]))
    }

    fn group_snapshot() -> ClientSnapshot {
        ClientSnapshot {
            connection_generation: Some(ConnectionGeneration(1)),
            nodes: vec![
                node(10, "camera"),
                NodeSnapshot {
                    media_class: "Video/Sink".into(),
                    info_properties: group_properties(),
                    ..node(11, "unrelated-one")
                },
                NodeSnapshot {
                    media_class: "Video/Source".into(),
                    info_properties: group_properties(),
                    ..node(12, "unrelated-two")
                },
                node(13, "viewer"),
            ],
            ports: vec![
                PortSnapshot {
                    id: 2,
                    node_id: 10,
                    name: "camera-out".into(),
                    direction: PortDirection::Output,
                    object_serial: Some(102),
                },
                PortSnapshot {
                    id: 3,
                    node_id: 11,
                    name: "queue-in".into(),
                    direction: PortDirection::Input,
                    object_serial: Some(103),
                },
                PortSnapshot {
                    id: 4,
                    node_id: 12,
                    name: "queue-out".into(),
                    direction: PortDirection::Output,
                    object_serial: Some(104),
                },
                PortSnapshot {
                    id: 5,
                    node_id: 13,
                    name: "viewer-in".into(),
                    direction: PortDirection::Input,
                    object_serial: Some(105),
                },
            ],
            links: vec![link(1, 10, 11), link(2, 12, 13)],
            ..Default::default()
        }
    }

    #[test]
    fn explicit_group_block_preserves_ports_and_places_connected_blocks_in_order() {
        let mut snapshot = group_snapshot();
        // Preserve every published port, including unexpected endpoint directions.
        snapshot.ports.extend([
            PortSnapshot {
                id: 6,
                node_id: 11,
                name: "queue-out-extra".into(),
                direction: PortDirection::Output,
                object_serial: Some(106),
            },
            PortSnapshot {
                id: 7,
                node_id: 12,
                name: "queue-in-extra".into(),
                direction: PortDirection::Input,
                object_serial: Some(107),
            },
        ]);
        let blocks = blocks(&snapshot);
        assert_eq!(blocks.len(), 3);
        let context = egui::Context::default();
        let _ = context.run_test_ui(Default::default(), |ui| {
            let layout =
                layout(&snapshot, &blocks, &Typography::new(ui), true).expect("ELK layout");
            assert_eq!(layout.nodes.len(), 3);
            assert_eq!(layout.port_positions.len(), snapshot.ports.len());
            let queue = &layout.nodes[&11];
            assert_eq!(queue.input_ports, vec![3, 7]);
            assert_eq!(queue.output_ports, vec![4, 6]);
            assert_eq!(layout.port_positions[&3].x, queue.rect.left());
            assert_eq!(layout.port_positions[&4].x, queue.rect.right());
            for link in &snapshot.links {
                assert!(layout.port_positions.contains_key(&link.input_port_id));
                assert!(layout.port_positions.contains_key(&link.output_port_id));
            }
            let flow =
                super::layout(&snapshot, &blocks, &Typography::new(ui), false).expect("ELK layout");
            assert_eq!(flow.nodes[&11].input_ports, vec![3]);
            assert_eq!(flow.nodes[&11].output_ports, vec![4]);
            assert_eq!(flow.port_positions.len(), 4);
        });
        assert_eq!(snapshot.nodes.len(), 4);
        assert_eq!(snapshot.links.len(), 2);
    }

    #[test]
    fn explicit_group_ports_keep_exact_names_and_real_selection_ids() {
        let snapshot = group_snapshot();
        let grouped = blocks(&snapshot);
        let group = grouped
            .iter()
            .find(|block| matches!(block, Block::Group { .. }))
            .unwrap();
        assert_eq!(group.ids(), "11 / 12");
        assert_eq!(port_label(&snapshot, group, &snapshot.ports[1]), "queue-in");
        assert_eq!(
            port_label(&snapshot, group, &snapshot.ports[2]),
            "queue-out"
        );
        assert!(group.contains(snapshot.nodes[1].identity.unwrap()));
        assert!(group.contains(snapshot.nodes[2].identity.unwrap()));
    }

    #[test]
    fn client_layout_keeps_every_member_port_and_internal_link() {
        let mut snapshot = group_snapshot();
        snapshot.connection_generation = Some(ConnectionGeneration(1));
        // Three ordinary nodes share a client; the explicit group remains its own block.
        snapshot.nodes.push(node(14, "feedback"));
        for index in [0, 3, 4] {
            snapshot.nodes[index].client_id = Some(91);
        }
        snapshot.ports.push(PortSnapshot {
            id: 6,
            node_id: 14,
            name: "out".into(),
            direction: PortDirection::Output,
            object_serial: Some(106),
        });
        snapshot.links.push(LinkSnapshot {
            object_serial: None,
            id: 3,
            output_node_id: 14,
            output_port_id: 6,
            input_node_id: 13,
            input_port_id: 5,
            state: "active".into(),
        });
        let grouped = super::super::blocks::group_clients(&snapshot, blocks(&snapshot));
        assert_eq!(grouped.len(), 2);
        let context = egui::Context::default();
        let _ = context.run_test_ui(Default::default(), |ui| {
            let geometry =
                layout(&snapshot, &grouped, &Typography::new(ui), false).expect("ELK layout");
            assert_eq!(geometry.nodes.len(), 2);
            assert_eq!(geometry.port_positions.len(), 5);
            assert_eq!(geometry.nodes[&10].input_ports, vec![5]);
            assert!(geometry.nodes[&10].output_ports.contains(&6));
            let path = &geometry.links[&3];
            let rect = geometry.nodes[&10].rect;
            assert_eq!(path[0], geometry.port_positions[&6]);
            assert_eq!(*path.last().unwrap(), geometry.port_positions[&5]);
            assert!(
                path.iter()
                    .any(|point| point.y < rect.top() || point.y > rect.bottom())
            );
            assert!(path.iter().any(|point| point.x > rect.right()));
            assert!(path.iter().any(|point| point.x < rect.left()));
            assert!(geometry.links.contains_key(&1));
            // The published within-client link still has both real port coordinates.
            assert!(
                geometry
                    .port_positions
                    .contains_key(&snapshot.links[2].input_port_id)
            );
            assert!(
                geometry
                    .port_positions
                    .contains_key(&snapshot.links[2].output_port_id)
            );
        });
        assert_eq!(snapshot.links.len(), 3);
    }

    #[test]
    fn client_port_labels_identify_endpoint_and_multiple_ports() {
        let mut snapshot = group_snapshot();
        snapshot.connection_generation = Some(ConnectionGeneration(1));
        snapshot.nodes[0].client_id = Some(91);
        snapshot.nodes[3].client_id = Some(91);
        let grouped = super::super::blocks::group_clients(&snapshot, blocks(&snapshot));
        let client = grouped
            .iter()
            .find(|block| matches!(block, Block::Client { .. }))
            .unwrap();
        assert_eq!(port_label(&snapshot, client, &snapshot.ports[0]), "camera");
        drop(grouped);
        snapshot.ports.push(PortSnapshot {
            id: 6,
            node_id: 10,
            name: "extra".into(),
            direction: PortDirection::Output,
            object_serial: Some(106),
        });
        let grouped = super::super::blocks::group_clients(&snapshot, blocks(&snapshot));
        let client = grouped
            .iter()
            .find(|block| matches!(block, Block::Client { .. }))
            .unwrap();
        assert_eq!(
            port_label(&snapshot, client, &snapshot.ports[0]),
            "camera: camera-out"
        );
        assert_eq!(
            port_label(&snapshot, client, &snapshot.ports[4]),
            "camera: extra"
        );
    }

    #[test]
    fn viewport_height_fills_available_panel() {
        assert_eq!(viewport_height(f32::INFINITY), 320.0);
        assert_eq!(viewport_height(f32::NAN), 320.0);
        assert_eq!(viewport_height(100.0), 100.0);
        assert_eq!(viewport_height(2_000.0), 2_000.0);
    }

    fn frame(
        context: &egui::Context,
        snapshot: &ClientSnapshot,
        selected: &mut Option<NodeIdentity>,
        events: Vec<egui::Event>,
        port: &mut Option<PortObservation>,
    ) -> egui::FullOutput {
        frame_with_blocks(context, snapshot, &blocks(snapshot), selected, events, port)
    }

    fn frame_with_blocks(
        context: &egui::Context,
        snapshot: &ClientSnapshot,
        blocks: &[Block<'_>],
        selected: &mut Option<NodeIdentity>,
        events: Vec<egui::Event>,
        port: &mut Option<PortObservation>,
    ) -> egui::FullOutput {
        context.run_test_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900.0, 800.0),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                let mut selection = selected.map(Selection::Node);
                show(
                    ui,
                    snapshot,
                    blocks,
                    &mut selection,
                    port,
                    egui::Id::unique("test-topology"),
                    true,
                    &mut Cache::default(),
                    &mut Default::default(),
                );
                *selected = selection.and_then(Selection::node);
            },
        )
    }

    fn text_rect(output: &egui::FullOutput, label: &str, font: &egui::FontId) -> egui::Rect {
        let text = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text() == label => {
                    Some((text, shape.clip_rect))
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing topology text: {label}"));
        assert_eq!(&text.0.galley.job.sections[0].format.font_id, font);
        let rect = text.0.galley.rect.translate(text.0.pos.to_vec2());
        assert!(text.1.contains_rect(rect), "clipped topology text: {label}");
        rect
    }

    #[test]
    fn background_drag_pans_both_axes_without_selecting_or_relaying_out() {
        let mut snapshot = group_snapshot();
        snapshot.ports.extend((0..40).map(|row| PortSnapshot {
            id: 1000 + row,
            node_id: 11,
            name: format!("extra-{row:02}"),
            direction: PortDirection::Input,
            object_serial: None,
        }));
        let context = egui::Context::default();
        let mut cache = Cache::default();
        let mut selection = Selection::port(&snapshot, 2);
        let initial_selection = selection;
        let mut observation = None;
        let mut frame = |events| {
            context.run_test_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(600.0, 300.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    show(
                        ui,
                        &snapshot,
                        &blocks(&snapshot),
                        &mut selection,
                        &mut observation,
                        egui::Id::unique("drag-pan"),
                        true,
                        &mut cache,
                        &mut Default::default(),
                    );
                },
            )
        };
        frame(vec![]);
        let before = frame(vec![]);
        let start = egui::pos2(300.0, 220.0);
        let end = start - egui::vec2(100.0, 20.0);
        frame(vec![
            egui::Event::PointerMoved(start),
            egui::Event::PointerButton {
                pos: start,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
        ]);
        frame(vec![egui::Event::PointerMoved(end)]);
        let after = frame(vec![egui::Event::PointerButton {
            pos: end,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }]);
        let font = egui::TextStyle::Body.resolve(&context.global_style());
        let before = text_rect(&before, "Published group", &font);
        let after = text_rect(&after, "Published group", &font);
        assert!(
            after.left() < before.left() - 50.0,
            "horizontal drag must pan"
        );
        assert!(after.top() < before.top() - 5.0, "vertical drag must pan");
        assert_eq!(
            selection, initial_selection,
            "a drag must not become a click"
        );
        assert!(observation.is_none(), "panning must not start observation");
        assert_eq!(cache.runs, 1, "panning must not rerun ELK");
    }

    #[test]
    fn group_ports_select_their_real_endpoint_and_header_retains_selection() {
        let snapshot = group_snapshot();
        let context = egui::Context::default();
        let body = egui::TextStyle::Body.resolve(&context.global_style());
        let input = snapshot.nodes[1].identity.unwrap();
        let output = snapshot.nodes[2].identity.unwrap();
        let mut selected = Some(output);
        frame(&context, &snapshot, &mut selected, vec![], &mut None);
        let painted = frame(&context, &snapshot, &mut selected, vec![], &mut None);
        assert_eq!(selected, Some(output));
        let title = text_rect(&painted, "Published group", &body).center();
        let input_port = text_rect(&painted, "queue-in", &body).center();
        let output_port = text_rect(&painted, "queue-out", &body).center();
        for (position, expected) in [(title, output), (input_port, input), (output_port, output)] {
            frame(
                &context,
                &snapshot,
                &mut selected,
                vec![
                    egui::Event::PointerMoved(position),
                    egui::Event::PointerButton {
                        pos: position,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: egui::Modifiers::NONE,
                    },
                    egui::Event::PointerButton {
                        pos: position,
                        button: egui::PointerButton::Primary,
                        pressed: false,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
                &mut None,
            );
            assert_eq!(selected, Some(expected));
        }
    }

    #[test]
    fn topology_text_scales_without_overlap_and_selection_is_preserved() {
        let snapshot = ClientSnapshot {
            nodes: vec![
                NodeSnapshot {
                    media_class: "Video/Source".into(),
                    ..node(10, "source")
                },
                node(11, "second"),
            ],
            ports: vec![
                PortSnapshot {
                    id: 1,
                    object_serial: None,
                    node_id: 10,
                    name: "out-a".into(),
                    direction: PortDirection::Output,
                },
                PortSnapshot {
                    id: 2,
                    object_serial: None,
                    node_id: 10,
                    name: "out-b".into(),
                    direction: PortDirection::Output,
                },
                PortSnapshot {
                    id: 3,
                    object_serial: None,
                    node_id: 10,
                    name: "in".into(),
                    direction: PortDirection::Input,
                },
            ],
            ..Default::default()
        };
        for visuals in [egui::Visuals::light(), egui::Visuals::dark()] {
            for size in [14.0, 28.0] {
                let context = egui::Context::default();
                context.set_visuals(visuals.clone());
                let body = egui::FontId::proportional(size);
                let monospace = egui::FontId::monospace(size + 2.0);
                context.global_style_mut(|style| {
                    style
                        .text_styles
                        .insert(egui::TextStyle::Body, body.clone());
                    style
                        .text_styles
                        .insert(egui::TextStyle::Monospace, monospace.clone());
                });
                let mut selected = Some(snapshot.nodes[1].identity.unwrap());
                frame(&context, &snapshot, &mut selected, Vec::new(), &mut None);
                let output = frame(&context, &snapshot, &mut selected, Vec::new(), &mut None);
                assert_eq!(selected, snapshot.nodes[1].identity);
                let name = text_rect(&output, "source", &body);
                let id = text_rect(&output, "10", &monospace);
                let class = text_rect(&output, "Video/Source", &body);
                let first_port = text_rect(&output, "out-a", &body);
                let second_port = text_rect(&output, "out-b", &body);
                let input_port = text_rect(&output, "in", &body);
                assert!(name.right() < id.left());
                assert!(name.bottom().max(id.bottom()) < class.top());
                assert!(class.bottom() < first_port.top());
                assert!(first_port.bottom() < second_port.top());
                assert!(input_port.right() < first_port.left());
                let position = name.center();
                frame(
                    &context,
                    &snapshot,
                    &mut selected,
                    vec![
                        egui::Event::PointerMoved(position),
                        egui::Event::PointerButton {
                            pos: position,
                            button: egui::PointerButton::Primary,
                            pressed: true,
                            modifiers: egui::Modifiers::NONE,
                        },
                        egui::Event::PointerButton {
                            pos: position,
                            button: egui::PointerButton::Primary,
                            pressed: false,
                            modifiers: egui::Modifiers::NONE,
                        },
                    ],
                    &mut None,
                );
                assert_eq!(selected, snapshot.nodes[0].identity);
            }
        }
    }

    fn observation_snapshot() -> ClientSnapshot {
        use crate::client::ConnectionStatus;
        use std::{collections::BTreeMap, sync::Arc};
        let identity = NodeIdentity::with_object_serial(ConnectionGeneration(1), 10, Some(1010));
        ClientSnapshot {
            connection_generation: Some(ConnectionGeneration(1)),
            connection_status: ConnectionStatus::Connected,
            nodes: vec![
                NodeSnapshot {
                    identity: Some(NodeIdentity::with_object_serial(
                        ConnectionGeneration(1),
                        11,
                        Some(1011),
                    )),
                    name: "queue-input".into(),
                    media_class: "Data/Sink".into(),
                    queue_id: "queue".into(),
                    info_properties: group_properties(),
                    ..NodeSnapshot::default()
                },
                NodeSnapshot {
                    identity: Some(identity),
                    name: "queue-output".into(),
                    media_class: "Data/Source".into(),
                    device_api: "pipewireao.queue".into(),
                    queue_id: "queue".into(),
                    info_properties: Arc::new(BTreeMap::from([
                        ("pipewireao.graph.group.id".into(), "owner-instance".into()),
                        (
                            "pipewireao.graph.group.name".into(),
                            "Published group".into(),
                        ),
                        (
                            "pipewireao.graph.group.class".into(),
                            "Published class".into(),
                        ),
                        ("queue.storage".into(), "copy".into()),
                        ("queue.overflow".into(), "drop-oldest".into()),
                        ("queue.max-buffers".into(), "1".into()),
                    ])),
                    ..NodeSnapshot::default()
                },
            ],
            ports: vec![
                PortSnapshot {
                    id: 21,
                    object_serial: Some(2021),
                    node_id: 11,
                    name: "pixels-in".into(),
                    direction: PortDirection::Input,
                },
                PortSnapshot {
                    id: 20,
                    object_serial: Some(2020),
                    node_id: 10,
                    name: "pixels".into(),
                    direction: PortDirection::Output,
                },
            ],
            ..ClientSnapshot::default()
        }
    }

    #[test]
    fn port_context_action_requests_the_existing_ndarray_queue() {
        let snapshot = observation_snapshot();
        let identity = snapshot.nodes[1].identity.unwrap();
        let context = egui::Context::default();
        let body = egui::TextStyle::Body.resolve(&context.global_style());
        let mut selected = None;
        let mut target = None;
        frame(&context, &snapshot, &mut selected, vec![], &mut target);
        let initial = frame(&context, &snapshot, &mut selected, vec![], &mut target);
        let port_position = text_rect(&initial, "pixels", &body).center();
        let click = |position, button| {
            vec![
                egui::Event::PointerMoved(position),
                egui::Event::PointerButton {
                    pos: position,
                    button,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
                egui::Event::PointerButton {
                    pos: position,
                    button,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        };
        frame(
            &context,
            &snapshot,
            &mut selected,
            click(port_position, egui::PointerButton::Secondary),
            &mut target,
        );
        let menu = frame(&context, &snapshot, &mut selected, vec![], &mut target);
        let action = text_rect(&menu, "View ndarray", &body).center();
        frame(
            &context,
            &snapshot,
            &mut selected,
            click(action, egui::PointerButton::Primary),
            &mut target,
        );
        assert_eq!(target, PortObservation::resolve(&snapshot, identity, 20));
        assert!(target.is_some());
        assert_eq!(selected, Some(identity));
    }

    #[test]
    fn client_ports_select_real_endpoints_and_resolve_hidden_observation_queue() {
        let mut snapshot = observation_snapshot();
        for (id, name) in [(12, "alpha"), (13, "beta")] {
            snapshot.nodes.push(NodeSnapshot {
                identity: Some(NodeIdentity::with_object_serial(
                    ConnectionGeneration(1),
                    id,
                    Some(id + 1000),
                )),
                client_id: Some(91),
                has_controls: id == 13,
                ..node(id, name)
            });
            snapshot.ports.push(PortSnapshot {
                id: id + 10,
                node_id: id,
                name: "port".into(),
                direction: if id == 12 {
                    PortDirection::Output
                } else {
                    PortDirection::Input
                },
                object_serial: Some(id + 2000),
            });
        }
        snapshot.nodes[0].device_api = "pipewireao.queue".into();
        snapshot.links.push(LinkSnapshot {
            object_serial: Some(3001),
            id: 1,
            output_node_id: 12,
            output_port_id: 22,
            input_node_id: 11,
            input_port_id: 21,
            state: "active".into(),
        });
        snapshot.links.push(LinkSnapshot {
            object_serial: None,
            id: 2,
            output_node_id: 12,
            output_port_id: 22,
            input_node_id: 13,
            input_port_id: 23,
            state: "active".into(),
        });
        let grouped = super::super::blocks::group_clients(
            &snapshot,
            blocks(&snapshot)
                .into_iter()
                .filter(|block| matches!(block, Block::Node(_)))
                .collect(),
        );
        assert!(matches!(grouped.as_slice(), [Block::Client { .. }]));
        let context = egui::Context::default();
        let body = egui::TextStyle::Body.resolve(&context.global_style());
        let alpha = snapshot.nodes[2].identity.unwrap();
        let beta = snapshot.nodes[3].identity.unwrap();
        let mut selected = Some(beta);
        let mut target = None;
        let click = |position, button| {
            vec![
                egui::Event::PointerMoved(position),
                egui::Event::PointerButton {
                    pos: position,
                    button,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
                egui::Event::PointerButton {
                    pos: position,
                    button,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        };
        frame_with_blocks(
            &context,
            &snapshot,
            &grouped,
            &mut selected,
            vec![],
            &mut target,
        );
        let painted = frame_with_blocks(
            &context,
            &snapshot,
            &grouped,
            &mut selected,
            vec![],
            &mut target,
        );
        let title = text_rect(&painted, "Client 91", &body).center();
        let alpha_position = text_rect(&painted, "alpha", &body).center();
        let beta_position = text_rect(&painted, "beta", &body).center();
        selected = None;
        frame_with_blocks(
            &context,
            &snapshot,
            &grouped,
            &mut selected,
            click(title, egui::PointerButton::Primary),
            &mut target,
        );
        assert_eq!(selected, Some(beta));
        for (position, expected) in [
            (title, beta),
            (alpha_position, alpha),
            (title, alpha),
            (beta_position, beta),
        ] {
            frame_with_blocks(
                &context,
                &snapshot,
                &grouped,
                &mut selected,
                click(position, egui::PointerButton::Primary),
                &mut target,
            );
            assert_eq!(selected, Some(expected));
        }
        frame_with_blocks(
            &context,
            &snapshot,
            &grouped,
            &mut selected,
            click(alpha_position, egui::PointerButton::Secondary),
            &mut target,
        );
        let menu = frame_with_blocks(
            &context,
            &snapshot,
            &grouped,
            &mut selected,
            vec![],
            &mut target,
        );
        let action = text_rect(&menu, "View ndarray", &body).center();
        frame_with_blocks(
            &context,
            &snapshot,
            &grouped,
            &mut selected,
            click(action, egui::PointerButton::Primary),
            &mut target,
        );
        assert_eq!(selected, Some(alpha));
        assert_eq!(target, PortObservation::resolve(&snapshot, alpha, 22));
        assert!(target.is_some());
    }
    #[test]
    fn rendered_links_and_ports_select_the_exact_physical_object() {
        let snapshot = group_snapshot();
        let context = egui::Context::default();
        let mut selection = None;
        let mut observation = None;
        let frame = |selection: &mut Option<Selection>,
                     events,
                     observation: &mut Option<PortObservation>| {
            context.run_test_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1400.0, 800.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    show(
                        ui,
                        &snapshot,
                        &blocks(&snapshot),
                        selection,
                        observation,
                        egui::Id::unique("select-objects"),
                        true,
                        &mut Cache::default(),
                        &mut Default::default(),
                    );
                },
            )
        };
        let click = |pos| {
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        };
        frame(&mut selection, vec![], &mut observation);
        let output = frame(&mut selection, vec![], &mut observation);
        let edge = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Path(path) if path.stroke.width == 2.0 => {
                    Some(path.points[path.points.len() / 2])
                }
                _ => None,
            })
            .expect("rendered physical link");
        frame(&mut selection, click(edge), &mut observation);
        assert_eq!(selection, Selection::link(&snapshot, 1));
        assert!(matches!(selection, Some(Selection::Link(_))));
        let body = egui::TextStyle::Body.resolve(&context.global_style());
        let port = text_rect(&output, "queue-out", &body).center();
        frame(&mut selection, click(port), &mut observation);
        assert_eq!(selection, Selection::port(&snapshot, 4));
        assert!(matches!(selection, Some(Selection::Port(_))));
        assert!(
            observation.is_none(),
            "selection never starts observation or changes transport"
        );
    }
    #[test]
    fn unused_real_ports_are_visible_and_hollow_while_linked_ports_are_filled() {
        let mut snapshot = group_snapshot();
        snapshot.ports.push(PortSnapshot {
            id: 99,
            object_serial: Some(199),
            node_id: 10,
            name: "unused-input".into(),
            direction: PortDirection::Input,
        });
        let context = egui::Context::default();
        frame(&context, &snapshot, &mut None, vec![], &mut None);
        let painted = frame(&context, &snapshot, &mut None, vec![], &mut None);
        let ports = painted
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Circle(circle) if circle.radius == 4.0 => Some(circle),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(ports.len(), 5);
        assert_eq!(
            ports
                .iter()
                .filter(|circle| circle.fill != egui::Color32::TRANSPARENT)
                .count(),
            4
        );
        assert_eq!(
            ports
                .iter()
                .filter(|circle| circle.fill == egui::Color32::TRANSPARENT
                    && circle.stroke.width == 1.5)
                .count(),
            1
        );
        let body = egui::TextStyle::Body.resolve(&context.global_style());
        let label = text_rect(&painted, "unused-input", &body);
        assert!(label.width() > 0.0);
        // The presentation change leaves the real port and native links intact.
        assert_eq!(snapshot.ports.last().unwrap().id, 99);
        assert_eq!(snapshot.links.len(), 2);
    }

    #[test]
    fn feedback_path_stays_outside_the_intervening_blocks() {
        let mut snapshot = group_snapshot();
        snapshot.ports.push(PortSnapshot {
            id: 6,
            object_serial: Some(106),
            node_id: 13,
            name: "feedback".into(),
            direction: PortDirection::Output,
        });
        snapshot.ports.push(PortSnapshot {
            id: 7,
            object_serial: Some(107),
            node_id: 10,
            name: "return".into(),
            direction: PortDirection::Input,
        });
        snapshot.links.push(LinkSnapshot {
            id: 3,
            object_serial: Some(103),
            output_node_id: 13,
            output_port_id: 6,
            input_node_id: 10,
            input_port_id: 7,
            state: "active".into(),
        });
        let context = egui::Context::default();
        let _ = context.run_test_ui(Default::default(), |ui| {
            let geometry = layout(&snapshot, &blocks(&snapshot), &Typography::new(ui), true)
                .expect("ELK layout");
            let path = &geometry.links[&3];
            assert!(path.len() > 6, "feedback bends are rounded");
            assert_eq!(path[0], geometry.port_positions[&6]);
            assert_eq!(*path.last().unwrap(), geometry.port_positions[&7]);
            assert!(path.iter().all(|point| point.x >= 0.0
                && point.y >= 0.0
                && point.x <= geometry.size.x
                && point.y <= geometry.size.y));
            super::layout::tests::assert_geometry(&geometry);
        });
    }
}
