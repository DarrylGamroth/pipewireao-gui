//! Lay out RTC stages and boundary ports together. Only observed PipeWire
//! sockets become endpoints in the enclosing graph.
use super::{Block, Typography, engine};
use crate::{
    client::{NodeIdentity, PortDirection, PortSnapshot},
    filter_graph::{Graph, GraphExpansion},
    panel_actions::{self, Icon},
};
use egui::{Align2, Pos2, Rect, Stroke, vec2};
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::Arc};

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Flow {
    headers: Vec<(NodeIdentity, String, bool)>,
    pub(super) stages: Vec<Rect>,
    titles: Vec<StageTitle>,
    wires: Vec<Wire>,
    stage_ports: Vec<(Pos2, bool, Option<String>)>,
    pub(super) port_y: BTreeMap<u64, f32>,
    pub(super) width: f32,
    pub(super) bottom: f32,
    pub(super) margins: [f32; 2],
    error: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
struct StageTitle {
    owner: NodeIdentity,
    index: usize,
    name: String,
    label: String,
    open: bool,
    has_ports: bool,
}

#[derive(Clone, Debug, PartialEq)]
struct Wire {
    points: Vec<Pos2>,
    description: String,
    boundary: Option<(String, bool)>,
    internal: bool,
    delayed: bool,
}

#[derive(PartialEq)]
struct Controller {
    delayed_link: Option<usize>,
    owner: NodeIdentity,
    open: std::collections::BTreeSet<usize>,
    graph: Arc<Graph>,
    widths: Vec<f32>,
    pins: Vec<Pin>,
}

#[derive(PartialEq)]
struct Pin {
    input: bool,
    name: String,
    endpoint: String,
    socket: Option<u64>,
}

#[derive(PartialEq)]
struct Request {
    headers: Vec<(NodeIdentity, String, bool)>,
    controllers: Vec<Controller>,
    margins: [f32; 2],
    row: f32,
    header_height: f32,
}

#[derive(Default)]
pub(super) struct Cache(BTreeMap<NodeIdentity, (Request, Arc<Flow>)>);

impl Cache {
    pub(super) fn retain(&mut self, blocks: &[Block<'_>]) {
        self.0
            .retain(|id, _| blocks.iter().any(|b| b.primary().identity == Some(*id)));
    }

    pub(super) fn measure(
        &mut self,
        block: &Block<'_>,
        graphs: &GraphExpansion,
        ty: &Typography,
        visible: [&[&PortSnapshot]; 2],
        mut widths: [f32; 2],
        all: &[PortSnapshot],
    ) -> Arc<Flow> {
        let mut headers = Vec::new();
        let mut controllers = Vec::new();
        let row = ty.port_row_height();
        for node in block.nodes() {
            let Some(info) = graphs.view(node) else {
                continue;
            };
            let id = node.identity.expect("identified graph owner");
            headers.push((id, info.title.clone(), info.expanded));
            if !info.expanded {
                continue;
            }
            let graph = &info.graph;
            let mut pins = Vec::new();
            for (side, boundaries) in [&graph.inputs, &graph.outputs].into_iter().enumerate() {
                let input = side == 0;
                let direction = if input {
                    PortDirection::Input
                } else {
                    PortDirection::Output
                };
                for p in boundaries {
                    let mut matching = all.iter().filter(|port| {
                        port.node_id == id.object_id
                            && port.name == p.name
                            && port.direction == direction
                    });
                    let socket = matching.next().map(|port| port.id);
                    if matching.next().is_some()
                        || socket.is_some_and(|id| !visible[side].iter().any(|p| p.id == id))
                    {
                        continue;
                    }
                    widths[side] = widths[side].max(ty.text_width(&p.name, &ty.body));
                    pins.push(Pin {
                        input,
                        name: p.name.clone(),
                        endpoint: p.endpoint.clone(),
                        socket,
                    });
                }
            }
            controllers.push(Controller {
                delayed_link: info.delayed_link,
                owner: id,
                open: info.open_stages.clone(),
                graph: graph.clone(),
                widths: graph
                    .nodes
                    .iter()
                    .map(|n| ty.text_width(&n.name, &ty.body) + row)
                    .collect(),
                pins,
            });
        }
        let key = block.primary().identity.expect("identified block");
        if headers.is_empty() {
            self.0.remove(&key);
            return Arc::new(Flow {
                bottom: ty.header_height(),
                ..Flow::default()
            });
        }
        let request = Request {
            headers,
            controllers,
            margins: widths.map(|w| w + 16.),
            row,
            header_height: ty.header_height(),
        };
        if let Some((previous, flow)) = self.0.get(&key)
            && previous == &request
        {
            return flow.clone();
        }
        let mut flow = Flow {
            headers: request.headers.clone(),
            bottom: request.header_height,
            margins: request.margins,
            ..Flow::default()
        };
        for controller in &request.controllers {
            if let Err(error) = flow.append(controller, ty) {
                flow = Flow {
                    headers: request.headers.clone(),
                    bottom: request.header_height + row,
                    error: Some(error),
                    ..Flow::default()
                };
                break;
            }
        }
        let flow = Arc::new(flow);
        self.0.insert(key, (request, flow.clone()));
        flow
    }
}

impl Controller {
    fn layout(
        &self,
        ty: &Typography,
        labels: &mut BTreeMap<String, (bool, String)>,
    ) -> Result<Value, String> {
        let row = ty.port_row_height();
        // Use opaque ELK IDs. Operator labels can contain punctuation and
        // the same port name can occur on several stages.
        let indices: BTreeMap<_, _> = self
            .graph
            .nodes
            .iter()
            .enumerate()
            .map(|(i, n)| (n.name.as_str(), i))
            .collect();
        let mut ports = vec![Vec::new(); indices.len()];
        let mut counts = vec![[0usize; 2]; indices.len()];
        let mut widths = vec![[0f32; 2]; indices.len()];
        let mut sockets = BTreeMap::new();
        let mut stages = |endpoint: &str, input: bool| {
            let (name, port) = endpoint.split_once(':').unwrap_or((endpoint, "—"));
            let i = indices[name];
            // A single output can feed both a stage and the graph boundary.
            let key = (i, input, port.to_owned());
            sockets
                .entry(key)
                .or_insert_with(|| {
                    let side = usize::from(input);
                    let id = format!("p{i}_{}", ports[i].len());
                    let y = row * (counts[i][side] as f32 + 2.);
                    counts[i][side] += 1;
                    widths[i][side] = widths[i][side].max(ty.text_width(port, &ty.body));
                    labels.insert(id.clone(), (input, port.to_owned()));
                    ports[i].push(json!({
                        "id":id, "width":0, "height":0, "y":y,
                        "layoutOptions":{"elk.port.side":if input {"WEST"} else {"EAST"}}
                    }));
                    id
                })
                .clone()
        };
        let mut edges = Vec::new();
        for link in &self.graph.links {
            let source = stages(&link.output, false);
            let target = stages(&link.input, true);
            edges.push(
                json!({"id":format!("e{}",edges.len()),"sources":[source],"targets":[target]}),
            );
        }
        let mut boundary = Vec::new();
        for (i, pin) in self.pins.iter().enumerate() {
            let id = format!("b{i}");
            let stage = stages(&pin.endpoint, pin.input);
            boundary.push(json!({"id":id,"width":0,"height":row,"layoutOptions":{"elk.port.side":if pin.input {"WEST"} else {"EAST"}}}));
            let (source, target) = if pin.input { (id, stage) } else { (stage, id) };
            edges.push(
                json!({"id":format!("e{}",edges.len()),"sources":[source],"targets":[target]}),
            );
        }
        let mut children = Vec::new();
        for (i, mut ports) in ports.into_iter().enumerate() {
            let rows = counts[i][0].max(counts[i][1]) as f32;
            let mut width = self.widths[i];
            let mut height = (row * 1.8).max((rows + 1.) * 12.);
            let mut constraint = "FIXED_SIDE";
            if !ports.is_empty() {
                width += row;
            }
            if self.open.contains(&i) {
                constraint = "FIXED_POS";
                width = width.max(widths[i][0] + widths[i][1] + 32.);
                height = (rows + 1.75) * row;
                for port in &mut ports {
                    port["x"] = json!(if port["layoutOptions"]["elk.port.side"] == "WEST" {
                        0.
                    } else {
                        width
                    });
                }
            }
            children.push(json!({
                "id":format!("n{i}"), "width":width, "height":height, "ports":ports,
                "layoutOptions":{"elk.portConstraints":constraint}
            }));
        }
        let mut options = engine::layered(json!({
            "elk.portConstraints":"FIXED_SIDE","elk.spacing.portPort":2,
            "elk.padding":"[top=16,left=24,bottom=16,right=24]",
            "elk.spacing.nodeNode":24,"elk.layered.spacing.nodeNodeBetweenLayers":36,
            "elk.spacing.edgeNode":12
        }));
        if self.delayed_link.is_some() {
            options["elk.layered.cycleBreaking.strategy"] = json!("MODEL_ORDER");
        }
        let graph = json!({"id":"root","layoutOptions":options,"ports":boundary,"children":children,"edges":edges});
        engine::layout_json(&graph.to_string())
    }
}

impl Flow {
    pub(super) fn header_offset(&self, ty: &Typography) -> f32 {
        self.headers.len() as f32 * ty.port_row_height()
    }

    fn append(&mut self, controller: &Controller, ty: &Typography) -> Result<(), String> {
        use engine::{array, identifier, number, point};
        let mut labels = BTreeMap::new();
        let out = controller.layout(ty, &mut labels)?;
        let offset = vec2(self.margins[0], self.bottom);
        let graph = &controller.graph;
        let children = array(&out, "children")?;
        let edges = array(&out, "edges")?;
        if children.len() != graph.nodes.len()
            || edges.len() != controller.pins.len() + graph.links.len()
        {
            return Err("Incomplete stage layout".into());
        }
        let mut sockets = BTreeMap::new();
        for child in children {
            let i = identifier(child, 'n')? as usize;
            let stage = graph.nodes.get(i).ok_or("Unknown stage")?;
            let size = vec2(number(child, "width")?, number(child, "height")?);
            let rect = Rect::from_min_size(point(child)? + offset, size);
            let open = controller.open.contains(&i);
            let ports = child["ports"].as_array().map_or(&[][..], Vec::as_slice);
            for port in ports {
                let id = port["id"].as_str().ok_or("Missing stage port")?;
                let (input, name) = labels.remove(id).ok_or("Unknown stage port")?;
                let mut position = point(port)? + rect.min.to_vec2();
                position.x = if input { rect.left() } else { rect.right() };
                sockets.insert(id, position);
                self.stage_ports
                    .push((position, input, open.then_some(name)));
            }
            self.stages.push(rect);
            self.titles.push(StageTitle {
                owner: controller.owner,
                index: i,
                name: stage.name.clone(),
                label: stage.label.clone(),
                open,
                has_ports: !ports.is_empty(),
            });
        }
        for edge in edges {
            let i = identifier(edge, 'e')? as usize;
            let [section] = array(edge, "sections")?.as_slice() else {
                return Err("Invalid wire route".into());
            };
            let mut points: Vec<_> = engine::spline(section)?
                .into_iter()
                .map(|p| p + offset)
                .collect();
            // Match the outer graph's rounding correction at the real socket.
            let last = points.len() - 1;
            for (key, index) in [("sources", 0), ("targets", last)] {
                if let Some(position) = edge[key][0].as_str().and_then(|id| sockets.get(id)) {
                    if points[index].distance(*position) > 0.1 {
                        return Err("Stage link misses its socket".into());
                    }
                    points[index] = *position;
                }
            }
            let start = points[0];
            let end = points[points.len() - 1];
            let mut boundary = None;
            let description = if let Some(link) = graph.links.get(i) {
                format!("{} → {}", link.output, link.input)
            } else {
                let pin = controller
                    .pins
                    .get(i - graph.links.len())
                    .ok_or("Unknown boundary")?;
                let y = if pin.input { start.y } else { end.y };
                if let Some(id) = pin.socket
                    && !self.port_y.contains_key(&id)
                {
                    self.port_y.insert(id, y);
                } else {
                    boundary = Some((pin.name.clone(), pin.input));
                }
                if pin.input {
                    format!("{} → {}", pin.name, pin.endpoint)
                } else {
                    format!("{} → {}", pin.endpoint, pin.name)
                }
            };
            self.wires.push(Wire {
                points,
                description,
                boundary,
                internal: i < graph.links.len(),
                delayed: controller.delayed_link == Some(i),
            });
        }
        self.width = self
            .width
            .max(number(&out, "width")? + self.margins.iter().sum::<f32>());
        self.bottom += number(&out, "height")?;
        Ok(())
    }

    pub(super) fn show(
        &self,
        ui: &egui::Ui,
        rect: Rect,
        ty: &Typography,
    ) -> Option<(NodeIdentity, Option<usize>)> {
        let mut toggle = None;
        let origin = rect.min.to_vec2();
        let row = ty.port_row_height();
        for (i, (id, title, open)) in self.headers.iter().enumerate() {
            let center = rect.min
                + vec2(
                    ty.padding + (i as f32 + 0.5) * row,
                    ty.padding + ty.title_height * 0.5,
                );
            if disclosure(
                ui,
                ui.scope_id().with(("graph-disclosure", id)),
                center,
                row,
                *open,
                title,
            ) {
                toggle = Some((*id, None));
            }
        }
        if let Some(message) = &self.error {
            ui.painter().text(
                rect.center_top() + vec2(0., ty.header_height()),
                Align2::CENTER_TOP,
                "Stage layout unavailable",
                ty.body.clone(),
                ui.visuals().warn_fg_color,
            );
            ui.interact(
                rect,
                ui.scope_id().with(("flow-error", self.headers[0].0)),
                egui::Sense::hover(),
            )
            .on_hover_text(message);
        }
        if self.stages.is_empty() {
            return toggle;
        }
        let painter = ui.painter().with_clip_rect(rect.shrink(1.));
        let v = ui.visuals();
        let pointer = ui
            .rect_contains_pointer(rect)
            .then(|| ui.input(|i| i.pointer.hover_pos()))
            .flatten();
        for wire in &self.wires {
            let hovered =
                pointer.is_some_and(|p| super::path_distance(p - origin, &wire.points) <= 6.);
            let color = if wire.internal {
                v.hyperlink_color
            } else {
                v.weak_text_color()
            };
            super::paint_link(&painter, &wire.points, origin, color, false, hovered);
            let start = wire.points[0] + origin;
            let end = wire.points[wire.points.len() - 1] + origin;
            if wire.delayed {
                // Put the delay on the return run, away from the port labels.
                let center = wire
                    .points
                    .windows(2)
                    .max_by(|a, b| (a[0].x - a[1].x).total_cmp(&(b[0].x - b[1].x)))
                    .map(|pair| pair[0].lerp(pair[1], 0.5))
                    .unwrap_or(start)
                    + origin;
                let badge = Rect::from_center_size(center, vec2(row * 1.75, row));
                super::paint_node(&painter, badge, v.panel_fill, Stroke::new(1., color));
                painter.text(
                    center - vec2(row * 0.25, 0.),
                    Align2::CENTER_CENTER,
                    "z",
                    ty.body.clone(),
                    v.text_color(),
                );
                painter.text(
                    center + vec2(row * 0.2, -row * 0.16),
                    Align2::CENTER_CENTER,
                    "−1",
                    egui::FontId::proportional(ty.body.size * 0.75),
                    v.text_color(),
                );
                ui.interact(
                    badge,
                    ui.scope_id()
                        .with(("delay", self.headers[0].0, wire.description.as_str())),
                    egui::Sense::hover(),
                )
                .on_hover_text(format!("{} · Previous successful frame", wire.description));
            }
            if let Some((name, input)) = &wire.boundary {
                let (at, anchor) = if *input {
                    (start - vec2(6., 0.), Align2::RIGHT_CENTER)
                } else {
                    (end + vec2(6., 0.), Align2::LEFT_CENTER)
                };
                painter.text(at, anchor, name, ty.body.clone(), v.weak_text_color());
            }
            if hovered && !wire.delayed {
                egui::Tooltip::always_open(
                    ui.ctx().clone(),
                    ui.layer_id(),
                    ui.scope_id().with("wire"),
                    egui::PopupAnchor::Pointer,
                )
                .show(|ui| {
                    ui.label(&wire.description);
                });
            }
        }
        for (stage, title) in self.stages.iter().zip(&self.titles) {
            let bounds = stage.translate(origin);
            let id = ui.scope_id().with(("flow-stage", title.owner, title.index));
            let response = ui.interact(bounds, id, egui::Sense::hover());
            let stroke = if response.hovered() {
                Stroke::new(1.5, v.hyperlink_color)
            } else {
                v.widgets.noninteractive.bg_stroke
            };
            super::paint_node(&painter, bounds, v.widgets.noninteractive.bg_fill, stroke);
            let mut header = bounds;
            if title.open {
                header.max.y = bounds.top() + row * 1.4;
                painter.line_segment(
                    [header.left_bottom(), header.right_bottom()],
                    v.widgets.noninteractive.bg_stroke,
                );
            }
            if title.has_ports {
                let center = header.left_center() + vec2(row * 0.65, 0.);
                if disclosure(
                    ui,
                    id.with("ports"),
                    center,
                    row,
                    title.open,
                    &format!("{} ports", title.name),
                ) {
                    toggle = Some((title.owner, Some(title.index)));
                }
                header.min.x += row;
            }
            painter.text(
                header.center(),
                Align2::CENTER_CENTER,
                &title.name,
                ty.body.clone(),
                v.text_color(),
            );
            response.widget_info(|| {
                egui::WidgetInfo::labeled(
                    egui::Role::Label,
                    true,
                    format!("{} · {}", title.name, title.label),
                )
            });
            response.on_hover_text(&title.label);
        }
        for (point, input, label) in &self.stage_ports {
            let position = *point + origin;
            super::paint_socket(&painter, position, true, v);
            if let Some(label) = label {
                let (x, align) = if *input {
                    (8., Align2::LEFT_CENTER)
                } else {
                    (-8., Align2::RIGHT_CENTER)
                };
                painter.text(
                    position + vec2(x, 0.),
                    align,
                    label,
                    ty.body.clone(),
                    v.text_color(),
                );
            }
        }
        toggle
    }
}

fn disclosure(
    ui: &egui::Ui,
    id: egui::Id,
    center: Pos2,
    row: f32,
    open: bool,
    title: &str,
) -> bool {
    let response = ui.interact(
        Rect::from_center_size(center, egui::Vec2::splat(row)),
        id,
        egui::Sense::click(),
    );
    let (action, icon) = if open {
        ("Collapse", Icon::Restore)
    } else {
        ("Expand", Icon::Maximize)
    };
    let response =
        panel_actions::paint_button(ui, response, icon, &format!("{action} {title}"), true);
    ui.ctx()
        .accesskit_node_builder(response.id, |n| n.set_expanded(open));
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

#[cfg(test)]
mod tests {
    use super::super::layout::measure_with_graphs;
    use super::*;
    use crate::{
        client::PortDirection,
        filter_graph::tests::{SAMPLE, fixture},
        graph_panel::blocks::blocks,
        test_ui::HeadlessContext as _,
    };

    #[test]
    fn visible_sockets_follow_stages_and_hidden_ports_stay_hidden() {
        let (mut snapshot, rtc) = fixture(SAMPLE, "compute");
        let port = |id, direction, name: &str| PortSnapshot {
            id,
            node_id: 2,
            name: name.into(),
            direction,
            object_serial: Some(id + 10),
        };
        snapshot.ports = vec![
            port(1, PortDirection::Input, "extra"),
            port(2, PortDirection::Input, "raw"),
            port(3, PortDirection::Output, "result"),
        ];
        let mut graphs = GraphExpansion::default();
        graphs.sync(&snapshot, &rtc, true);
        graphs.toggle(snapshot.nodes[1].identity.unwrap());
        let _ = egui::Context::default().run_test_ui(Default::default(), |ui| {
            let ty = Typography::new(ui);
            let mut cache = Cache::default();
            let mut request = |visible| {
                measure_with_graphs(
                    &snapshot,
                    &blocks(&snapshot),
                    &ty,
                    visible,
                    &graphs,
                    &mut cache,
                )
            };
            let shown = request(true);
            let node = &shown.nodes[&2];
            let flow = &node.flow;

            let again = request(true);
            assert!(Arc::ptr_eq(flow, &again.nodes[&2].flow));
            let stages = &flow.stages;
            assert!(shown.port_positions[&1].y > flow.bottom);
            assert_eq!(flow.wires.len(), 3);
            assert!(node.label_rect(PortDirection::Input).right() < stages[0].left());
            assert!(node.label_rect(PortDirection::Output).left() > stages[1].right());
            let link = flow.wires.iter().find(|wire| wire.internal).unwrap();
            assert_eq!(link.points[0].x, stages[0].right());
            assert_eq!(link.points.last().unwrap().x, stages[1].left());
            assert_eq!(
                shown.port_positions[&2].y,
                flow.wires
                    .iter()
                    .find(|w| w.description == "raw → a:raw")
                    .unwrap()
                    .points[0]
                    .y
            );
            assert_eq!(link.description, "a:x → b:y");
            assert_eq!(shown.layout().unwrap().port_positions.len(), 3);
            let hidden = request(false);
            assert!(hidden.port_positions.is_empty());
            assert_eq!(hidden.nodes[&2].flow.wires.len(), 1);
        });
    }

    #[test]
    fn retained_pair_uses_the_full_controller_boundary_even_when_ports_are_filtered() {
        let graph = json!({
            "schema_version":1,"graphs":[{"name":"compute","backend":"Julia",
            "nodes":[{"name":"a","label":"closed-loop-correction-f32"},{"name":"b","label":"vdm-feedback-to-controller-f32"}],
            "links":[{"output":"a:x","input":"b:y"}],
            "inputs":[{"name":"raw","endpoint":"a:raw"},{"name":"constraint-feedback","endpoint":"a:constraint-feedback"}],
            "outputs":[{"name":"result","endpoint":"b:out"},{"name":"controller-constraint-feedback","endpoint":"b:controller-constraint-feedback"}]}]
        });
        let (mut snapshot, rtc) = fixture(&graph.to_string(), "compute");
        let port = |id, direction, name: &str| PortSnapshot {
            id,
            node_id: 2,
            name: name.into(),
            direction,
            object_serial: Some(id + 10),
        };
        let mut graphs = GraphExpansion::default();
        let owner = snapshot.nodes[1].identity.unwrap();
        snapshot.ports = vec![port(1, PortDirection::Input, "raw")];
        graphs.sync(&snapshot, &rtc, true);
        assert!(
            graphs
                .view(&snapshot.nodes[1])
                .unwrap()
                .delayed_link
                .is_none()
        );
        snapshot
            .ports
            .push(port(2, PortDirection::Output, "result"));
        snapshot.graph_revision += 1;
        graphs.sync(&snapshot, &rtc, true);
        graphs.toggle(owner);
        let _ = egui::Context::default().run_test_ui(Default::default(), |ui| {
            let ty = Typography::new(ui);
            for all in [true, false] {
                let measured = measure_with_graphs(
                    &snapshot,
                    &blocks(&snapshot),
                    &ty,
                    all,
                    &graphs,
                    &mut Cache::default(),
                );
                let node = &measured.nodes[&2];
                let flow = &node.flow;
                assert_eq!(flow.error, None);
                let back = flow.wires.iter().find(|w| w.delayed).unwrap();
                assert_eq!(back.points[0].x, flow.stages[1].right());
                assert_eq!(back.points.last().unwrap().x, flow.stages[0].left());
                assert!(back.points[0].x > back.points.last().unwrap().x);
                assert_eq!(flow.wires.len(), if all { 4 } else { 2 });
                flow.show(ui, node.rect, &ty);
            }
        });
        snapshot
            .ports
            .push(port(3, PortDirection::Input, "constraint-feedback"));
        snapshot.graph_revision += 1;
        graphs.sync(&snapshot, &rtc, true);
        assert!(
            graphs
                .view(&snapshot.nodes[1])
                .unwrap()
                .delayed_link
                .is_none()
        );
    }

    #[test]
    fn branches_feedback_and_self_links_follow_published_endpoints() {
        let mut json: serde_json::Value = serde_json::from_str(SAMPLE).unwrap();
        let graph = &mut json["graphs"][0];
        graph["backend"] = "FGN".into();
        graph["nodes"]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!({"name":"c","label":"Other"}));
        graph["links"] = serde_json::json!([
            {"output":"a","input":"c"},
            {"output":"c","input":"a"},
            {"output":"b","input":"b"}
        ]);
        let (snapshot, rtc) = fixture(&json.to_string(), "compute");
        let mut graphs = GraphExpansion::default();
        graphs.sync(&snapshot, &rtc, true);
        graphs.toggle(snapshot.nodes[1].identity.unwrap());
        let _ = egui::Context::default().run_test_ui(Default::default(), |ui| {
            let measured = measure_with_graphs(
                &snapshot,
                &blocks(&snapshot),
                &Typography::new(ui),
                true,
                &graphs,
                &mut Cache::default(),
            );
            let node = &measured.nodes[&2];
            let flow = &node.flow;
            let links: Vec<_> = flow.wires.iter().filter(|w| w.internal).collect();
            assert_eq!(links.len(), 3);
            for (wire, (a, b)) in links.iter().zip([(0, 2), (2, 0), (1, 1)]) {
                assert_eq!(wire.points[0].x, flow.stages[a].right());
                assert_eq!(wire.points.last().unwrap().x, flow.stages[b].left());
                assert!(wire.points.iter().all(|p| node.rect.contains(*p)));
            }
        });
    }
}
