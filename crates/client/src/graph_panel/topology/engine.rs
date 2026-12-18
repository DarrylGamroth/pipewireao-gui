//! ELK Layered owns placement and conservative spline routing.

use std::collections::{BTreeMap, BTreeSet};

use egui::{Pos2, Rect};
use serde_json::{Value, json};

use super::layout::{Layout, NodeLayout, Request};
use super::{CANVAS_PADDING, COLUMN_GAP, ROW_GAP};

pub(super) fn graph(
    nodes: &BTreeMap<u64, NodeLayout>,
    positions: &BTreeMap<u64, Pos2>,
    links: &BTreeMap<u64, (u64, u64)>,
) -> String {
    // Self-loop splines use a separate ELK router. Its default spacing (10)
    // cuts across corners of larger fixed-port blocks, so scale the documented
    // nodeSelfLoop option with their measured size, retaining normal row spacing.
    // https://eclipse.dev/elk/reference/options/org-eclipse-elk-spacing-nodeSelfLoop.html
    let self_loop_spacing = nodes
        .values()
        .filter(|node| {
            links.values().any(|(output, input)| {
                node.output_ports.contains(output) && node.input_ports.contains(input)
            })
        })
        .map(|node| node.rect.width().max(node.rect.height()) / 8.0)
        .fold(ROW_GAP, f32::max);
    let children = nodes
        .iter()
        .map(|(&id, node)| {
            let ports = node
                .input_ports
                .iter()
                .map(|&id| (id, "WEST"))
                .chain(node.output_ports.iter().map(|&id| (id, "EAST")))
                .collect::<BTreeMap<_, _>>()
                .into_iter()
                .map(|(id, side)| {
                    let position = positions[&id];
                    json!({"id": format!("p{id}"), "x": position.x, "y": position.y,
                    "width": 0, "height": 0, "layoutOptions": {"elk.port.side": side}})
                })
                .collect::<Vec<_>>();
            json!({"id": format!("n{id}"), "width": node.rect.width(), "height": node.rect.height(),
            "layoutOptions": {"elk.portConstraints": "FIXED_POS"}, "ports": ports})
        })
        .collect::<Vec<_>>();
    let edges = links.iter().map(|(&id, &(output, input))| json!({
        "id": format!("e{id}"), "sources": [format!("p{output}")], "targets": [format!("p{input}")]
    })).collect::<Vec<_>>();
    json!({
        "id": "root",
        "layoutOptions": layered(json!({
            "elk.padding": format!("[top={CANVAS_PADDING},left={CANVAS_PADDING},bottom={CANVAS_PADDING},right={CANVAS_PADDING}]"),
            "elk.spacing.nodeNode": ROW_GAP,
            "elk.spacing.nodeSelfLoop": self_loop_spacing,
            "elk.layered.spacing.nodeNodeBetweenLayers": COLUMN_GAP,
            "elk.spacing.edgeNode": 16,
            "elk.layered.spacing.edgeNodeBetweenLayers": 16,
        })),
        "children": children, "edges": edges,
    }).to_string()
}

pub(super) fn layered(mut options: Value) -> Value {
    let defaults = json!({
            "elk.algorithm": "layered", "elk.direction": "RIGHT", "elk.edgeRouting": "SPLINES",
            "elk.layered.edgeRouting.splines.mode": "CONSERVATIVE",
            "elk.randomSeed": 1,
    });
    options
        .as_object_mut()
        .expect("ELK layout options")
        .extend(defaults.as_object().unwrap().clone());
    options
}

pub(super) fn layout(request: &Request) -> Result<Layout, String> {
    if request.nodes.is_empty() {
        return Ok(Layout {
            nodes: BTreeMap::new(),
            port_positions: BTreeMap::new(),
            links: BTreeMap::new(),
            size: egui::Vec2::splat(CANVAS_PADDING * 2.0),
        });
    }
    decode(request, &layout_json(&request.graph)?)
}

pub(super) fn layout_json(graph: &str) -> Result<Value, String> {
    let output = elk_layout::layout_json(graph, "{}")
        .map_err(|error| format!("ELK layout failed: {error}"))?;
    serde_json::from_str(&output).map_err(|error| format!("ELK returned invalid JSON: {error}"))
}

