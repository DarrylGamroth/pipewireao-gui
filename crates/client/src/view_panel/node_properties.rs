//! Owned scalar observations and optional cold simulator startup settings.

pub(super) mod simulator;

use crate::settings_search::Section;
use crate::{
    client::{
        ClientSnapshot, ConnectionGeneration, ConnectionStatus, NodeIdentity, NodeSnapshot,
        ObservedPropertyValue, PropertyValue,
    },
    operator_view::{NodePropertiesView, NodePropertySpec, SourceBinding},
};

use super::{
    header::PanelDetails,
    layout::{PanelArea, PanelContent, settings_value, show_panel_content, show_settings_grid},
};

const MAX_VALUE_BYTES: usize = 4096;
const SNAPSHOT_PREFIX: &str = "pipewireao.source-snapshot.";

/// Connection-local binding, deliberately never restored from workspace state.
#[derive(Default)]
pub(super) struct NodePropertiesPanel {
    generation: Option<ConnectionGeneration>,
    source: Option<NodeIdentity>,
    invalidated: bool,
    progress: simulator::Progress,
}

impl NodePropertiesPanel {
    pub(super) fn update(&mut self, snapshot: &ClientSnapshot, binding: &SourceBinding) {
        if self.generation != snapshot.connection_generation {
            self.generation = snapshot.connection_generation;
            self.source = None;
            self.invalidated = false;
            self.progress = Default::default();
        }
        if snapshot.connection_status != ConnectionStatus::Connected {
            return;
        }
        let candidate = exact_node(snapshot, binding).and_then(|node| node.identity);
        if let Some(source) = self.source {
            if candidate != Some(source) {
                self.invalidated = true;
            }
        } else if !self.invalidated {
            self.source = candidate;
        }
    }

    pub(super) fn node<'a>(
        &self,
        snapshot: &'a ClientSnapshot,
        binding: &SourceBinding,
    ) -> Option<&'a NodeSnapshot> {
        if self.invalidated || self.generation != snapshot.connection_generation {
            return None;
        }
        let source = self.source?;
        exact_node(snapshot, binding).filter(|node| node.identity == Some(source))
    }

    pub(super) fn show(
        &self,
        ui: &mut egui::Ui,
        snapshot: &ClientSnapshot,
        view: &NodePropertiesView,
        content: PanelContent,
        details: &PanelDetails,
        mut simulator: Option<&mut crate::simulator_settings::SimulatorSettings>,
    ) {
        let node = self.node(snapshot, &view.source);
        show_panel_content(
            ui,
            egui::vec2(640.0, 480.0),
            content,
            ui.scope_id(),
            |area, ui| match area {
                PanelArea::Display if view.is_simulator() => {
                    let summary = self.summary(snapshot, view);
                    if self.progress.rate(web_time::Instant::now()).is_some() {
                        ui.ctx()
                            .request_repaint_after(std::time::Duration::from_secs(1));
                    }
                    egui::ScrollArea::vertical()
                        .id_salt(("simulator", &view.id))
                        .show(ui, |ui| {
                            ui.strong(summary.status);
                            ui.weak(simulator::SimulatorSummary::NOTE);
                            show_settings_grid(ui, "simulator-summary", |ui| {
                                for (title, value) in summary.rows {
                                    ui.label(title);
                                    settings_value(ui, &value);
                                    ui.end_row();
                                }
                            });
                            if !summary.details.is_empty() {
                                ui.collapsing("Source diagnostics", |ui| {
                                    show_settings_grid(ui, "simulator-details", |ui| {
                                        for (title, value) in summary.details {
                                            ui.label(title);
                                            settings_value(ui, &value);
                                            ui.end_row();
                                        }
                                    });
                                });
                            }
                        });
                }
                PanelArea::Display => {
                    show_properties(ui, snapshot, node, &view.properties, "node-properties")
                }
                PanelArea::Settings => {
                    egui::ScrollArea::vertical()
                        .id_salt(("node-properties-settings", &view.id))
                        .show(ui, |ui| {
                            if let Some(settings) = simulator.as_deref_mut() {
                                Section::new("Startup settings")
                                    .keywords("Reload Apply and restart Rebuild Refresh receipt Reconnect to rebuilt session")
                                    .matching_child(settings.matches_settings(ui))
                                    .id_salt(("node-properties-startup-settings", &view.id))
                                    .show(ui, |ui| settings.show(ui));
                            }
                            if !view.settings_properties.is_empty() {
                                Section::new("Configuration")
                                    .matching_child(crate::settings_search::query(ui).is_some_and(
                                        |query| {
                                            !query.is_empty()
                                                && view.settings_properties.iter().any(|property| {
                                                    crate::settings_search::matches(
                                                        query,
                                                        &property.title,
                                                    ) || crate::settings_search::matches(
                                                        query,
                                                        &property.name,
                                                    )
                                                })
                                        },
                                    ))
                                    .id_salt(("node-properties-configuration", &view.id))
                                    .default_open(true)
                                    .show(ui, |ui| {
                                        show_properties(
                                            ui,
                                            snapshot,
                                            node,
                                            &view.settings_properties,
                                            "node-properties-settings",
                                        );
                                    });
                            }
                            Section::new("Metadata")
                                .keywords("Connection generation Node ID Object serial")
                                .id_salt(("node-properties-metadata", &view.id))
                                .show(ui, |ui| {
                                    if let Some(identity) = node.and_then(|node| node.identity) {
                                        show_settings_grid(ui, "node-properties-identity", |ui| {
                                            for (label, value) in [
                                                (
                                                    "Connection generation",
                                                    identity.connection_generation.0.to_string(),
                                                ),
                                                ("Node ID", identity.object_id.to_string()),
                                                (
                                                    "Object serial",
                                                    identity
                                                        .object_serial
                                                        .expect("admitted serial")
                                                        .to_string(),
                                                ),
                                            ] {
                                                ui.label(label);
                                                settings_value(ui, &value);
                                                ui.end_row();
                                            }
                                        });
                                    } else {
                                        ui.weak("Unavailable");
                                    }
                                });
                            details.show(ui);
                        });
                }
            },
        );
    }
}

