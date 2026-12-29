use super::*;
use crate::client::{
    ConnectionGeneration, EnumerationChoice, FloatConstraint, IntegerConstraint, PropertySnapshot,
};
use crate::rtc::{RtcRequest, RtcState};

fn fixture() -> (SourceControlSnapshot, RtcSnapshot) {
    let shapes = [
        (
            "filter:enabled",
            PropertyShape::Boolean { default: false },
            RtcScalar::Bool(false),
        ),
        (
            "filter:count",
            PropertyShape::Integer {
                storage: IntegerStorage::Int,
                constraint: IntegerConstraint {
                    default: 2,
                    minimum: Some(2),
                    maximum: Some(20),
                    step: Some(2),
                },
            },
            RtcScalar::Int(2),
        ),
        (
            "filter:sequence",
            PropertyShape::Integer {
                storage: IntegerStorage::Long,
                constraint: IntegerConstraint {
                    default: 0,
                    minimum: None,
                    maximum: None,
                    step: None,
                },
            },
            RtcScalar::Long(0),
        ),
        (
            "filter:gain",
            PropertyShape::Float {
                storage: FloatStorage::Float,
                constraint: FloatConstraint {
                    default: 0.0,
                    minimum: Some(-1.0),
                    maximum: Some(1.0),
                    step: Some(0.25),
                },
            },
            RtcScalar::Float(0.0),
        ),
        (
            "filter:pole",
            PropertyShape::Float {
                storage: FloatStorage::Double,
                constraint: FloatConstraint {
                    default: 0.5,
                    minimum: Some(0.0),
                    maximum: Some(1.0),
                    step: None,
                },
            },
            RtcScalar::Double(0.5),
        ),
        (
            "filter:mode",
            PropertyShape::Enumeration {
                default: 1,
                choices: vec![
                    EnumerationChoice {
                        value: 1,
                        label: "First".into(),
                    },
                    EnumerationChoice {
                        value: 2,
                        label: "Second".into(),
                    },
                ],
            },
            RtcScalar::Id(1),
        ),
        (
            "filter:label",
            PropertyShape::String {
                default: String::new(),
            },
            RtcScalar::String("observed".into()),
        ),
    ];
    let mut values = BTreeMap::new();
    let properties = shapes
        .into_iter()
        .map(|(name, shape, value)| {
            values.insert(name.to_owned(), value);
            PropertySnapshot {
                info: PropInfoSnapshot {
                    key: PropertyKey::Name(name.into()),
                    name: name.into(),
                    display_name: Some(name.split(':').nth(1).unwrap().into()),
                    description: Some("Publisher description".into()),
                    group: Some(vec!["filter".into(), "Controls".into()]),
                    visibility: None,
                    shape,
                    writable: true,
                    role: PropertyRole::Value,
                },
                observed: ObservedPropertyValue::Unknown,
                draft: None,
                in_flight: None,
                last_result: None,
            }
        })
        .collect();
    (
        SourceControlSnapshot {
            source: NodeIdentity::with_object_serial(ConnectionGeneration(1), 42, Some(99)),
            prop_info_revision: 3,
            props_revision: 5,
            properties,
            diagnostic: None,
        },
        RtcSnapshot {
            connected: true,
            generation: 7,
            session_id: Some("session-a".into()),
            fresh_status: true,
            state: Some(RtcState::Running),
            properties: BTreeMap::from([("graph-a".into(), values)]),
            ..RtcSnapshot::default()
        },
    )
}

fn bound(controls: &SourceControlSnapshot, rtc: &RtcSnapshot) -> RtcPropertyDrafts {
    let mut drafts = RtcPropertyDrafts::default();
    drafts.reconcile("graph-a", controls, rtc, true);
    drafts
}

fn stage(
    drafts: &mut RtcPropertyDrafts,
    controls: &SourceControlSnapshot,
    rtc: &RtcSnapshot,
    name: &str,
    value: PropertyValue,
) -> Result<(), String> {
    drafts.stage(&PropertyKey::Name(name.into()), value, controls, rtc)
}

