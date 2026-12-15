//! Graph-selected ndarray viewers reuse the normal view/workspace lifecycle.

use std::collections::HashSet;

use pipewireao_gui::{
    client::{AdapterEvent, PortObservation},
    operator_view::{NdArrayView, OperatorViewSpec, SourceBinding},
    view_panel::ViewPanel,
};

use super::{PipeWireAoApp, workspace::PanelTab};

const MAX_PORT_INSPECTORS: usize = 64;

pub(super) fn changes_port_topology(event: &AdapterEvent) -> bool {
    matches!(
        event,
        AdapterEvent::Graph { .. } | AdapterEvent::Disconnected { .. }
    )
}

impl PipeWireAoApp {
    pub(super) fn retire_stale_port_inspectors(&mut self) {
        let snapshot = self.client_model.snapshot();
        let stale = self
            .views
            .iter()
            .filter(|view| {
                view.port_observation()
                    .is_some_and(|port| !port.is_current(snapshot))
            })
            .map(|view| view.id().to_owned())
            .collect();
        self.remove_port_inspectors(stale);
    }

    fn remove_port_inspectors(&mut self, ids: HashSet<String>) {
        if ids.is_empty() {
            return;
        }
        let mut intents = Vec::new();
        self.views.retain_mut(|view| {
            if ids.contains(view.id()) {
                view.hide(&mut intents);
                false
            } else {
                true
            }
        });
        if let Some(tiles) = &mut self.tiles_workspace {
            tiles.remove_panels(&ids.into_iter().map(PanelTab::View).collect());
        }
        self.navigation.reconcile(&self.navigation_groups());
        self.graph_panel.set_port_inspector_notice(None);
        let requests = intents
            .into_iter()
            .flat_map(|intent| self.client_model.reduce_intent(intent))
            .collect();
        if self.adapter.is_some() {
            self.submit_requests(requests);
        }
    }

