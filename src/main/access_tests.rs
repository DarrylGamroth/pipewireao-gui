use super::*;
use pipewireao_gui::client::{
    AdapterCapabilities, AdapterEvent, AdapterRequest, ClientAdapter, ClientIntent, ClientModel,
    ConnectionGeneration, ConnectionStatus, GraphSnapshot, NodeIdentity, NodeSnapshot,
    ObservationId, ObservationKind, PropInfoSnapshot, PropertyKey, PropertyRole, PropertyShape,
    PropertyValue, RequestStage, SourceCommand, SourceControlObservation, ViewBinding,
};
use std::{cell::RefCell, rc::Rc};

struct RecordingAdapter(Rc<RefCell<Vec<AdapterRequest>>>);
impl ClientAdapter for RecordingAdapter {
    fn capabilities(&self) -> AdapterCapabilities {
        AdapterCapabilities {
            exact_port_observations: true,
            generic_property_writes: true,
            source_commands: true,
            live_update_rate: true,
        }
    }
    fn poll(&mut self) -> Vec<AdapterEvent> {
        vec![]
    }
    fn submit(&mut self, request: AdapterRequest) -> Result<(), String> {
        self.0.borrow_mut().push(request);
        Ok(())
    }
}
fn model_with_controls() -> (ClientModel, RecordingAdapter, NodeIdentity) {
    let mut model = ClientModel::default();
    let recorded = Rc::new(RefCell::new(vec![]));
    let adapter = RecordingAdapter(recorded);
    let source = NodeIdentity::new(ConnectionGeneration(1), 10);
    model.reduce_event(AdapterEvent::Graph {
        generation: ConnectionGeneration(1),
        revision: 1,
        snapshot: GraphSnapshot {
            connection_status: ConnectionStatus::Connected,
            nodes: vec![NodeSnapshot {
                identity: Some(source),
                has_controls: true,
                ..Default::default()
            }],
            controls: vec![SourceControlObservation {
                source,
                prop_info_revision: 1,
                properties: vec![PropInfoSnapshot {
                    key: PropertyKey::Name("genicam.Test".into()),
                    name: "genicam.Test".into(),
                    display_name: Some("Test".into()),
                    description: None,
                    group: None,
                    visibility: None,
                    shape: PropertyShape::Boolean { default: false },
                    writable: true,
                    role: PropertyRole::Value,
                }],
                props: None,
                diagnostic: None,
            }],
            ..Default::default()
        },
    });
    (model, adapter, source)
}
fn property_intent(source: NodeIdentity) -> ClientIntent {
    ClientIntent::UpdatePropertyDraft {
        source,
        prop_info_revision: 1,
        base_props_revision: 0,
        key: PropertyKey::Name("genicam.Test".into()),
        value: PropertyValue::Boolean(true),
    }
}
#[test]
fn direct_writes_require_opt_in_at_submission() {
    let (mut model, mut adapter, source) = model_with_controls();
    let mut requests = model.reduce_intent(property_intent(source));
    requests.extend(model.reduce_intent(ClientIntent::InvokeSourceCommand {
        source,
        command: SourceCommand::StartAcquisition,
    }));
    let _ = submit_requests(&mut model, Some(&mut adapter), false, requests);
    assert!(adapter.0.borrow().is_empty());
    let property = &model.snapshot().controls[&source].properties[0];
    assert!(matches!(
        property.last_result.as_ref().unwrap().stage,
        RequestStage::Rejected { .. }
    ));
    assert!(property.in_flight.is_none());
    let command = &model.snapshot().source_command_requests[&source];
    assert!(matches!(command.stage, RequestStage::Rejected { .. }));
}
#[test]
fn enabled_direct_access_preserves_exact_property_identity() {
    let (mut model, mut adapter, source) = model_with_controls();
    let mut requests = model.reduce_intent(property_intent(source));
    requests.extend(model.reduce_intent(ClientIntent::InvokeSourceCommand {
        source,
        command: SourceCommand::PauseAcquisition,
    }));
    let _ = submit_requests(&mut model, Some(&mut adapter), true, requests);
    assert_eq!(adapter.0.borrow().len(), 2);
    assert!(
        matches!(&adapter.0.borrow()[0], AdapterRequest::SetProperty { info, .. }
        if info.key == PropertyKey::Name("genicam.Test".into()) && info.name == "genicam.Test")
    );
}
#[test]
fn revoking_access_blocks_already_prepared_writes_but_not_observation() {
    let (mut model, mut adapter, source) = model_with_controls();
    let mut requests = model.reduce_intent(property_intent(source));
    assert_eq!(requests.len(), 1);
    requests.push(AdapterRequest::RequestObservation {
        observation: ObservationId::new("test", ViewBinding::Source),
        kind: ObservationKind::NdArray,
        source,
    });
    let _ = submit_requests(&mut model, Some(&mut adapter), false, requests);
    assert!(matches!(
        adapter.0.borrow().as_slice(),
        [AdapterRequest::RequestObservation { .. }]
    ));
}

#[test]
fn revocation_rejects_queued_latest_draft_without_sending_or_retrying() {
    let (mut model, mut adapter, source) = model_with_controls();
    let first = model.reduce_intent(property_intent(source));
    let mut latest = property_intent(source);
    if let ClientIntent::UpdatePropertyDraft { value, .. } = &mut latest {
        *value = PropertyValue::Boolean(false);
    }
    assert!(model.reduce_intent(latest).is_empty());
    let _ = submit_requests(&mut model, Some(&mut adapter), false, first);
    assert!(adapter.0.borrow().is_empty());
    let property = &model.snapshot().controls[&source].properties[0];
    assert!(property.in_flight.is_none());
    assert!(property.draft.is_none());
    let result = property.last_result.as_ref().unwrap();
    assert_eq!(result.value, PropertyValue::Boolean(false));
    assert!(matches!(result.stage, RequestStage::Rejected { .. }));
}

#[test]
fn backend_support_is_required_even_with_operator_opt_in() {
    struct UnsupportedAdapter(usize);
    impl ClientAdapter for UnsupportedAdapter {
        fn poll(&mut self) -> Vec<AdapterEvent> {
            Vec::new()
        }
        fn submit(&mut self, _: AdapterRequest) -> Result<(), String> {
            self.0 += 1;
            Ok(())
        }
    }
    let (mut model, _, source) = model_with_controls();
    let mut adapter = UnsupportedAdapter(0);
    let requests = model.reduce_intent(property_intent(source));
    let errors = submit_requests(&mut model, Some(&mut adapter), true, requests);
    assert_eq!(errors.len(), 1);
    assert_eq!(
        adapter.0, 0,
        "unsupported operations never reach the transport"
    );
    let property = &model.snapshot().controls[&source].properties[0];
    assert!(property.in_flight.is_none());
    assert!(matches!(
        property.last_result.as_ref().unwrap().stage,
        RequestStage::Rejected { .. }
    ));
}