#[test]
fn explicit_same_value_drafts_build_one_exact_typed_transaction() {
    let (controls, rtc) = fixture();
    let mut drafts = bound(&controls, &rtc);
    assert!(!drafts.has_drafts());
    assert!(drafts.command(&controls, &rtc, true).is_err());
    for (name, value) in [
        ("filter:enabled", PropertyValue::Boolean(true)),
        ("filter:count", PropertyValue::Integer(4)),
        ("filter:sequence", PropertyValue::Integer(i64::MAX)),
        ("filter:gain", PropertyValue::Float(-0.25)),
        ("filter:pole", PropertyValue::Float(0.5)),
        ("filter:mode", PropertyValue::Enumeration(2)),
        ("filter:label", PropertyValue::String("edited".into())),
    ] {
        stage(&mut drafts, &controls, &rtc, name, value).unwrap();
    }
    assert_eq!(drafts.drafts.len(), 7);
    assert_eq!(
        drafts
            .changes()
            .find(|(key, _, _)| **key == PropertyKey::Name("filter:pole".into()))
            .map(|(_, base, draft)| (base.clone(), draft.clone())),
        Some((RtcScalar::Double(0.5), PropertyValue::Float(0.5)))
    );
    // Projection is inert: repeated rendering retains every draft.
    for _ in 0..2 {
        let projected = drafts.projected_controls(&controls, &rtc, true);
        assert_eq!(projected.properties[3].info, controls.properties[3].info);
        assert!(
            projected
                .properties
                .iter()
                .all(|property| property.draft.is_some())
        );
    }
    assert_eq!(
        drafts.command(&controls, &rtc, true).unwrap(),
        RtcCommand::PropertiesSet {
            guard: None,
            graph: "graph-a".into(),
            values: BTreeMap::from([
                ("filter:enabled".into(), RtcScalar::Bool(true)),
                ("filter:count".into(), RtcScalar::Int(4)),
                ("filter:sequence".into(), RtcScalar::Long(i64::MAX)),
                ("filter:gain".into(), RtcScalar::Float(-0.25)),
                ("filter:pole".into(), RtcScalar::Double(0.5)),
                ("filter:mode".into(), RtcScalar::Id(2)),
                ("filter:label".into(), RtcScalar::String("edited".into())),
            ]),
        }
    );
    assert!(drafts.has_drafts());
    drafts.clear_drafts();
    assert!(!drafts.has_drafts());
}

#[test]
fn metadata_flags_and_exact_string_identity_bound_editing() {
    let (controls, rtc) = fixture();
    for change in 0..4 {
        let mut controls = controls.clone();
        let info = &mut controls.properties[0].info;
        match change {
            0 => info.writable = false,
            1 => info.role = PropertyRole::MomentaryCommand,
            2 => info.key = PropertyKey::Id(123),
            _ => info.key = PropertyKey::Name("different-name".into()),
        }
        let key = info.key.clone();
        let mut drafts = bound(&controls, &rtc);
        assert!(
            drafts
                .stage(&key, PropertyValue::Boolean(true), &controls, &rtc)
                .is_err()
        );
        assert!(
            !drafts.projected_controls(&controls, &rtc, true).properties[0]
                .info
                .writable
        );
        assert!(!drafts.has_drafts());
    }
}