    pub(super) fn open_port_observation(
        &mut self,
        port: PortObservation,
        colormaps: std::sync::Arc<pipewireao_gui::operator_view::ColormapCatalog>,
    ) {
        if self.panel_preview || !port.is_current(self.client_model.snapshot()) {
            return;
        }
        self.retire_stale_port_inspectors();
        self.graph_panel.set_port_inspector_notice(None);
        if let Some(view) = self
            .views
            .iter()
            .find(|view| view.port_observation() == Some(&port))
        {
            let tab = PanelTab::View(view.id().to_owned());
            self.reveal_panel(tab);
            return;
        }
        let inspectors = self
            .views
            .iter()
            .filter(|view| view.port_observation().is_some());
        if inspectors.clone().count() >= MAX_PORT_INSPECTORS {
            let hidden = self.tiles_workspace.as_ref().and_then(|tiles| {
                inspectors
                    .clone()
                    .find(|view| !tiles.visible(&PanelTab::View(view.id().into())))
            });
            let Some(hidden) = hidden else {
                self.graph_panel.set_port_inspector_notice(Some(
                    "Graph-port inspector limit reached. Hide an inspector to open another.",
                ));
                return;
            };
            self.remove_port_inspectors(HashSet::from([hidden.id().to_owned()]));
        }
        let snapshot = self.client_model.snapshot();
        let Some(source) = snapshot
            .nodes
            .iter()
            .find(|node| node.identity == Some(port.source))
        else {
            return;
        };
        let prefix = format!(
            "graph-port-{}-{}-{}-{}-{}",
            port.source.connection_generation.0,
            port.source.object_id,
            port.source.object_serial.expect("admitted source serial"),
            port.output.id,
            port.output.object_serial.expect("admitted port serial")
        );
        let mut id = prefix.clone();
        let mut suffix = 0;
        while self.views.iter().any(|view| view.id() == id) {
            suffix += 1;
            id = format!("{prefix}-{suffix}");
        }
        let mut view = ViewPanel::new(OperatorViewSpec::NdArray(NdArrayView {
            detector_max_adu: None,
            plane_name: None,
            expected_schema: None,
            id: id.clone(),
            title: format!("{} · {}", source.name, port.output.name),
            group: None,
            overlay: None,
            source: SourceBinding {
                optical_classification: None,
                trigger_state: None,
                node_name: source.name.clone(),
                media_name: source.media_name.clone(),
            },
            egui: None,
            ratatui: None,
        }));
        view.set_colormaps(colormaps);
        if !view.set_port_observation(port, snapshot) {
            return;
        }
        self.views.push(view);
        let tab = PanelTab::View(id);
        if let Some(tiles) = &mut self.tiles_workspace {
            tiles.register(tab.clone());
        }
        self.reveal_panel(tab);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pipewireao_gui::client::{
        AdapterEvent, ConnectionGeneration, ConnectionStatus, GraphSnapshot, NodeIdentity,
        NodeSnapshot, PortDirection, PortSnapshot,
    };

    fn update_ports(
        app: &mut PipeWireAoApp,
        generation: u64,
        revision: u64,
        queues: std::ops::RangeInclusive<u64>,
    ) {
        let generation = ConnectionGeneration(generation);
        let properties = std::sync::Arc::new(std::collections::BTreeMap::from([
            ("queue.storage".into(), "copy".into()),
            ("queue.overflow".into(), "drop-oldest".into()),
            ("queue.max-buffers".into(), "1".into()),
        ]));
        let (nodes, ports) = queues
            .map(|id| {
                (
                    NodeSnapshot {
                        identity: Some(node(generation.0, id)),
                        name: format!("queue-{id}"),
                        media_name: "pixels".into(),
                        media_class: "Data/Source".into(),
                        device_api: "pipewireao.queue".into(),
                        queue_id: format!("queue-{id}"),
                        info_properties: properties.clone(),
                        ..NodeSnapshot::default()
                    },
                    PortSnapshot {
                        id: 100 + id,
                        object_serial: Some(2000 + id),
                        node_id: id,
                        name: "output".into(),
                        direction: PortDirection::Output,
                    },
                )
            })
            .unzip();
        app.client_model.reduce_event(AdapterEvent::Graph {
            generation,
            revision,
            snapshot: GraphSnapshot {
                connection_status: ConnectionStatus::Connected,
                nodes,
                ports,
                ..GraphSnapshot::default()
            },
        });
        app.retire_stale_port_inspectors();
    }

    fn node(generation: u64, id: u64) -> NodeIdentity {
        NodeIdentity::with_object_serial(ConnectionGeneration(generation), id, Some(1000 + id))
    }

    fn port(app: &PipeWireAoApp, generation: u64, id: u64) -> PortObservation {
        PortObservation::resolve(app.client_model.snapshot(), node(generation, id), 100 + id)
            .unwrap()
    }

    fn open(app: &mut PipeWireAoApp, generation: u64, id: u64) {
        app.open_port_observation(
            port(app, generation, id),
            app.view_document.colormaps().clone(),
        );
    }

    fn inspector(app: &PipeWireAoApp, generation: u64, id: u64) -> PanelTab {
        let view = app
            .views
            .iter()
            .find(|view| {
                view.port_observation()
                    .is_some_and(|proof| proof.node == node(generation, id))
            })
            .unwrap();
        PanelTab::View(view.id().into())
    }

    #[test]
    fn port_observation_registers_and_reuses_the_normal_view() {
        let mut app = PipeWireAoApp::new(super::super::tests::example_config(), None, false);
        update_ports(&mut app, 1, 1, 10..=10);
        let port = port(&app, 1, 10);
        let count = app.views.len();
        app.open_port_observation(port.clone(), app.view_document.colormaps().clone());
        assert_eq!(app.views.len(), count + 1);
        let view = app.views.last().unwrap();
        assert_eq!(view.kind(), "ndarray");
        assert_eq!(view.port_observation(), Some(&port));
        let tab = PanelTab::View(view.id().into());
        assert!(app.tiles_workspace.as_ref().unwrap().visible(&tab));
        assert_eq!(app.active_settings_target(), Some(tab.clone()));
        app.set_panel_visibility(tab.clone(), false);
        app.open_port_observation(port, app.view_document.colormaps().clone());
        assert_eq!(app.views.len(), count + 1);
        assert!(app.tiles_workspace.as_ref().unwrap().visible(&tab));
    }

    #[test]
    fn stale_inspectors_release_their_panel_and_observation_before_the_limit() {
        use pipewireao_gui::client::{ClientIntent, ObservationId, ViewBinding};

        let mut app = PipeWireAoApp::new(super::super::tests::example_config(), None, false);
        let configured = app.views.len();
        update_ports(&mut app, 1, 1, 1..=65);
        for id in 1..=64 {
            open(&mut app, 1, id);
        }
        let first = inspector(&app, 1, 1);
        let keep = inspector(&app, 1, 2);
        app.tiles_workspace.as_mut().unwrap().detach(&keep);
        open(&mut app, 1, 65);
        assert_eq!(app.views.len(), configured + 64);

        app.set_panel_visibility(first.clone(), false);
        open(&mut app, 1, 1);
        assert_eq!(app.active_settings_target(), Some(first.clone()));
        let PanelTab::View(id) = &first else {
            unreachable!()
        };
        let observation = ObservationId::new(id, ViewBinding::Source);
        let proof = port(&app, 1, 1);
        app.client_model
            .reduce_intent(ClientIntent::RequestPortObservation {
                observation,
                port: Box::new(proof),
            });
        assert_eq!(app.client_model.snapshot().observations.len(), 1);

        update_ports(&mut app, 1, 2, 2..=65);
        assert!(app.client_model.snapshot().observations.is_empty());
        let tiles = app.tiles_workspace.as_ref().unwrap();
        let layout = serde_json::to_string(&tiles.capture()).unwrap();
        assert!(!layout.contains(id));
        assert!(tiles.displayed(&keep));
        open(&mut app, 1, 65);
        assert_eq!(app.views.len(), configured + 64);

        app.disconnect();
        assert_eq!(app.views.len(), configured);
        assert!(
            !serde_json::to_string(&app.tiles_workspace.as_ref().unwrap().capture())
                .unwrap()
                .contains("graph-port-")
        );
        update_ports(&mut app, 2, 1, 1..=1);
        open(&mut app, 2, 1);
        assert_ne!(inspector(&app, 2, 1), first);
        assert_eq!(app.views.len(), configured + 1);
    }

    #[test]
    fn opening_at_the_limit_reclaims_a_hidden_inspector() {
        let mut app = PipeWireAoApp::new(super::super::tests::example_config(), None, false);
        let configured = app.views.len();
        update_ports(&mut app, 1, 1, 1..=65);
        for id in 1..=64 {
            open(&mut app, 1, id);
        }
        let hidden = inspector(&app, 1, 1);
        app.set_panel_visibility(hidden.clone(), false);
        open(&mut app, 1, 65);
        assert_eq!(app.views.len(), configured + 64);
        assert_eq!(app.active_settings_target(), Some(inspector(&app, 1, 65)));
        let PanelTab::View(id) = hidden else {
            unreachable!()
        };
        assert!(app.views.iter().all(|view| view.id() != id));
    }
}
