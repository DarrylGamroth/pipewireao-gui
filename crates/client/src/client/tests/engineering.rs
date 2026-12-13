use super::*;

fn edit(revision: u64, value: f64) -> ClientIntent {
    ClientIntent::UpdatePropertyDraft {
        source: source(1, 10),
        prop_info_revision: 1,
        base_props_revision: revision,
        key: exposure_info().key,
        value: PropertyValue::Float(value),
    }
}

fn receipt(request: LocalRequestId, stage: RequestStage) -> AdapterEvent {
    AdapterEvent::RequestStage {
        generation: ConnectionGeneration(1),
        request,
        stage,
    }
}

fn observed() -> RequestStage {
    RequestStage::ObservedAfterSubmission {
        matches_requested: false,
    }
}

fn submitted() -> (ClientModel, LocalRequestId) {
    let mut model = ClientModel::default();
    model.reduce_event(graph(1, 10, 1));
    let first = model.reduce_intent(edit(1, 2000.0));
    assert_eq!(first.len(), 1);
    let request = first[0].request_id().unwrap();
    assert!(
        model
            .reduce_event(receipt(request, RequestStage::Submitted))
            .is_empty()
    );
    (model, request)
}

fn exposure(model: &ClientModel) -> &PropertySnapshot {
    &model.snapshot().controls[&source(1, 10)].properties[0]
}

fn assert_write(requests: &[AdapterRequest], revision: u64, expected: f64) {
    let [
        AdapterRequest::SetProperty {
            source: target,
            prop_info_revision: 1,
            base_props_revision,
            info,
            value,
            ..
        },
    ] = requests
    else {
        panic!("expected one property write, got {requests:?}");
    };
    assert_eq!(*target, source(1, 10));
    assert_eq!(info.key, exposure_info().key);
    assert_eq!(*base_props_revision, revision);
    assert_eq!(*value, PropertyValue::Float(expected));
}

#[test]
fn property_drafts_coalesce_behind_one_in_flight_request() {
    for receipt_first in [false, true] {
        let (mut model, request) = submitted();
        assert!(model.reduce_intent(edit(1, 3000.0)).is_empty());
        let property = exposure(&model);
        assert_eq!(
            property.in_flight.as_ref().unwrap().value,
            PropertyValue::Float(2000.0)
        );
        assert_eq!(
            property.draft.as_ref().unwrap().value,
            PropertyValue::Float(3000.0)
        );
        if receipt_first {
            assert!(model.reduce_event(receipt(request, observed())).is_empty());
            assert!(exposure(&model).in_flight.is_none());
        }
        assert_write(&model.reduce_event(graph(1, 10, 2)), 2, 3000.0);
        assert!(model.reduce_event(receipt(request, observed())).is_empty());
        let property = exposure(&model);
        assert_eq!(
            property.in_flight.as_ref().unwrap().value,
            PropertyValue::Float(3000.0)
        );
        assert_eq!(property.last_result.as_ref().unwrap().stage, observed());
        assert!(property.draft.is_none());
    }
}

#[test]
fn sparse_update_cannot_release_an_edit_made_after_the_receipt() {
    for receipt_first in [false, true] {
        let (mut model, request) = submitted();
        let mut sparse = graph(1, 10, 2);
        let AdapterEvent::Graph { snapshot, .. } = &mut sparse else {
            unreachable!()
        };
        let props = snapshot.controls[0].props.as_mut().unwrap();
        props.kind = PropsObservationKind::SparseUpdate;
        props.values.clear();
        props
            .values
            .insert(PropertyKey::Name("gain".into()), PropertyValue::Float(1.0));
        if receipt_first {
            assert!(model.reduce_event(receipt(request, observed())).is_empty());
            assert!(model.reduce_intent(edit(1, 2500.0)).is_empty());
        }
        assert!(model.reduce_event(sparse).is_empty());
        if !receipt_first {
            assert!(model.reduce_event(receipt(request, observed())).is_empty());
        }
        assert!(model.reduce_intent(edit(2, 3000.0)).is_empty());
        assert_write(&model.reduce_event(graph(1, 10, 3)), 3, 3000.0);
    }
}

