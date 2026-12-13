use super::*;
use crate::{
    bridge_protocol::{self, Header, Kind},
    browser_adapter::projection::Session,
    client::{
        ClientIntent, ClientModel, DraftSubmissionState, LocalRequestId, NodeIdentity, PropertyKey,
        PropertyRole, PropertyValue, tests::graph,
    },
};

const GENERATION: ConnectionGeneration = ConnectionGeneration(1);
const WIRE_ID: u64 = 42;

fn frame(id: u64, event: Event) -> Vec<u8> {
    bridge_protocol::encode(
        Header {
            generation: 17,
            request_id: id,
            kind: Kind::Engineering,
        },
        &engineering::encode_event(&event).unwrap(),
        MAX_REPLY,
    )
    .unwrap()
}

fn stage(id: LocalRequestId, stage: RequestStage) -> Vec<u8> {
    frame(WIRE_ID, Event::Stage { request: id, stage })
}

fn queued_edit(role: PropertyRole) -> (ClientModel, Engineering, LocalRequestId) {
    let mut model = ClientModel::default();
    let mut initial = graph(1, 10, 1);
    let AdapterEvent::Graph { snapshot, .. } = &mut initial else {
        unreachable!()
    };
    snapshot.controls[0].properties[0].role = role;
    model.reduce_event(initial);
    let key = PropertyKey::Name("genicam.ExposureTime".into());
    let edit = |value| ClientIntent::UpdatePropertyDraft {
        source: NodeIdentity::new(GENERATION, 10),
        prop_info_revision: 1,
        base_props_revision: 1,
        key: key.clone(),
        value: PropertyValue::Float(value),
    };
    let request = model.reduce_intent(edit(2000.0))[0].request_id().unwrap();
    assert!(model.reduce_intent(edit(3000.0)).is_empty());
    let engineering = Engineering {
        enabled: true,
        pending: Some((
            WIRE_ID,
            Request::SetProperty {
                request,
                node: 10,
                serial: 11,
                info_revision: 1,
                props_revision: 1,
                key,
                value: PropertyValue::Float(2000.0),
            },
        )),
        diagnostic: None,
    };
    (model, engineering, request)
}

#[test]
fn browser_edit_requires_both_readback_and_a_terminal_receipt_across_polls() {
    for graph_first in [true, false] {
        let (mut model, mut engineering, id) = queued_edit(PropertyRole::Value);
        let mut receive = |stage| {
            let mut events = vec![];
            let bytes = engineering::encode_event(&Event::Stage { request: id, stage }).unwrap();
            engineering
                .receive(GENERATION, WIRE_ID, &bytes, &mut events)
                .unwrap();
            assert_eq!(events.len(), 1);
            events.pop().unwrap()
        };
        assert!(
            model
                .reduce_event(receive(RequestStage::Submitted))
                .is_empty()
        );
        let graph = graph(1, 10, 2);
        let observed = RequestStage::ObservedAfterSubmission {
            matches_requested: true,
        };
        let writes = if graph_first {
            assert!(
                model.reduce_event(graph).is_empty(),
                "adapter still has A pending"
            );
            model.reduce_event(receive(observed))
        } else {
            assert!(
                model.reduce_event(receive(observed)).is_empty(),
                "no local readback yet"
            );
            model.reduce_event(graph)
        };
        assert!(engineering.pending.is_none());
        assert!(matches!(
            writes.as_slice(),
            [crate::client::AdapterRequest::SetProperty {
                base_props_revision: 2,
                value: PropertyValue::Float(3000.0),
                ..
            }]
        ));
    }
}

#[test]
fn momentary_property_submission_does_not_mask_an_unknown_bridge_result() {
    let (mut model, mut engineering, id) = queued_edit(PropertyRole::MomentaryCommand);
    let unknown = RequestStage::Indeterminate {
        reason: "owner disconnected".into(),
    };
    let mut events = Vec::new();
    for stage in [RequestStage::Submitted, unknown.clone()] {
        let bytes = engineering::encode_event(&Event::Stage { request: id, stage }).unwrap();
        engineering
            .receive(GENERATION, WIRE_ID, &bytes, &mut events)
            .unwrap();
    }
    retire(&mut events, GENERATION, "closed".into());
    for event in events {
        assert!(model.reduce_event(event).is_empty());
    }
    let results = &model.snapshot().retired_requests;
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].stage, unknown);
}