fn decode(request: &Request, output: &Value) -> Result<Layout, String> {
    let mut nodes = BTreeMap::new();
    let mut port_positions = BTreeMap::new();
    for child in array(output, "children")? {
        let id = identifier(child, 'n')?;
        let measured = request
            .nodes
            .get(&id)
            .ok_or_else(|| format!("ELK returned unknown node {id}"))?;
        let mut node = measured.clone();
        let origin = point(child)?;
        if (number(child, "width")? - measured.rect.width()).abs() > 0.05
            || (number(child, "height")? - measured.rect.height()).abs() > 0.05
        {
            return Err(format!("ELK changed the measured size of node {id}"));
        }
        node.rect = measured.rect.translate(origin.to_vec2());
        if let Some(ports) = child.get("ports") {
            for port in ports.as_array().ok_or("ELK ports must be an array")? {
                let port_id = identifier(port, 'p')?;
                if !node.input_ports.contains(&port_id) && !node.output_ports.contains(&port_id) {
                    return Err(format!("ELK returned unknown port {port_id} on node {id}"));
                }
                let local = point(port)?;
                if local.distance(request.port_positions[&port_id]) > 0.05 {
                    return Err(format!("ELK moved fixed port {port_id}"));
                }
                if port_positions
                    .insert(port_id, origin + local.to_vec2())
                    .is_some()
                {
                    return Err(format!("ELK repeated port {port_id}"));
                }
            }
        }
        if nodes.insert(id, node).is_some() {
            return Err(format!("ELK repeated node {id}"));
        }
    }
    if nodes.len() != request.nodes.len() || port_positions.len() != request.port_positions.len() {
        return Err("ELK omitted observed nodes or fixed ports".into());
    }
    let mut links = BTreeMap::new();
    for edge in array(output, "edges")? {
        let id = identifier(edge, 'e')?;
        let &(source, target) = request
            .links
            .get(&id)
            .ok_or_else(|| format!("ELK returned unknown link {id}"))?;
        if edge.get("sources") != Some(&json!([format!("p{source}")]))
            || edge.get("targets") != Some(&json!([format!("p{target}")]))
            || edge.get("container").and_then(Value::as_str) != Some("root")
        {
            return Err(format!(
                "ELK changed the real endpoints or coordinate container of link {id}"
            ));
        }
        let sections = array(edge, "sections")?;
        if sections.len() != 1 {
            return Err(format!(
                "ELK link {id} must have one section for its two real endpoints"
            ));
        }
        let section = &sections[0];
        let mut points = spline(section).map_err(|error| format!("ELK link {id}: {error}"))?;
        let (output, input) = (port_positions[&source], port_positions[&target]);
        if points[0].distance(output) > 0.1
            || points.last().expect("spline endpoint").distance(input) > 0.1
        {
            return Err(format!(
                "ELK link {id} does not terminate at its real ports"
            ));
        }
        // Normalize only f64-to-f32 addition roundoff at the same fixed endpoint.
        points[0] = output;
        *points.last_mut().expect("spline endpoint") = input;
        if links.insert(id, points).is_some() {
            return Err(format!("ELK repeated link {id}"));
        }
    }
    if links.keys().copied().collect::<BTreeSet<_>>() != request.links.keys().copied().collect() {
        return Err("ELK omitted observed links".into());
    }
    let size = egui::vec2(number(output, "width")?, number(output, "height")?);
    let canvas = Rect::from_min_size(Pos2::ZERO, size);
    if size.x <= 0.0
        || size.y <= 0.0
        || nodes.values().any(|node| !canvas.contains_rect(node.rect))
        || port_positions
            .values()
            .any(|&point| !canvas.contains(point))
        || links
            .values()
            .flatten()
            .any(|&point| !canvas.contains(point))
    {
        return Err("ELK geometry exceeds its canvas bounds".into());
    }
    Ok(Layout {
        nodes,
        port_positions,
        links,
        size,
    })
}

pub(super) fn identifier(value: &Value, prefix: char) -> Result<u64, String> {
    let name = value
        .get("id")
        .and_then(Value::as_str)
        .ok_or("ELK object has no string ID")?;
    name.strip_prefix(prefix)
        .and_then(|id| id.parse().ok())
        .ok_or_else(|| format!("Invalid ELK object ID {name}"))
}

pub(super) fn number(value: &Value, name: &str) -> Result<f32, String> {
    let number = value
        .get(name)
        .and_then(Value::as_f64)
        .ok_or_else(|| format!("ELK omitted coordinate {name}"))? as f32;
    if number.is_finite() {
        Ok(number)
    } else {
        Err(format!("ELK returned non-finite coordinate {name}"))
    }
}

pub(super) fn spline(section: &Value) -> Result<Vec<Pos2>, String> {
    let mut controls = vec![point(
        section
            .get("startPoint")
            .ok_or("ELK section has no start point")?,
    )?];
    if let Some(bends) = section.get("bendPoints") {
        for bend in bends.as_array().ok_or("ELK bend points must be an array")? {
            controls.push(point(bend)?);
        }
    }
    controls.push(point(
        section
            .get("endPoint")
            .ok_or("ELK section has no end point")?,
    )?);
    super::routing::flatten_spline(&controls)
}

pub(super) fn point(value: &Value) -> Result<Pos2, String> {
    Ok(egui::pos2(number(value, "x")?, number(value, "y")?))
}