fn show_properties(
    ui: &mut egui::Ui,
    snapshot: &ClientSnapshot,
    node: Option<&NodeSnapshot>,
    properties: &[NodePropertySpec],
    grid_id: &str,
) {
    if properties.is_empty() {
        return;
    }
    if properties
        .iter()
        .any(|field| field.name.starts_with(SNAPSHOT_PREFIX))
    {
        ui.label("Source snapshot fields are the last acknowledged snapshot, updated by existing source queries. They are not continuous telemetry.");
    }
    show_settings_grid(ui, grid_id, |ui| {
        for field in properties {
            let title = if field.name.starts_with(SNAPSHOT_PREFIX) {
                format!("Last acknowledged snapshot · {}", field.title)
            } else {
                field.title.clone()
            };
            ui.label(title).on_hover_text(&field.name);
            let value = node.and_then(|node| property_value(snapshot, node, &field.name));
            let text = match (&value, &field.units) {
                (Some(value), Some(units)) => {
                    format!("{value} {}", crate::units::compact_units(units))
                }
                (Some(value), None) => value.clone(),
                (None, _) => "Unavailable".into(),
            };
            settings_value(ui, &text);
            ui.end_row();
        }
    });
}

fn exact_node<'a>(
    snapshot: &'a ClientSnapshot,
    binding: &SourceBinding,
) -> Option<&'a NodeSnapshot> {
    if snapshot.connection_status != ConnectionStatus::Connected {
        return None;
    }
    let generation = snapshot.connection_generation?;
    let mut nodes = snapshot
        .nodes
        .iter()
        .filter(|node| node.name == binding.node_name && node.media_name == binding.media_name);
    let node = nodes.next()?;
    if nodes.next().is_some() {
        return None;
    }
    let identity = node.identity?;
    (identity.connection_generation == generation && identity.object_serial.is_some())
        .then_some(node)
}

fn property_value(snapshot: &ClientSnapshot, node: &NodeSnapshot, name: &str) -> Option<String> {
    let info = node.info_properties.get(name);
    let params = node.props_params.as_deref();
    let raw = params.and_then(|params| params.get(name));
    let controls = snapshot
        .controls_for(node.identity?)
        .filter(|controls| Some(controls.source) == node.identity);
    let mut fields = controls
        .into_iter()
        .flat_map(|controls| &controls.properties)
        .filter(|property| property.info.name == name);
    let field = fields.next();
    if let Some(raw) = raw {
        // The same named param advertised by PropInfo is still one observed publisher.
        let matches_raw = |field: &crate::client::PropertySnapshot| matches!(&field.info.key, crate::client::PropertyKey::Name(key) if key == name);
        if info.is_some()
            || field.is_some_and(|field| !matches_raw(field))
            || fields.any(|field| !matches_raw(field))
        {
            return None;
        }
        let ObservedPropertyValue::Value(value) = raw else {
            return None;
        };
        return scalar_text(value);
    }
    if fields.next().is_some() || (info.is_some() && field.is_some()) {
        return None;
    }
    let text = if let Some(value) = info {
        if value.len() > MAX_VALUE_BYTES {
            return None;
        }
        value.clone()
    } else {
        // Numeric SPA keys need their advertised name, but malformed raw params
        // must never fall back to a possibly cached control observation.
        params?;
        let field = field?;
        if !matches!(field.info.key, crate::client::PropertyKey::Id(_)) {
            return None;
        }
        let ObservedPropertyValue::Value(value) = &field.observed else {
            return None;
        };
        return scalar_text(value);
    };
    (!text.chars().any(char::is_control)).then_some(text)
}

fn scalar_text(value: &PropertyValue) -> Option<String> {
    let text = match value {
        PropertyValue::Boolean(value) => value.to_string(),
        PropertyValue::Integer(value) => value.to_string(),
        PropertyValue::Enumeration(value) => value.to_string(),
        PropertyValue::Float(value) if value.is_finite() => value.to_string(),
        PropertyValue::String(value) if value.len() <= MAX_VALUE_BYTES => value.clone(),
        PropertyValue::Float(_) | PropertyValue::String(_) => return None,
    };
    (!text.chars().any(char::is_control)).then_some(text)
}

#[cfg(test)]
mod tests;