/// Reduce one failed poll with a second edit already queued. Exercise the wire
/// envelope and both correlation IDs before delivering results to the model.
fn failed_poll(replies: impl FnOnce(LocalRequestId) -> Vec<Vec<u8>>) -> RequestStage {
    let (mut model, mut engineering, request) = queued_edit(PropertyRole::Value);
    let mut session = Session {
        generation: Some(17),
        full_profile: true,
    };
    let mut inbox = inbox(true);
    for bytes in replies(request) {
        inbox.push(1.0, bytes.len(), || bytes).unwrap();
    }
    inbox.fail("closed".into());
    assert!(inbox.push(1.1, 1, || panic!("copy after failure")).is_err());
    let mut pending = vec![graph(1, 10, 2)];
    let error = frames(&mut inbox)
        .try_for_each(|bytes| {
            let bytes = bytes?;
            let message = session.receive(&bytes)?;
            engineering.receive(
                GENERATION,
                message.header.request_id,
                message.payload,
                &mut pending,
            )?;
            Ok::<_, String>(())
        })
        .unwrap_err();
    retire(&mut pending, GENERATION, error);
    for event in pending {
        assert!(!matches!(event, AdapterEvent::Graph { .. }));
        assert!(
            model.reduce_event(event).is_empty(),
            "write on a retiring connection"
        );
    }
    let [result] = model.snapshot().retired_requests.as_slice() else {
        panic!("expected one outcome");
    };
    assert_eq!(result.request_id, request);
    let outcome = result.stage.clone();
    assert!(model.reduce_event(graph(2, 20, 1)).is_empty());
    let property = &model
        .snapshot()
        .controls
        .values()
        .next()
        .unwrap()
        .properties[0];
    let draft = property.draft.as_ref().unwrap();
    assert_eq!(draft.value, PropertyValue::Float(3000.0));
    assert_eq!(
        draft.submission_state,
        DraftSubmissionState::NeedsValidation
    );
    outcome
}

#[test]
fn receipts_survive_close_and_a_later_malformed_frame_without_a_follow_up() {
    let observed = RequestStage::ObservedAfterSubmission {
        matches_requested: true,
    };
    assert_eq!(
        failed_poll(|id| vec![
            stage(id, RequestStage::Submitted),
            stage(id, observed.clone())
        ]),
        observed
    );
    assert_eq!(
        failed_poll(|id| vec![
            frame(
                WIRE_ID,
                Event::Rejected {
                    request: Some(id),
                    reason: "busy".into(),
                }
            ),
            vec![0]
        ]),
        RequestStage::Rejected {
            reason: "busy".into()
        }
    );
    let unknown = RequestStage::Indeterminate {
        reason: "owner retired".into(),
    };
    assert_eq!(failed_poll(|id| vec![stage(id, unknown.clone())]), unknown);
}

#[test]
fn unverified_or_incomplete_replies_do_not_become_confirmed_outcomes() {
    let observed = RequestStage::ObservedAfterSubmission {
        matches_requested: true,
    };
    for failure in 0..6 {
        let result = failed_poll(|id| match failure {
            0 => vec![],
            1 => vec![stage(id, RequestStage::Submitted)],
            2 => vec![stage(LocalRequestId(id.0 + 1), observed.clone())],
            3 => vec![frame(
                WIRE_ID + 1,
                Event::Stage {
                    request: id,
                    stage: observed.clone(),
                },
            )],
            4 => vec![frame(
                WIRE_ID,
                Event::Rejected {
                    request: None,
                    reason: "uncorrelated".into(),
                },
            )],
            _ => vec![vec![0], stage(id, observed.clone())],
        });
        assert!(
            matches!(result, RequestStage::Indeterminate { .. }),
            "case {failure}: {result:?}"
        );
    }
}

#[test]
fn engineering_access_requires_the_requested_acknowledgement_and_clears_rejection() {
    let mut engineering = Engineering::default();
    let mut pending = vec![];
    let mut receive = |state: &mut Engineering, event| {
        state.pending = Some((WIRE_ID, Request::Enable(true)));
        state.receive(
            GENERATION,
            WIRE_ID,
            &engineering::encode_event(&event).unwrap(),
            &mut pending,
        )
    };
    assert!(receive(&mut engineering, Event::Enabled(false)).is_err());
    assert!(!engineering.enabled);
    assert!(
        receive(
            &mut engineering,
            Event::Rejected {
                request: None,
                reason: "permission denied".into()
            }
        )
        .unwrap()
    );
    assert!(!engineering.enabled);
    assert_eq!(engineering.diagnostic.as_deref(), Some("permission denied"));
    assert!(receive(&mut engineering, Event::Enabled(true)).unwrap());
    assert!(engineering.enabled);
    assert!(engineering.diagnostic.is_none());
    assert!(matches!(
        pending.as_slice(),
        [AdapterEvent::EngineeringAccessRevoked {
            generation: GENERATION
        }]
    ));
}

#[test]
fn restricted_inbox_keeps_its_original_frame_budget_and_valid_prefix() {
    let mut input = inbox(false);
    for _ in 0..300 {
        input.push(0.0, 1, || vec![1]).unwrap();
    }
    assert!(input.push(0.0, 1, || panic!("copy over budget")).is_err());
    let mut admitted = frames(&mut input);
    for _ in 0..300 {
        assert_eq!(admitted.next().unwrap().unwrap(), [1]);
    }
    assert!(admitted.next().unwrap().is_err());
    assert!(admitted.next().is_none());
}
