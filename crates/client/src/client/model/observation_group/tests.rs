use super::*;
use std::sync::Arc;

fn source(index: usize) -> NodeIdentity {
    NodeIdentity::new(ConnectionGeneration(1), index as u64 + 1)
}

fn graph(revision: u64) -> AdapterEvent {
    AdapterEvent::Graph {
        generation: ConnectionGeneration(1),
        revision,
        snapshot: GraphSnapshot {
            connection_status: ConnectionStatus::Connected,
            nodes: (0..5)
                .map(|index| NodeSnapshot {
                    identity: Some(source(index)),
                    name: format!("member-{index}"),
                    media_name: "output".into(),
                    media_class: "Data/Source".into(),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        },
    }
}

fn frames(sequence: u64, revision: u64) -> [NdArrayFrameSnapshot; 4] {
    std::array::from_fn(|index| NdArrayFrameSnapshot {
        metadata_records: Vec::new(),
        trigger_classification: None,
        optical_classification: None,
        acquisition: None,
        source: source(index),
        sample_revision: revision,
        header: Some(SampleHeader {
            sequence,
            timestamp_nanoseconds: Some(sequence as i64 * 100),
            flags: 0,
            offset: 0,
            discontinuity: false,
            corrupted: false,
        }),
        native_shape: vec![1],
        native_rank: 1,
        rows: 1,
        columns: 1,
        element_type: NdArrayElementType::F32Le,
        layout: NdArrayLayout::RowMajor,
        schema: "test/group-member/1".into(),
        bytes: Arc::new(SampleBytes::new((sequence as f32).to_le_bytes().to_vec())),
    })
}

fn group(frames: impl Into<Vec<NdArrayFrameSnapshot>>) -> AdapterEvent {
    AdapterEvent::NdArrayObservationGroup {
        generation: ConnectionGeneration(1),
        view_id: "wfs".into(),
        frames: frames.into(),
    }
}

fn model() -> ClientModel {
    let mut model = ClientModel::default();
    model.reduce_event(graph(1));
    for (index, role) in NDARRAY_OBSERVATION_GROUP_ROLES.into_iter().enumerate() {
        model.reduce_intent(ClientIntent::RequestObservation {
            observation: ObservationId::new("wfs", role),
            kind: ObservationKind::NdArray,
            source: source(index),
        });
    }
    model
}

#[test]
fn complete_groups_advance_atomically_while_individual_samples_advance_independently() {
    let mut model = model();
    model.reduce_event(AdapterEvent::NdArrayObservationGroupInvalidated {
        generation: ConnectionGeneration(1),
        view_id: "wfs".into(),
    });
    assert!(model.snapshot().uses_ndarray_observation_group("wfs"));
    assert!(model.snapshot().ndarray_observation_group("wfs").is_none());
    model.reduce_event(group(frames(7, 7)));
    for role in NDARRAY_OBSERVATION_GROUP_ROLES {
        assert_eq!(
            model
                .snapshot()
                .observation(&ObservationId::new("wfs", role), ObservationKind::NdArray)
                .unwrap()
                .state,
            ObservationState::Established
        );
    }
    for frame in frames(8, 8) {
        model.reduce_event(AdapterEvent::Sample {
            generation: ConnectionGeneration(1),
            sample: SampleSnapshot::NdArray(frame),
        });
    }
    assert_eq!(
        model
            .snapshot()
            .ndarray_frame(source(0))
            .unwrap()
            .header
            .unwrap()
            .sequence,
        8
    );
    assert!(
        model
            .snapshot()
            .ndarray_observation_group("wfs")
            .unwrap()
            .frames
            .iter()
            .all(|frame| frame.header.unwrap().sequence == 7)
    );
    let mut mixed = frames(8, 8);
    mixed[2].header = frames(9, 9)[2].header;
    model.reduce_event(group(mixed));
    assert_eq!(
        model
            .snapshot()
            .ndarray_observation_group("wfs")
            .unwrap()
            .frames[0]
            .header
            .unwrap()
            .sequence,
        7
    );
    model.reduce_event(group(frames(8, 8)));
    assert!(
        model
            .snapshot()
            .ndarray_observation_group("wfs")
            .unwrap()
            .frames
            .iter()
            .all(|frame| frame.header.unwrap().sequence == 8)
    );
}

#[test]
fn repeated_sources_cannot_qualify_distinct_roles_or_announce_group_mode() {
    let mut model = model();
    model.reduce_intent(ClientIntent::RequestObservation {
        observation: ObservationId::new("wfs", ViewBinding::Flux),
        kind: ObservationKind::NdArray,
        source: source(1),
    });
    let mut candidate = frames(7, 7);
    candidate[2].source = source(1);
    model.reduce_event(group(candidate));
    assert!(model.snapshot().ndarray_observation_group("wfs").is_none());
    assert!(!model.snapshot().uses_ndarray_observation_group("wfs"));
}

#[test]
fn groups_reject_stale_generations_sources_revisions_and_header_tuples() {
    for member in 0..4 {
        for failure in 0..6 {
            let mut model = model();
            model.reduce_event(group(frames(7, 7)));
            let mut candidate = frames(8, 8);
            match failure {
                0 => candidate[member].source.connection_generation = ConnectionGeneration(0),
                1 => candidate[member].source.object_id = 99,
                2 => candidate[member].sample_revision = 6,
                3 => candidate[member].header.as_mut().unwrap().sequence = 9,
                4 => {
                    candidate[member]
                        .header
                        .as_mut()
                        .unwrap()
                        .timestamp_nanoseconds = Some(99)
                }
                _ => candidate[member].source = source((member + 1) % 4),
            }
            model.reduce_event(group(candidate));
            assert_eq!(
                model
                    .snapshot()
                    .ndarray_observation_group("wfs")
                    .unwrap()
                    .frames[0]
                    .sample_revision,
                7,
                "member {member}, failure {failure}"
            );
        }
    }
}

#[test]
fn corruption_missing_header_and_reset_clear_groups_without_replacing_generic_frames() {
    for member in 0..4 {
        for failure in 0..4 {
            let mut model = model();
            model.reduce_event(group(frames(7, 7)));
            let mut candidate = frames(8, 8);
            match failure {
                0 => candidate[member].header = None,
                1 => {
                    candidate[member]
                        .header
                        .as_mut()
                        .unwrap()
                        .timestamp_nanoseconds = None
                }
                2 => candidate[member].header.as_mut().unwrap().corrupted = true,
                _ => candidate = frames(1, 8),
            }
            model.reduce_event(group(candidate));
            assert!(model.snapshot().ndarray_observation_group("wfs").is_none());
            assert!(model.snapshot().uses_ndarray_observation_group("wfs"));
        }
    }
    let mut model = model();
    model.reduce_event(group(frames(7, 7)));
    let mut boundary = frames(8, 8)[2].clone();
    boundary.header.as_mut().unwrap().corrupted = true;
    model.reduce_event(AdapterEvent::Sample {
        generation: ConnectionGeneration(1),
        sample: SampleSnapshot::NdArray(boundary),
    });
    assert!(model.snapshot().ndarray_observation_group("wfs").is_none());
    assert!(model.snapshot().ndarray_frame(source(2)).is_some());
}

#[test]
fn stale_boundaries_cannot_retire_a_newer_complete_group() {
    for malformed in [false, true] {
        let mut model = model();
        model.reduce_event(group(frames(9, 9)));
        let mut older_group = frames(8, 8);
        if malformed {
            older_group[1].header.as_mut().unwrap().corrupted = true;
        }
        model.reduce_event(group(older_group));
        let mut older = frames(8, 8)[1].clone();
        if malformed {
            older.header.as_mut().unwrap().corrupted = true;
        }
        model.reduce_event(AdapterEvent::Sample {
            generation: ConnectionGeneration(1),
            sample: SampleSnapshot::NdArray(older),
        });
        assert_eq!(
            model
                .snapshot()
                .ndarray_observation_group("wfs")
                .unwrap()
                .frames[0]
                .sample_revision,
            9
        );
    }
}

#[test]
fn group_lifecycle_clears_retired_members_and_bounds_view_storage_to_desired_ids() {
    for (member, role) in NDARRAY_OBSERVATION_GROUP_ROLES.into_iter().enumerate() {
        for cause in 0..4 {
            let mut model = model();
            model.reduce_event(group(frames(7, 7)));
            match cause {
                0 => {
                    model.reduce_intent(ClientIntent::StopObservation {
                        observation: ObservationId::new("wfs", role),
                        kind: ObservationKind::NdArray,
                    });
                }
                1 => {
                    model.reduce_event(AdapterEvent::ObservationInvalidated {
                        generation: ConnectionGeneration(1),
                        source: source(member),
                        kind: ObservationKind::NdArray,
                        diagnostic: None,
                    });
                }
                _ => {
                    let AdapterEvent::Graph {
                        mut snapshot,
                        generation,
                        revision,
                    } = graph(2)
                    else {
                        unreachable!()
                    };
                    if cause == 2 {
                        snapshot.nodes.remove(member);
                    } else {
                        snapshot.nodes[member].identity = Some(NodeIdentity::new(generation, 99));
                    }
                    model.reduce_event(AdapterEvent::Graph {
                        generation,
                        revision,
                        snapshot,
                    });
                }
            }
            assert!(
                model.snapshot().ndarray_observation_group("wfs").is_none(),
                "member {member}, cause {cause}"
            );
        }
    }
    let mut model = model();
    for index in 0..100 {
        model.reduce_event(AdapterEvent::NdArrayObservationGroupInvalidated {
            generation: ConnectionGeneration(1),
            view_id: format!("unknown-{index}"),
        });
    }
    assert!(model.snapshot().ndarray_observation_group_views.is_empty());
    model.reduce_event(group(frames(7, 7)));
    model.reduce_event(AdapterEvent::Disconnected {
        generation: ConnectionGeneration(1),
        diagnostic: None,
    });
    assert!(model.snapshot().ndarray_observation_groups.is_empty());
    assert!(model.snapshot().ndarray_observation_group_views.is_empty());
}

fn frames_with_summary(sequence: u64, revision: u64) -> Vec<NdArrayFrameSnapshot> {
    let mut frames = frames(sequence, revision).to_vec();
    let mut summary = frames[0].clone();
    summary.source = source(4);
    frames.push(summary);
    frames
}

fn model_with_summary() -> ClientModel {
    let mut model = model();
    model.reduce_intent(ClientIntent::RequestObservation {
        observation: ObservationId::new("wfs", ViewBinding::Summary),
        kind: ObservationKind::NdArray,
        source: source(4),
    });
    model
}

#[test]
fn summary_is_required_only_when_desired_and_arity_is_exactly_four_or_five() {
    for has_summary in [false, true] {
        let expected = if has_summary { 5 } else { 4 };
        for count in 0..=6 {
            let mut model = if has_summary {
                model_with_summary()
            } else {
                model()
            };
            let mut candidate = frames_with_summary(7, 7);
            candidate.push(candidate[0].clone());
            candidate.truncate(count);
            model.reduce_event(group(candidate));
            assert_eq!(
                model.snapshot().ndarray_observation_group("wfs").is_some(),
                count == expected
            );
        }
    }
    let mut model = model();
    model.reduce_event(group(frames(7, 7)));
    model.reduce_intent(ClientIntent::RequestObservation {
        observation: ObservationId::new("wfs", ViewBinding::Summary),
        kind: ObservationKind::NdArray,
        source: source(4),
    });
    assert!(model.snapshot().ndarray_observation_group("wfs").is_none());
    model.reduce_event(group(frames(8, 8)));
    assert!(model.snapshot().ndarray_observation_group("wfs").is_none());
    model.reduce_event(group(frames_with_summary(8, 8)));
    assert_eq!(
        model
            .snapshot()
            .ndarray_observation_group("wfs")
            .unwrap()
            .frames
            .len(),
        5
    );
    assert_eq!(
        model
            .snapshot()
            .observation(
                &ObservationId::new("wfs", ViewBinding::Summary),
                ObservationKind::NdArray
            )
            .unwrap()
            .state,
        ObservationState::Established
    );
    model.reduce_intent(ClientIntent::StopObservation {
        observation: ObservationId::new("wfs", ViewBinding::Summary),
        kind: ObservationKind::NdArray,
    });
    assert!(model.snapshot().ndarray_observation_group("wfs").is_none());
    model.reduce_event(group(frames(9, 9)));
    assert_eq!(
        model
            .snapshot()
            .ndarray_observation_group("wfs")
            .unwrap()
            .frames
            .len(),
        4
    );
}

#[test]
fn five_member_groups_reject_duplicate_swapped_missing_and_extra_roles() {
    for failure in 0..4 {
        let mut model = model_with_summary();
        let mut candidate = frames_with_summary(7, 7);
        match failure {
            0 => candidate[4].source = source(3),
            1 => candidate.swap(3, 4),
            2 => {
                model.reduce_intent(ClientIntent::StopObservation {
                    observation: ObservationId::new("wfs", ViewBinding::Validity),
                    kind: ObservationKind::NdArray,
                });
            }
            _ => {
                model.reduce_intent(ClientIntent::RequestObservation {
                    observation: ObservationId::new("wfs", ViewBinding::Layout),
                    kind: ObservationKind::NdArray,
                    source: source(0),
                });
            }
        }
        model.reduce_event(group(candidate));
        assert!(
            model.snapshot().ndarray_observation_group("wfs").is_none(),
            "failure {failure}"
        );
    }
}

#[test]
fn summary_members_preserve_exact_headers_generations_and_owned_revisions() {
    for member in 0..5 {
        for failure in 0..6 {
            let mut model = model_with_summary();
            model.reduce_event(group(frames_with_summary(7, 7)));
            let mut candidate = frames_with_summary(8, 8);
            match failure {
                0 => candidate[member].source.connection_generation = ConnectionGeneration(0),
                1 => candidate[member].source.object_id = 99,
                2 => candidate[member].sample_revision = 6,
                3 => candidate[member].header.as_mut().unwrap().sequence = 9,
                4 => {
                    candidate[member]
                        .header
                        .as_mut()
                        .unwrap()
                        .timestamp_nanoseconds = Some(99)
                }
                _ => candidate[member].source = source((member + 1) % 5),
            }
            model.reduce_event(group(candidate));
            assert_eq!(
                model
                    .snapshot()
                    .ndarray_observation_group("wfs")
                    .unwrap()
                    .frames[0]
                    .sample_revision,
                7,
                "member {member}, failure {failure}"
            );
        }
    }
}

#[test]
fn four_and_five_member_groups_retire_on_schema_reset_replacement_and_disconnect() {
    for has_summary in [false, true] {
        let count = if has_summary { 5 } else { 4 };
        for member in 0..count {
            for failure in 0..10 {
                let mut model = if has_summary {
                    model_with_summary()
                } else {
                    model()
                };
                let mut candidate = frames_with_summary(8, 8);
                candidate.truncate(count);
                let mut previous = frames_with_summary(7, 7);
                previous.truncate(count);
                model.reduce_event(group(previous));
                match failure {
                    0 => {
                        candidate[member].header = None;
                        model.reduce_event(group(candidate));
                    }
                    1 => {
                        candidate[member].header.as_mut().unwrap().corrupted = true;
                        model.reduce_event(group(candidate));
                    }
                    2 => {
                        for frame in &mut candidate {
                            frame.header.as_mut().unwrap().sequence = 1;
                        }
                        model.reduce_event(group(candidate));
                    }
                    3 => {
                        candidate[member].schema = "replacement/schema".into();
                        model.reduce_event(AdapterEvent::Sample {
                            generation: ConnectionGeneration(1),
                            sample: SampleSnapshot::NdArray(candidate[member].clone()),
                        });
                    }
                    4 => {
                        model.reduce_event(AdapterEvent::ObservationInvalidated {
                            generation: ConnectionGeneration(1),
                            source: source(member),
                            kind: ObservationKind::NdArray,
                            diagnostic: None,
                        });
                    }
                    5 | 6 => {
                        let AdapterEvent::Graph {
                            generation,
                            revision,
                            mut snapshot,
                        } = graph(2)
                        else {
                            unreachable!()
                        };
                        if failure == 5 {
                            snapshot.nodes.remove(member);
                        } else {
                            snapshot.nodes[member].identity =
                                Some(NodeIdentity::new(generation, 99));
                        }
                        model.reduce_event(AdapterEvent::Graph {
                            generation,
                            revision,
                            snapshot,
                        });
                    }
                    9 => {
                        candidate[member].native_shape = vec![2, 1, 1];
                        model.reduce_event(AdapterEvent::Sample {
                            generation: ConnectionGeneration(1),
                            sample: SampleSnapshot::NdArray(candidate[member].clone()),
                        });
                    }
                    7 => {
                        model.reduce_event(AdapterEvent::Disconnected {
                            generation: ConnectionGeneration(1),
                            diagnostic: None,
                        });
                    }
                    _ => {
                        candidate[member].header.as_mut().unwrap().corrupted = true;
                        model.reduce_event(group(candidate));
                    }
                }
                assert!(
                    model.snapshot().ndarray_observation_group("wfs").is_none(),
                    "summary {has_summary}, member {member}, failure {failure}"
                );
            }
        }
    }
}

#[test]
fn discontinuous_frames_are_admitted_only_with_an_exact_current_cohort() {
    for count in [4, 5] {
        for member in 0..count {
            let mut model = if count == 5 {
                model_with_summary()
            } else {
                model()
            };
            for sequence in [7, 9] {
                let mut candidate = frames_with_summary(sequence, sequence);
                candidate.truncate(count);
                candidate[member].header.as_mut().unwrap().discontinuity = true;
                model.reduce_event(group(candidate));
                assert_eq!(
                    model
                        .snapshot()
                        .ndarray_observation_group("wfs")
                        .unwrap()
                        .frames[0]
                        .header
                        .unwrap()
                        .sequence,
                    sequence
                );
            }
            let mut older = frames_with_summary(8, 8);
            older.truncate(count);
            older[member].header.as_mut().unwrap().discontinuity = true;
            model.reduce_event(group(older));
            assert_eq!(
                model
                    .snapshot()
                    .ndarray_observation_group("wfs")
                    .unwrap()
                    .frames[0]
                    .header
                    .unwrap()
                    .sequence,
                9
            );
        }
    }
}

#[test]
fn pyramid_source_flux_pair_uses_exact_roles_and_retires_without_hiding_pixels() {
    let mut model = ClientModel::default();
    model.reduce_event(graph(1));
    for (index, role) in [(0, ViewBinding::Source), (2, ViewBinding::Flux)] {
        model.reduce_intent(ClientIntent::RequestObservation {
            observation: ObservationId::new("wfs", role),
            kind: ObservationKind::NdArray,
            source: source(index),
        });
    }
    model.reduce_event(AdapterEvent::NdArrayObservationGroupInvalidated {
        generation: ConnectionGeneration(1),
        view_id: "wfs".into(),
    });
    assert!(model.snapshot().uses_ndarray_observation_group("wfs"));
    let samples = frames(7, 7);
    let pair = vec![samples[0].clone(), samples[2].clone()];
    model.reduce_event(group(pair.clone()));
    assert_eq!(
        model
            .snapshot()
            .ndarray_observation_group("wfs")
            .unwrap()
            .frames
            .len(),
        2
    );
    let mut wrong = pair.clone();
    wrong[1].sample_revision += 1;
    wrong[1].header.as_mut().unwrap().timestamp_nanoseconds = Some(999);
    model.reduce_event(group(wrong));
    assert_eq!(
        model
            .snapshot()
            .ndarray_observation_group("wfs")
            .unwrap()
            .frames[1]
            .sample_revision,
        7
    );
    model.reduce_event(AdapterEvent::Sample {
        generation: ConnectionGeneration(1),
        sample: SampleSnapshot::NdArray(samples[0].clone()),
    });
    model.reduce_intent(ClientIntent::StopObservation {
        observation: ObservationId::new("wfs", ViewBinding::Flux),
        kind: ObservationKind::NdArray,
    });
    assert!(!model.snapshot().uses_ndarray_observation_group("wfs"));
    assert!(model.snapshot().ndarray_observation_group("wfs").is_none());
    assert!(model.snapshot().ndarray_frame(source(0)).is_some());
    assert!(ndarray_observation_group_roles([ViewBinding::Source, ViewBinding::Summary]).is_none());
    assert!(
        ndarray_observation_group_roles([
            ViewBinding::Source,
            ViewBinding::Flux,
            ViewBinding::Summary
        ])
        .is_none()
    );
}
