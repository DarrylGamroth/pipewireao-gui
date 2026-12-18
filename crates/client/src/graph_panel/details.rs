//! Read-only details for the selected physical PipeWire port or link.

use super::{node_label, selection::Selection};
use crate::settings_search::Section;
use crate::{
    client::{ClientSnapshot, PortDirection},
    view_panel::layout::{settings_value, show_settings_grid},
};

fn row(ui: &mut egui::Ui, label: &str, value: impl ToString) {
    settings_value(ui, label);
    settings_value(ui, &value.to_string());
    ui.end_row();
}

fn serial(value: Option<u64>) -> String {
    value.map_or_else(|| "—".into(), |value| value.to_string())
}

fn object_link(ui: &mut egui::Ui, text: &str) -> egui::Response {
    ui.scope(|ui| {
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
        ui.link(text)
    })
    .inner
    .on_hover_text(text)
}

pub(super) fn show(
    ui: &mut egui::Ui,
    snapshot: &ClientSnapshot,
    selection: &mut Option<Selection>,
) {
    match *selection {
        Some(Selection::Port(selected)) => {
            let Some(port) = snapshot.ports.iter().find(|port| port.id == selected.id) else {
                return;
            };
            Section::new("Port details")
                .keywords("Port format Node Port ID Name Object serial Connection generation Direction Connected links")
                .default_open(true)
                .show(ui, |ui| {
                    show_settings_grid(ui, "graph-selected-port", |ui| {
                        row(ui, "Port ID", port.id);
                        row(ui, "Object serial", serial(port.object_serial));
                        row(
                            ui,
                            "Connection generation",
                            selected.node.connection_generation.0,
                        );
                        row(ui, "Name", &port.name);
                        row(
                            ui,
                            "Direction",
                            if port.direction == PortDirection::Input {
                                "input"
                            } else {
                                "output"
                            },
                        );
                        ui.label("Node");
                        if object_link(ui, &node_label(snapshot, port.node_id)).clicked() {
                            *selection = Some(Selection::Node(selected.node));
                        }
                        ui.end_row();
                        row(ui, "Node ID", port.node_id);
                    });
                    ui.strong("Connected links");
                    let links: Vec<_> = snapshot
                        .links
                        .iter()
                        .filter(|link| {
                            link.input_port_id == port.id || link.output_port_id == port.id
                        })
                        .collect();
                    if links.is_empty() {
                        ui.weak("No PipeWire links. Parameter data may be bound by the owner.");
                    }
                    for link in links {
                        if object_link(
                            ui,
                            &format!(
                                "{} · {} to {} · {}",
                                link.id,
                                node_label(snapshot, link.output_node_id),
                                node_label(snapshot, link.input_node_id),
                                link.state
                            ),
                        )
                        .clicked()
                        {
                            *selection = Selection::link(snapshot, link.id);
                        }
                    }
                });
        }
        Some(Selection::Link(selected)) => {
            let Some(link) = snapshot.links.iter().find(|link| link.id == selected.id) else {
                return;
            };
            Section::new("Link details")
                .keywords(
                    "Output Input Link ID State Object serial Connection generation Node Port",
                )
                .default_open(true)
                .show(ui, |ui| {
                    show_settings_grid(ui, "graph-selected-link", |ui| {
                        row(ui, "Link ID", link.id);
                        row(ui, "Object serial", serial(link.object_serial));
                        row(ui, "Connection generation", selected.generation.0);
                        row(ui, "State", &link.state);
                        for (label, port) in
                            [("Output", selected.output), ("Input", selected.input)]
                        {
                            ui.label(format!("{label} node"));
                            let node_name = node_label(snapshot, port.node.object_id);
                            if object_link(ui, &node_name).clicked() {
                                *selection = Some(Selection::Node(port.node));
                            }
                            ui.end_row();
                            ui.label(format!("{label} port"));
                            let name = snapshot
                                .ports
                                .iter()
                                .find(|current| current.id == port.id)
                                .map_or("—", |current| current.name.as_str());
                            if object_link(ui, &format!("{name} ({})", port.id)).clicked() {
                                *selection = Selection::port(snapshot, port.id);
                            }
                            ui.end_row();
                        }
                    });
                });
        }
        _ => {}
    }
}