#[test]
fn owner_observations_enable_only_compatible_declared_scalars() {
    let (mut controls, mut rtc) = fixture();
    controls.properties[0].observed = ObservedPropertyValue::Value(PropertyValue::Boolean(true));
    rtc.properties
        .get_mut("graph-a")
        .unwrap()
        .remove("filter:enabled");
    rtc.properties
        .get_mut("graph-a")
        .unwrap()
        .insert("filter:count".into(), RtcScalar::Long(2));
    rtc.properties
        .get_mut("graph-a")
        .unwrap()
        .insert("filter:gain".into(), RtcScalar::Double(0.0));
    let mut drafts = bound(&controls, &rtc);
    let projected = drafts.projected_controls(&controls, &rtc, true);
    for property in &projected.properties[..2] {
        assert!(!property.info.writable);
        assert_eq!(property.observed, ObservedPropertyValue::Unavailable);
    }
    assert!(!projected.properties[3].info.writable);
    assert!(
        stage(
            &mut drafts,
            &controls,
            &rtc,
            "filter:enabled",
            PropertyValue::Boolean(true)
        )
        .is_err()
    );
    assert!(
        stage(
            &mut drafts,
            &controls,
            &rtc,
            "filter:count",
            PropertyValue::Integer(4)
        )
        .is_err()
    );
    // Read-only status keeps its native observation when absent from the RTC surface.
    controls.properties[0].info.writable = false;
    let projected = drafts.projected_controls(&controls, &rtc, true);
    assert_eq!(
        projected.properties[0].observed,
        controls.properties[0].observed
    );
}

#[test]
fn changed_owner_value_requires_explicit_rebase() {
    let (controls, mut rtc) = fixture();
    let mut drafts = bound(&controls, &rtc);
    stage(
        &mut drafts,
        &controls,
        &rtc,
        "filter:gain",
        PropertyValue::Float(-0.25),
    )
    .unwrap();
    rtc.properties
        .get_mut("graph-a")
        .unwrap()
        .insert("filter:gain".into(), RtcScalar::Float(0.5));
    drafts.reconcile("graph-a", &controls, &rtc, true);
    assert!(drafts.has_conflict(&rtc));
    assert!(drafts.command(&controls, &rtc, true).is_err());
    let projected = drafts.projected_controls(&controls, &rtc, true);
    assert_eq!(
        projected.properties[3]
            .draft
            .as_ref()
            .unwrap()
            .submission_state,
        DraftSubmissionState::NeedsValidation
    );
    // Editing again does not silently accept the intervening owner value.
    stage(
        &mut drafts,
        &controls,
        &rtc,
        "filter:gain",
        PropertyValue::Float(-0.5),
    )
    .unwrap();
    assert!(drafts.has_conflict(&rtc));
    drafts.rebase(&controls, &rtc, true).unwrap();
    assert!(!drafts.has_conflict(&rtc));
    let RtcCommand::PropertiesSet { values, .. } = drafts.command(&controls, &rtc, true).unwrap()
    else {
        panic!("expected a scalar transaction");
    };
    assert_eq!(values["filter:gain"], RtcScalar::Float(-0.5));
}

#[test]
fn completed_row_transaction_excludes_other_unfinished_or_conflicting_drafts() {
    let (controls, mut rtc) = fixture();
    let mut drafts = bound(&controls, &rtc);
    stage(
        &mut drafts,
        &controls,
        &rtc,
        "filter:gain",
        PropertyValue::Float(-0.25),
    )
    .unwrap();
    stage(
        &mut drafts,
        &controls,
        &rtc,
        "filter:pole",
        PropertyValue::Float(0.75),
    )
    .unwrap();
    rtc.properties
        .get_mut("graph-a")
        .unwrap()
        .insert("filter:pole".into(), RtcScalar::Double(0.25));
    let gain = PropertyKey::Name("filter:gain".into());
    assert!(drafts.has_conflict(&rtc));
    assert!(drafts.command(&controls, &rtc, true).is_err());
    assert_eq!(
        drafts
            .command_for(std::slice::from_ref(&gain), &controls, &rtc, true)
            .unwrap(),
        RtcCommand::PropertiesSet {
            guard: None,
            graph: "graph-a".into(),
            values: BTreeMap::from([("filter:gain".into(), RtcScalar::Float(-0.25))]),
        }
    );
    assert_eq!(drafts.changes().count(), 2);
    assert!(drafts.command_for(&[], &controls, &rtc, true).is_err());
    assert!(
        drafts
            .command_for(
                &[PropertyKey::Name("filter:missing".into())],
                &controls,
                &rtc,
                true
            )
            .is_err()
    );
    drafts.remove(&gain);
    assert_eq!(drafts.changes().count(), 1);
    assert!(drafts.has_conflict(&rtc));
    assert!(drafts.command_for(&[gain], &controls, &rtc, true).is_err());
    assert_eq!(
        drafts.changes().next().unwrap().0,
        &PropertyKey::Name("filter:pole".into())
    );
}

