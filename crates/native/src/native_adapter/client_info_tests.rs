use super::*;

#[test]
fn client_info_graph_projection_preserves_metadata_and_removes_disappeared_clients() {
    let mut adapter = NativeAdapter {
        worker: PipeWireWorker::for_test(),
        last_graph: None,
        last_video_revision: BTreeMap::new(),
        last_ndarray_revision: BTreeMap::new(),
        last_selected_revision: BTreeMap::new(),
        last_group_revision: BTreeMap::new(),
        property_error_revisions: BTreeMap::new(),
        disconnected_emitted: false,
        profile: None,
    };
    let properties = Arc::new(BTreeMap::from([
        ("application.name".into(), "Published application".into()),
        ("custom.client.property".into(), "retained verbatim".into()),
    ]));
    let mut graph = pipewire_worker::GraphSnapshot {
        generation: 7,
        revision: 1,
        connection_status: pipewire_worker::ConnectionStatus::Connected,
        clients: vec![pipewire_worker::ClientInfoSnapshot {
            id: 12,
            object_serial: Some(301),
            info_properties: Arc::clone(&properties),
        }],
        links: vec![pipewire_worker::LinkSnapshot {
            id: 14,
            object_serial: Some(405),
            output_node_id: 20,
            output_port_id: 21,
            input_node_id: 30,
            input_port_id: 31,
            state: "active".into(),
        }],
        ..Default::default()
    };
    let mut model = pipewireao_gui::client::ClientModel::default();
    model.reduce_event(adapter.graph_event(&graph).unwrap());
    assert_eq!(model.snapshot().clients.len(), 1);
    assert_eq!(model.snapshot().links[0].object_serial, Some(405));
    let client = &model.snapshot().clients[0];
    assert_eq!(client.id, 12);
    assert_eq!(client.object_serial, Some(301));
    assert!(Arc::ptr_eq(&client.info_properties, &properties));
    assert!(adapter.graph_event(&graph).is_none());
    graph.revision += 1;
    graph.clients.clear();
    model.reduce_event(adapter.graph_event(&graph).unwrap());
    assert!(model.snapshot().clients.is_empty());
}