pub(super) fn show_stage(
    ui: &mut egui::Ui,
    node: &crate::client::NodeSnapshot,
    details: &crate::filter_graph::Details,
    index: usize,
    rtc: &crate::rtc::RtcSnapshot,
) {
    let graph = &details.graph;
    let Some(stage) = graph.nodes.get(index) else {
        return;
    };
    let settings = details.settings(node, &stage.name, rtc);
    let prefix = format!("{}:", stage.name);
    let mut inputs = Vec::new();
    let mut outputs = Vec::new();
    for (i, link) in graph.links.iter().enumerate() {
        let delay = if Some(i) == details.delayed_link {
            " · z⁻¹"
        } else {
            ""
        };
        if let Some(port) = link.input.strip_prefix(&prefix) {
            inputs.push((port, format!("{}{delay}", link.output)));
        }
        if let Some(port) = link.output.strip_prefix(&prefix) {
            outputs.push((port, format!("{}{delay}", link.input)));
        }
    }
    for (ports, rows) in [(&graph.inputs, &mut inputs), (&graph.outputs, &mut outputs)] {
        for boundary in ports {
            if let Some(port) = boundary.endpoint.strip_prefix(&prefix) {
                rows.push((port, format!("{} · boundary", boundary.name)));
            }
        }
    }
    let matches = crate::settings_search::matches_any(
        ui,
        [stage.name.as_str(), stage.label.as_str()]
            .into_iter()
            .chain(
                settings
                    .properties
                    .keys()
                    .chain(settings.diagnostics.keys())
                    .chain(settings.configuration.keys())
                    .map(String::as_str),
            )
            .chain(inputs.iter().chain(&outputs).map(|(name, _)| *name)),
    );
    Section::new("Filter stage")
        .keywords("Name Algorithm Parameters Configuration Properties Diagnostics Inputs Outputs")
        .matching_child(matches)
        .id_salt(("filter-stage", node.identity, index))
        .default_open(true)
        .show(ui, |ui| {
            show_settings_grid(ui, "stage-identity", |ui| {
                row(ui, "Name", &stage.name);
                row(ui, "Algorithm", &stage.label);
            });
            if !settings.properties.is_empty() {
                ui.strong("Properties");
                show_settings_grid(ui, "stage-properties", |ui| {
                    for (name, property) in &settings.properties {
                        settings_value(ui, name);
                        let response = settings_value(ui, &property.current);
                        if let Some(startup) = &property.startup {
                            response.on_hover_text(format!("At startup  {startup}"));
                        }
                        ui.end_row();
                    }
                });
            }
            if !settings.configuration.is_empty() {
                ui.strong("Configuration");
                show_settings_grid(ui, "stage-config", |ui| {
                    for (name, value) in &settings.configuration {
                        row(ui, name, value);
                    }
                });
            } else if settings.properties.is_empty() && settings.diagnostics.is_empty() {
                ui.weak("No parameters published for this stage.");
            }
            if !settings.diagnostics.is_empty() {
                Section::new("Diagnostics")
                    .id_salt(("stage-diagnostics", node.identity, index))
                    .matching_child(crate::settings_search::matches_any(
                        ui,
                        settings.diagnostics.keys(),
                    ))
                    .default_open(false)
                    .show(ui, |ui| {
                        show_settings_grid(ui, "stage-diagnostics-grid", |ui| {
                            for (name, value) in &settings.diagnostics {
                                row(ui, name, value);
                            }
                        });
                    });
            }
            for (title, ports) in [("Inputs", inputs), ("Outputs", outputs)] {
                if !ports.is_empty() {
                    ui.strong(title);
                    show_settings_grid(ui, title, |ui| {
                        for (port, peer) in ports {
                            row(ui, port, peer);
                        }
                    });
                }
            }
        });
}