#[test]
fn node_schema_graph_and_session_changes_discard_drafts() {
    let (controls, rtc) = fixture();
    for change in 0..7 {
        let mut drafts = bound(&controls, &rtc);
        stage(
            &mut drafts,
            &controls,
            &rtc,
            "filter:gain",
            PropertyValue::Float(-0.25),
        )
        .unwrap();
        let mut controls = controls.clone();
        let mut rtc = rtc.clone();
        let mut graph = "graph-a";
        match change {
            0 => controls.source.object_serial = Some(100),
            1 => controls.source.connection_generation = ConnectionGeneration(2),
            2 => controls.prop_info_revision += 1,
            3 => rtc.generation += 1,
            4 => rtc.session_id = Some("session-b".into()),
            5 => graph = "graph-b",
            _ => controls.source.object_id += 1,
        }
        assert!(drafts.command(&controls, &rtc, true).is_err() || graph != "graph-a");
        drafts.reconcile(graph, &controls, &rtc, true);
        assert!(!drafts.has_drafts(), "change {change}");
    }
}

#[test]
fn stale_mismatched_or_pending_owner_cannot_submit() {
    let (controls, rtc) = fixture();
    for change in 0..6 {
        let mut drafts = bound(&controls, &rtc);
        stage(
            &mut drafts,
            &controls,
            &rtc,
            "filter:gain",
            PropertyValue::Float(-0.25),
        )
        .unwrap();
        let mut rtc = rtc.clone();
        let mut session_matches = true;
        match change {
            0 => rtc.fresh_status = false,
            1 => rtc.connected = false,
            2 => session_matches = false,
            3 => rtc.session_id = None,
            _ => {
                rtc.pending = Some(RtcRequest {
                    id: "request-1".into(),
                    generation: rtc.generation,
                    session_id: rtc.session_id.clone(),
                    command: if change == 4 {
                        RtcCommand::Status
                    } else {
                        RtcCommand::SessionStop
                    },
                })
            }
        }
        assert!(drafts.command(&controls, &rtc, session_matches).is_err());
        let local_editable = drafts
            .projected_controls(&controls, &rtc, session_matches)
            .properties
            .iter()
            .any(|property| property.info.writable);
        assert_eq!(local_editable, change == 4);
        drafts.reconcile("graph-a", &controls, &rtc, session_matches);
        // Reads allow local drafts, never submission; loss of fresh matching status discards drafts.
        assert_eq!(drafts.has_drafts(), change >= 4);
        assert!(drafts.rebase(&controls, &rtc, session_matches).is_err());
    }
}