#[test]
fn replacement_never_replays_a_draft_waiting_for_readback() {
    for (generation, object, schema) in [(1, 20, 1), (1, 10, 2), (2, 10, 1)] {
        let (mut model, request) = submitted();
        assert!(model.reduce_intent(edit(1, 3000.0)).is_empty());
        assert!(model.reduce_event(receipt(request, observed())).is_empty());
        let mut next = graph(generation, object, 2);
        let AdapterEvent::Graph { snapshot, .. } = &mut next else {
            unreachable!()
        };
        snapshot.controls[0].prop_info_revision = schema;
        assert!(model.reduce_event(next).is_empty());
        let property = &model.snapshot().controls[&source(generation, object)].properties[0];
        assert_eq!(
            property.draft.as_ref().unwrap().submission_state,
            DraftSubmissionState::NeedsValidation
        );
        assert!(property.in_flight.is_none());
    }
}

#[test]
fn revoked_access_fences_queued_edits_even_if_metadata_remains_writable() {
    let (mut model, request) = submitted();
    assert!(model.reduce_intent(edit(1, 3000.0)).is_empty());
    model.reduce_event(AdapterEvent::EngineeringAccessRevoked {
        generation: ConnectionGeneration(1),
    });
    assert!(model.reduce_event(receipt(request, observed())).is_empty());
    assert!(model.reduce_event(graph(1, 10, 2)).is_empty());
    let property = exposure(&model);
    assert_eq!(
        property.draft.as_ref().unwrap().submission_state,
        DraftSubmissionState::NeedsValidation
    );
    assert_write(&model.reduce_intent(edit(2, 4000.0)), 2, 4000.0);
}

#[test]
fn source_failure_then_disconnect_records_a_single_specific_unknown() {
    let (mut model, request) = submitted();
    model.reduce_event(AdapterEvent::PropertyRequestsIndeterminate {
        generation: ConnectionGeneration(1),
        source: source(1, 10),
        reason: "control lost".into(),
    });
    model.reduce_event(AdapterEvent::Disconnected {
        generation: ConnectionGeneration(1),
        diagnostic: None,
    });
    let [result] = model.snapshot().retired_requests.as_slice() else {
        panic!("expected one result")
    };
    assert_eq!(result.request_id, request);
    assert_eq!(
        result.stage,
        RequestStage::Indeterminate {
            reason: "control lost".into()
        }
    );
}

#[test]
fn source_command_retirement_keeps_receipts_and_marks_only_pending_commands_unknown() {
    for terminal in [
        None,
        Some(RequestStage::Submitted),
        Some(RequestStage::Rejected {
            reason: "disabled".into(),
        }),
    ] {
        let mut model = ClientModel::default();
        model.reduce_event(graph(1, 10, 1));
        let command = model.reduce_intent(ClientIntent::InvokeSourceCommand {
            source: source(1, 10),
            command: SourceCommand::StartAcquisition,
        });
        let id = command[0].request_id().unwrap();
        if let Some(stage) = terminal.clone() {
            assert!(model.reduce_event(receipt(id, stage)).is_empty());
        }
        assert!(
            model
                .reduce_event(AdapterEvent::Disconnected {
                    generation: ConnectionGeneration(1),
                    diagnostic: None,
                })
                .is_empty()
        );
        let [command] = model.snapshot().retired_source_commands.as_slice() else {
            panic!("expected one source command");
        };
        assert_eq!(command.request_id, id);
        if let Some(stage) = terminal {
            assert_eq!(command.stage, stage);
        } else {
            assert!(matches!(command.stage, RequestStage::Indeterminate { .. }));
        }
    }
}