pub(super) fn array<'a>(value: &'a Value, name: &str) -> Result<&'a Vec<Value>, String> {
    value
        .get(name)
        .and_then(Value::as_array)
        .ok_or_else(|| format!("ELK omitted {name} array"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::{
        ClientSnapshot, ConnectionGeneration, LinkSnapshot, NodeIdentity, NodeSnapshot,
        PortDirection, PortSnapshot,
    };
    use crate::graph_panel::blocks::blocks;
    use crate::test_ui::HeadlessContext as _;

    fn request(ui: &egui::Ui) -> Request {
        let nodes = (1..=3)
            .map(|id| NodeSnapshot {
                identity: Some(NodeIdentity::new(ConnectionGeneration(1), id)),
                name: format!("observed-{id}"),
                ..Default::default()
            })
            .collect();
        let ports = (1..=3)
            .flat_map(|id| {
                [
                    PortSnapshot {
                        id: id * 10,
                        node_id: id,
                        name: "in".into(),
                        direction: PortDirection::Input,
                        object_serial: None,
                    },
                    PortSnapshot {
                        id: id * 10 + 1,
                        node_id: id,
                        name: "out".into(),
                        direction: PortDirection::Output,
                        object_serial: None,
                    },
                ]
            })
            .collect();
        let links = [(1, 2), (2, 3), (3, 1), (1, 3), (1, 1)]
            .into_iter()
            .enumerate()
            .map(|(index, (source, target))| LinkSnapshot {
                id: 100 + index as u64,
                object_serial: None,
                output_node_id: source,
                output_port_id: source * 10 + 1,
                input_node_id: target,
                input_port_id: target * 10,
                state: "active".into(),
            })
            .collect();
        let snapshot = ClientSnapshot {
            nodes,
            ports,
            links,
            ..Default::default()
        };
        super::super::layout::measure(
            &snapshot,
            &blocks(&snapshot),
            &super::super::Typography::new(ui),
            true,
        )
    }

    #[test]
    fn actual_engine_sections_are_flattened_as_chained_cubic_beziers() {
        let context = egui::Context::default();
        let _ = context.run_test_ui(Default::default(), |ui| {
            let request = request(ui);
            let input: Value = serde_json::from_str(&request.graph).unwrap();
            assert_eq!(input["layoutOptions"]["elk.edgeRouting"], "SPLINES");
            assert_eq!(
                input["layoutOptions"]["elk.layered.edgeRouting.splines.mode"],
                "CONSERVATIVE"
            );
            let output = elk_layout::layout_json(&request.graph, "{}").unwrap();
            let output: Value = serde_json::from_str(&output).unwrap();
            let geometry = decode(&request, &output).unwrap();
            super::super::layout::tests::assert_geometry(&geometry);
            let mut curved = false;
            let mut piecewise = false;
            for edge in array(&output, "edges").unwrap() {
                let section = &edge["sections"][0];
                let mut controls = vec![point(&section["startPoint"]).unwrap()];
                if let Some(bends) = section["bendPoints"].as_array() {
                    controls.extend(bends.iter().map(|point_value| point(point_value).unwrap()));
                }
                controls.push(point(&section["endPoint"]).unwrap());
                assert!(
                    (controls.len() - 1).is_multiple_of(3),
                    "ELK exports 3n+1 cubic controls"
                );
                piecewise |= controls.len() > 4;
                let flattened = super::super::routing::flatten_spline(&controls).unwrap();
                let id = identifier(edge, 'e').unwrap();
                let actual = &geometry.links[&id];
                assert_eq!(flattened.len(), actual.len());
                for (&from_controls, &painted) in flattened.iter().zip(actual) {
                    assert!(from_controls.distance(painted) < 0.05);
                }
                curved |= controls
                    .iter()
                    .any(|&control| super::super::routing::path_distance(control, actual) > 0.25);
            }
            assert!(piecewise, "fixture exercises multiple cubic segments");
            assert!(
                curved,
                "ELK controls must not be interpreted as polyline waypoints"
            );
        });
    }

    #[test]
    fn invalid_engine_geometry_is_reported_without_a_fallback_route() {
        let context = egui::Context::default();
        let _ = context.run_test_ui(Default::default(), |ui| {
            let request = request(ui);
            let output = elk_layout::layout_json(&request.graph, "{}").unwrap();
            let output: Value = serde_json::from_str(&output).unwrap();
            let mut omitted = output.clone();
            omitted["edges"].as_array_mut().unwrap().pop();
            assert!(
                decode(&request, &omitted)
                    .unwrap_err()
                    .contains("omitted observed links")
            );
            let mut moved = output.clone();
            moved["children"][0]["ports"][0]["x"] = json!(12345);
            assert!(
                decode(&request, &moved)
                    .unwrap_err()
                    .contains("moved fixed port")
            );
            let mut invalid_canvas = output.clone();
            invalid_canvas["width"] = json!(-1);
            assert!(
                decode(&request, &invalid_canvas)
                    .unwrap_err()
                    .contains("canvas bounds")
            );
            let mut changed_endpoint = output.clone();
            changed_endpoint["edges"][0]["sources"] = json!(["p99999"]);
            assert!(
                decode(&request, &changed_endpoint)
                    .unwrap_err()
                    .contains("real endpoints")
            );
            let mut malformed = output;
            malformed["edges"][0]["sections"][0]["bendPoints"] = json!([{"x": 0, "y": 0}]);
            assert!(
                decode(&request, &malformed)
                    .unwrap_err()
                    .contains("invalid cubic spline control count")
            );
        });
    }
}