#[test]
fn numeric_constraints_and_storage_reject_lossy_integer_conversion() {
    let (mut controls, mut rtc) = fixture();
    let mut drafts = bound(&controls, &rtc);
    for value in [0, 3, 22, i64::MAX] {
        assert!(
            stage(
                &mut drafts,
                &controls,
                &rtc,
                "filter:count",
                PropertyValue::Integer(value)
            )
            .is_err()
        );
    }
    for value in [f64::NAN, f64::INFINITY, -1.25, 1.25, 0.1] {
        assert!(
            stage(
                &mut drafts,
                &controls,
                &rtc,
                "filter:gain",
                PropertyValue::Float(value)
            )
            .is_err()
        );
    }
    if let PropertyShape::Integer { constraint, .. } = &mut controls.properties[1].info.shape {
        constraint.minimum = None;
        constraint.maximum = None;
        constraint.step = None;
    }
    assert!(
        stage(
            &mut drafts,
            &controls,
            &rtc,
            "filter:count",
            PropertyValue::Integer(i64::from(i32::MAX) + 1)
        )
        .is_err()
    );
    if let PropertyShape::Float { constraint, .. } = &mut controls.properties[3].info.shape {
        constraint.minimum = None;
        constraint.maximum = None;
        constraint.step = None;
    }
    for value in [f64::MAX, f64::MIN_POSITIVE] {
        assert!(
            stage(
                &mut drafts,
                &controls,
                &rtc,
                "filter:gain",
                PropertyValue::Float(value)
            )
            .is_err()
        );
    }
    assert!(
        stage(
            &mut drafts,
            &controls,
            &rtc,
            "filter:count",
            PropertyValue::Float(4.0)
        )
        .is_err()
    );
    assert!(
        stage(
            &mut drafts,
            &controls,
            &rtc,
            "filter:mode",
            PropertyValue::Enumeration(3)
        )
        .is_err()
    );
    // Enumeration metadata does not imply a storage type: preserve the owner's actual type.
    for observed in [RtcScalar::Int(1), RtcScalar::Long(1), RtcScalar::Id(1)] {
        rtc.properties
            .get_mut("graph-a")
            .unwrap()
            .insert("filter:mode".into(), observed.clone());
        let mut drafts = bound(&controls, &rtc);
        stage(
            &mut drafts,
            &controls,
            &rtc,
            "filter:mode",
            PropertyValue::Enumeration(2),
        )
        .unwrap();
        let RtcCommand::PropertiesSet { values, .. } =
            drafts.command(&controls, &rtc, true).unwrap()
        else {
            panic!("expected a scalar transaction");
        };
        assert_eq!(values["filter:mode"].type_name(), observed.type_name());
    }
}

#[test]
fn float_boundaries_and_decimal_steps_use_advertised_storage_precision() {
    let (mut controls, mut rtc) = fixture();
    if let PropertyShape::Float { constraint, .. } = &mut controls.properties[3].info.shape {
        constraint.default = 0.99;
        constraint.minimum = Some(0.0);
        constraint.maximum = Some(0.99);
        constraint.step = Some(0.01);
    }
    rtc.properties
        .get_mut("graph-a")
        .unwrap()
        .insert("filter:gain".into(), RtcScalar::Float(0.99));
    let mut drafts = bound(&controls, &rtc);
    let expanded = f64::from(0.99_f32);
    assert!(expanded > 0.99);
    // A fresh projection's own value must be valid for a same-value submission.
    assert_eq!(
        drafts.projected_controls(&controls, &rtc, true).properties[3].observed,
        ObservedPropertyValue::Value(PropertyValue::Float(expanded))
    );
    stage(
        &mut drafts,
        &controls,
        &rtc,
        "filter:gain",
        PropertyValue::Float(expanded),
    )
    .unwrap();
    let RtcCommand::PropertiesSet { values, .. } = drafts.command(&controls, &rtc, true).unwrap()
    else {
        panic!("expected a scalar transaction");
    };
    assert_eq!(values["filter:gain"], RtcScalar::Float(0.99));
    for value in [0.73, f64::from(0.73_f32), 0.99] {
        stage(
            &mut drafts,
            &controls,
            &rtc,
            "filter:gain",
            PropertyValue::Float(value),
        )
        .unwrap();
    }
    for value in [0.735, 1.0, -0.01, 1e-10] {
        assert!(
            stage(
                &mut drafts,
                &controls,
                &rtc,
                "filter:gain",
                PropertyValue::Float(value)
            )
            .is_err()
        );
    }
    // Double bounds do not acquire a Float-sized allowance.
    if let PropertyShape::Float { constraint, .. } = &mut controls.properties[4].info.shape {
        constraint.maximum = Some(0.99);
    }
    assert!(
        stage(
            &mut drafts,
            &controls,
            &rtc,
            "filter:pole",
            PropertyValue::Float(expanded)
        )
        .is_err()
    );
}
