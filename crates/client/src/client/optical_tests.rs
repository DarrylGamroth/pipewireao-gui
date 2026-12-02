use super::*;
use crate::operator_view::{OpticalClassification as O, SourceBinding, TriggerState as T};
use std::sync::Arc;

fn frame(revision: u64, optical: Option<O>, trigger: Option<T>) -> NdArrayFrameSnapshot {
    NdArrayFrameSnapshot {
        metadata_records: Vec::new(),
        trigger_classification: trigger.map(Into::into),
        optical_classification: optical,
        acquisition: trigger.map(|_| SampleAcquisition {
            domain: [1; 16],
            generation: 1,
            sequence: revision,
        }),
        source: NodeIdentity::new(ConnectionGeneration(1), 10),
        sample_revision: revision,
        header: None,
        native_shape: vec![1],
        native_rank: 1,
        rows: 1,
        columns: 1,
        element_type: NdArrayElementType::F32Le,
        layout: NdArrayLayout::RowMajor,
        schema: "test/1".into(),
        bytes: Arc::new(SampleBytes::new(vec![0; 4])),
    }
}

fn request_selection(
    model: &mut ClientModel,
    optical: Option<O>,
    trigger: Option<T>,
) -> ObservationId {
    let id = ObservationId::new(
        format!("selected-{optical:?}-{trigger:?}"),
        ViewBinding::Source,
    );
    model.reduce_intent(ClientIntent::RequestSelectedObservation {
        observation: id.clone(),
        source: frame(1, None, None).source,
        selection: NdArraySelection {
            optical_classification: optical,
            trigger_state: trigger,
        },
        port: None,
    });
    id
}

fn publish_frame(model: &mut ClientModel, frame: NdArrayFrameSnapshot) {
    model.reduce_event(AdapterEvent::Sample {
        generation: ConnectionGeneration(1),
        sample: SampleSnapshot::NdArray(frame.clone()),
    });
    for optical in [None, Some(O::Fringed), Some(O::Unfringed)] {
        for trigger in [None, Some(T::Low), Some(T::High)] {
            let selection = NdArraySelection {
                optical_classification: optical,
                trigger_state: trigger,
            };
            if !selection.is_raw() && selection.matches_frame(&frame) {
                model.reduce_event(AdapterEvent::SelectedSample {
                    generation: ConnectionGeneration(1),
                    selection,
                    frame: frame.clone(),
                });
            }
        }
    }
}

#[test]
fn optical_and_electrical_selectors_require_their_own_matching_facts() {
    for optical in [
        None,
        Some(O::Absent),
        Some(O::Mixed),
        Some(O::Fringed),
        Some(O::Unfringed),
    ] {
        use crate::operator_view::TriggerClassification as C;
        for fact in [
            None,
            Some(C::Absent),
            Some(C::Low),
            Some(C::High),
            Some(C::Mixed),
        ] {
            let trigger = fact.and_then(C::trigger_state);
            for selected in [O::Fringed, O::Unfringed] {
                for mapping in [None, Some(T::Low), Some(T::High)] {
                    let mut frame = frame(1, optical, trigger);
                    frame.trigger_classification = fact;
                    let source = frame.source;
                    let mut snapshot = ClientSnapshot::default();
                    snapshot.ndarray_frames.insert(source, frame.clone());
                    if let Some(optical) = optical {
                        snapshot
                            .ndarray_optical_frames
                            .insert((source, optical), frame.clone());
                    }
                    if let Some(trigger) = trigger {
                        snapshot
                            .ndarray_trigger_frames
                            .insert((source, trigger), frame.clone());
                        if let Some(optical) = optical {
                            snapshot
                                .ndarray_pair_frames
                                .insert((source, Some(optical), Some(trigger)), frame.clone());
                        }
                    }
                    let binding = SourceBinding {
                        node_name: "camera".into(),
                        media_name: "pixels".into(),
                        optical_classification: Some(selected),
                        trigger_state: mapping,
                    };
                    let expected = optical == Some(selected)
                        && mapping.is_none_or(|expected| trigger == Some(expected));
                    assert_eq!(
                        snapshot
                            .ndarray_frame_for_binding(source, &binding)
                            .is_some(),
                        expected,
                        "{optical:?} {trigger:?} {selected:?} {mapping:?}"
                    );
                    let electrical = SourceBinding {
                        optical_classification: None,
                        trigger_state: trigger,
                        ..binding
                    };
                    assert!(
                        snapshot
                            .ndarray_frame_for_binding(source, &electrical)
                            .is_some()
                    );
                }
            }
        }
    }
}

#[test]
fn optical_views_retain_both_classes_without_acquisition_identity() {
    let mut model = ClientModel::default();
    model.reduce_event(super::tests::graph(1, 10, 1));
    request_selection(&mut model, Some(O::Fringed), None);
    request_selection(&mut model, Some(O::Unfringed), None);
    for (revision, optical) in [(1, O::Fringed), (2, O::Unfringed), (3, O::Mixed)] {
        publish_frame(&mut model, frame(revision, Some(optical), None));
    }
    for (optical, revision) in [(O::Fringed, 1), (O::Unfringed, 2)] {
        let binding = SourceBinding {
            node_name: "camera".into(),
            media_name: "pixels".into(),
            optical_classification: Some(optical),
            trigger_state: None,
        };
        assert_eq!(
            model
                .snapshot()
                .ndarray_frame_for_binding(frame(1, None, None).source, &binding)
                .unwrap()
                .sample_revision,
            revision
        );
    }
    model.reduce_event(AdapterEvent::ObservationInvalidated {
        generation: ConnectionGeneration(1),
        source: frame(1, None, None).source,
        kind: ObservationKind::NdArray,
        diagnostic: None,
    });
    assert!(model.snapshot().ndarray_optical_frames.is_empty());
}

#[test]
fn electrical_fact_without_optical_fact_cannot_supply_an_optical_view() {
    let mut model = ClientModel::default();
    model.reduce_event(super::tests::graph(1, 10, 1));
    request_selection(&mut model, None, Some(T::High));
    let mut sample = frame(1, None, None);
    let source = sample.source;
    sample.trigger_classification = Some(T::High.into());
    publish_frame(&mut model, sample);
    let mut binding = SourceBinding {
        node_name: "camera".into(),
        media_name: "pixels".into(),
        optical_classification: Some(O::Fringed),
        trigger_state: Some(T::High),
    };
    assert!(
        model
            .snapshot()
            .ndarray_frame_for_binding(source, &binding)
            .is_none()
    );
    binding.optical_classification = None;
    let selected = model
        .snapshot()
        .ndarray_frame_for_binding(source, &binding)
        .unwrap();
    assert_eq!(selected.trigger_state(), Some(T::High));
    binding.trigger_state = Some(T::Low);
    assert!(
        model
            .snapshot()
            .ndarray_frame_for_binding(source, &binding)
            .is_none()
    );
}

#[test]
fn paired_optical_selection_retains_last_admitted_image_across_contradictions() {
    let scenarios = [
        [
            (Some(O::Fringed), Some(T::High)),
            (Some(O::Fringed), Some(T::Low)),
            (Some(O::Unfringed), Some(T::High)),
        ],
        [
            (Some(O::Fringed), Some(T::High)),
            (Some(O::Fringed), None),
            (Some(O::Mixed), Some(T::High)),
        ],
        [
            (None, Some(T::High)),
            (Some(O::Mixed), Some(T::High)),
            (Some(O::Absent), Some(T::High)),
        ],
        [
            (Some(O::Fringed), None),
            (Some(O::Fringed), Some(T::Low)),
            (Some(O::Unfringed), Some(T::High)),
        ],
    ];
    for with_identity in [false, true] {
        for exposures in scenarios {
            let mut model = ClientModel::default();
            model.reduce_event(super::tests::graph(1, 10, 1));
            request_selection(&mut model, Some(O::Fringed), Some(T::High));
            let source = frame(1, None, None).source;
            let binding = SourceBinding {
                node_name: "camera".into(),
                media_name: "pixels".into(),
                optical_classification: Some(O::Fringed),
                trigger_state: Some(T::High),
            };
            for (index, (optical, trigger)) in exposures.into_iter().enumerate() {
                let revision = index as u64 + 1;
                let mut sample = frame(revision, optical, None);
                sample.trigger_classification = trigger.map(Into::into);
                sample.acquisition = with_identity.then_some(SampleAcquisition {
                    domain: [1; 16],
                    generation: 1,
                    sequence: revision,
                });
                publish_frame(&mut model, sample);
                assert_eq!(
                    model
                        .snapshot()
                        .ndarray_frame_for_binding(source, &binding)
                        .map(|frame| frame.sample_revision),
                    (exposures[0] == (Some(O::Fringed), Some(T::High))).then_some(1),
                    "identity={with_identity}, exposures={exposures:?}, revision={revision}"
                );
            }
            // An epoch boundary clears every historical classification, including
            // property-only history when identity first becomes available.
            let mut next_epoch = frame(4, Some(O::Fringed), Some(T::Low));
            next_epoch.acquisition.as_mut().unwrap().generation = 2;
            publish_frame(&mut model, next_epoch);
            assert!(
                model
                    .snapshot()
                    .ndarray_frame_for_binding(source, &binding)
                    .is_none()
            );
            model.reduce_event(AdapterEvent::ObservationInvalidated {
                generation: ConnectionGeneration(1),
                source,
                kind: ObservationKind::NdArray,
                diagnostic: None,
            });
            assert!(model.snapshot().ndarray_pair_frames.is_empty());
        }
    }
}

#[test]
fn electrical_facts_keep_missing_absent_and_mixed_without_selecting_low_or_high() {
    use crate::operator_view::TriggerClassification as C;
    for (fact, json, selected) in [
        (None, "null", None),
        (Some(C::Absent), "\"absent\"", None),
        (Some(C::Low), "\"low\"", Some(T::Low)),
        (Some(C::High), "\"high\"", Some(T::High)),
        (Some(C::Mixed), "\"mixed\"", None),
    ] {
        let mut sample = frame(1, None, None);
        sample.trigger_classification = fact;
        assert_eq!(sample.trigger_state(), selected);
        assert_eq!(serde_json::to_string(&fact).unwrap(), json);
        assert_eq!(serde_json::from_str::<Option<C>>(json).unwrap(), fact);
        let mut model = ClientModel::default();
        model.reduce_event(super::tests::graph(1, 10, 1));
        request_selection(&mut model, None, None);
        if let Some(selected) = selected {
            request_selection(&mut model, None, Some(selected));
        }
        publish_frame(&mut model, sample);
        let snapshot = model.snapshot();
        assert_eq!(
            snapshot
                .ndarray_frames
                .values()
                .next()
                .unwrap()
                .trigger_classification,
            fact
        );
        assert_eq!(
            snapshot.ndarray_trigger_frames.len(),
            usize::from(selected.is_some())
        );
    }
}

#[test]
fn classification_demand_retires_on_hide_remap_and_reconnect_until_matching_sample() {
    let mut model = ClientModel::default();
    model.reduce_event(super::tests::graph(1, 10, 1));
    let source = frame(1, None, None).source;
    let selection = NdArraySelection {
        optical_classification: Some(O::Fringed),
        trigger_state: Some(T::High),
    };
    let observation = request_selection(&mut model, Some(O::Fringed), Some(T::High));
    let send = |model: &mut ClientModel, revision, optical, trigger| {
        publish_frame(model, frame(revision, optical, trigger));
    };
    send(&mut model, 1, Some(O::Unfringed), Some(T::High));
    assert_eq!(
        model
            .snapshot()
            .observation(&observation, ObservationKind::NdArray)
            .unwrap()
            .state,
        ObservationState::Requested
    );
    assert!(model.snapshot().ndarray_frame(source).is_none());
    assert!(model.snapshot().ndarray_pair_frames.is_empty());
    send(&mut model, 2, Some(O::Fringed), Some(T::High));
    assert_eq!(
        model
            .snapshot()
            .observation(&observation, ObservationKind::NdArray)
            .unwrap()
            .state,
        ObservationState::Established
    );
    assert_eq!(
        model
            .snapshot()
            .ndarray_frame_selected(source, selection)
            .unwrap()
            .sample_revision,
        2
    );
    model.reduce_intent(ClientIntent::StopObservation {
        observation: observation.clone(),
        kind: ObservationKind::NdArray,
    });
    assert!(model.snapshot().ndarray_pair_frames.is_empty());
    request_selection(&mut model, Some(O::Fringed), Some(T::High));
    assert!(
        model
            .snapshot()
            .ndarray_frame_selected(source, selection)
            .is_none()
    );
    send(&mut model, 3, Some(O::Mixed), Some(T::High));
    assert!(
        model
            .snapshot()
            .ndarray_frame_selected(source, selection)
            .is_none()
    );
    send(&mut model, 4, Some(O::Fringed), Some(T::High));
    let remapped = NdArraySelection {
        trigger_state: Some(T::Low),
        ..selection
    };
    model.reduce_intent(ClientIntent::RequestSelectedObservation {
        observation: observation.clone(),
        source,
        selection: remapped,
        port: None,
    });
    assert!(model.snapshot().ndarray_pair_frames.is_empty());
    send(&mut model, 5, Some(O::Fringed), Some(T::Low));
    assert!(
        model
            .snapshot()
            .ndarray_frame_selected(source, remapped)
            .is_some()
    );
    model.reduce_event(super::tests::graph(2, 11, 1));
    assert!(model.snapshot().ndarray_pair_frames.is_empty());
    // A late event from the previous source generation cannot establish the replacement.
    send(&mut model, 6, Some(O::Fringed), Some(T::Low));
    assert!(model.snapshot().ndarray_pair_frames.is_empty());
}

#[test]
fn delayed_selected_transport_image_does_not_replace_newest_raw_image() {
    let mut model = ClientModel::default();
    model.reduce_event(super::tests::graph(1, 10, 1));
    let source = frame(1, None, None).source;
    request_selection(&mut model, None, None);
    let observation = request_selection(&mut model, Some(O::Fringed), Some(T::High));
    let selection = NdArraySelection {
        optical_classification: Some(O::Fringed),
        trigger_state: Some(T::High),
    };
    model.reduce_event(AdapterEvent::Sample {
        generation: ConnectionGeneration(1),
        sample: SampleSnapshot::NdArray(frame(100, Some(O::Fringed), Some(T::High))),
    });
    assert!(
        model
            .snapshot()
            .ndarray_frame_selected(source, selection)
            .is_none()
    );
    model.reduce_event(AdapterEvent::SelectedSample {
        generation: ConnectionGeneration(1),
        selection,
        frame: frame(90, Some(O::Fringed), Some(T::High)),
    });
    assert_eq!(
        model
            .snapshot()
            .ndarray_frame(source)
            .unwrap()
            .sample_revision,
        100
    );
    assert_eq!(
        model
            .snapshot()
            .ndarray_frame_selected(source, selection)
            .unwrap()
            .sample_revision,
        90
    );
    assert_eq!(
        model
            .snapshot()
            .observation(&observation, ObservationKind::NdArray)
            .unwrap()
            .state,
        ObservationState::Established
    );
    model.reduce_event(AdapterEvent::Sample {
        generation: ConnectionGeneration(1),
        sample: SampleSnapshot::NdArray(frame(105, Some(O::Fringed), Some(T::High))),
    });
    assert_eq!(
        model
            .snapshot()
            .ndarray_frame_selected(source, selection)
            .unwrap()
            .sample_revision,
        90
    );
    model.reduce_event(AdapterEvent::SelectedSample {
        generation: ConnectionGeneration(1),
        selection,
        frame: frame(95, Some(O::Fringed), Some(T::High)),
    });
    assert_eq!(
        model
            .snapshot()
            .ndarray_frame_selected(source, selection)
            .unwrap()
            .sample_revision,
        95
    );
    assert_eq!(
        model
            .snapshot()
            .ndarray_frame(source)
            .unwrap()
            .sample_revision,
        105
    );
    // An inactive route and a frame that contradicts its route cannot seed a cache.
    let inactive = NdArraySelection {
        optical_classification: Some(O::Fringed),
        trigger_state: Some(T::Low),
    };
    model.reduce_event(AdapterEvent::SelectedSample {
        generation: ConnectionGeneration(1),
        selection: inactive,
        frame: frame(101, Some(O::Fringed), Some(T::Low)),
    });
    model.reduce_event(AdapterEvent::SelectedSample {
        generation: ConnectionGeneration(1),
        selection,
        frame: frame(102, Some(O::Unfringed), Some(T::High)),
    });
    assert!(
        model
            .snapshot()
            .ndarray_frame_selected(source, inactive)
            .is_none()
    );
    assert_eq!(
        model
            .snapshot()
            .ndarray_frame_selected(source, selection)
            .unwrap()
            .sample_revision,
        95
    );
}

#[test]
fn selected_epoch_cannot_roll_back_current_raw_epoch_and_filtered_only_epochs_advance() {
    let mut model = ClientModel::default();
    model.reduce_event(super::tests::graph(1, 10, 1));
    let source = frame(1, None, None).source;
    let raw = request_selection(&mut model, None, None);
    request_selection(&mut model, Some(O::Fringed), Some(T::High));
    request_selection(&mut model, Some(O::Unfringed), Some(T::Low));
    let selected = NdArraySelection {
        optical_classification: Some(O::Fringed),
        trigger_state: Some(T::High),
    };
    let peer = NdArraySelection {
        optical_classification: Some(O::Unfringed),
        trigger_state: Some(T::Low),
    };
    let mut raw_frame = frame(100, Some(O::Fringed), Some(T::High));
    raw_frame.acquisition.as_mut().unwrap().generation = 2;
    model.reduce_event(AdapterEvent::Sample {
        generation: ConnectionGeneration(1),
        sample: SampleSnapshot::NdArray(raw_frame.clone()),
    });
    let mut peer_frame = raw_frame.clone();
    peer_frame.optical_classification = Some(O::Unfringed);
    peer_frame.trigger_classification = Some(T::Low.into());
    model.reduce_event(AdapterEvent::SelectedSample {
        generation: ConnectionGeneration(1),
        selection: peer,
        frame: peer_frame,
    });
    // Browser arrival ordering may be newer even though this physical epoch is retired.
    model.reduce_event(AdapterEvent::SelectedSample {
        generation: ConnectionGeneration(1),
        selection: selected,
        frame: frame(101, Some(O::Fringed), Some(T::High)),
    });
    assert!(
        model
            .snapshot()
            .ndarray_frame_selected(source, selected)
            .is_none()
    );
    assert_eq!(
        model
            .snapshot()
            .ndarray_frame_selected(source, peer)
            .unwrap()
            .acquisition
            .unwrap()
            .generation,
        2
    );
    raw_frame.sample_revision = 102;
    model.reduce_event(AdapterEvent::SelectedSample {
        generation: ConnectionGeneration(1),
        selection: selected,
        frame: raw_frame.clone(),
    });
    assert_eq!(
        model
            .snapshot()
            .ndarray_frame_selected(source, selected)
            .unwrap()
            .acquisition
            .unwrap()
            .generation,
        2
    );
    // Without a raw interest, the adapter's source-order guard supplies epoch progression.
    model.reduce_intent(ClientIntent::StopObservation {
        observation: raw,
        kind: ObservationKind::NdArray,
    });
    raw_frame.sample_revision = 103;
    raw_frame.acquisition.as_mut().unwrap().domain = [3; 16];
    model.reduce_event(AdapterEvent::SelectedSample {
        generation: ConnectionGeneration(1),
        selection: selected,
        frame: raw_frame,
    });
    assert_eq!(
        model
            .snapshot()
            .ndarray_frame_selected(source, selected)
            .unwrap()
            .acquisition
            .unwrap()
            .domain,
        [3; 16]
    );
    assert!(
        model
            .snapshot()
            .ndarray_frame_selected(source, peer)
            .is_none()
    );
}

#[test]
fn selector_replacement_waits_for_successful_stop_before_submitting_new_route() {
    let mut model = ClientModel::default();
    let mut graph = super::tests::graph(1, 10, 1);
    if let AdapterEvent::Graph { snapshot, .. } = &mut graph {
        let mut replacement = snapshot.nodes[0].clone();
        replacement.identity = Some(NodeIdentity::new(ConnectionGeneration(1), 11));
        replacement.name = "other-source".into();
        snapshot.nodes.push(replacement);
    }
    model.reduce_event(graph);
    let source = frame(1, None, None).source;
    let observation = ObservationId::new("same-view", ViewBinding::Source);
    let request = |selection| ClientIntent::RequestSelectedObservation {
        observation: observation.clone(),
        source,
        selection,
        port: None,
    };
    let raw = NdArraySelection::default();
    let first = NdArraySelection {
        optical_classification: Some(O::Fringed),
        trigger_state: None,
    };
    let second = NdArraySelection {
        optical_classification: Some(O::Unfringed),
        trigger_state: Some(T::Low),
    };
    assert!(matches!(
        model.reduce_intent(request(raw)).as_slice(),
        [AdapterRequest::RequestObservation { .. }]
    ));
    for selection in [first, second, raw] {
        let stop = model.reduce_intent(request(selection));
        assert!(matches!(
            stop.as_slice(),
            [AdapterRequest::StopObservation { .. }]
        ));
        model.adapter_submission_failed(&stop[0], "queue full");
        assert!(
            model
                .reconcile_observations()
                .iter()
                .all(|request| matches!(request, AdapterRequest::StopObservation { .. }))
        );
        // Repeated panel requests cannot cancel the pending stop barrier.
        assert!(matches!(
            model.reduce_intent(request(selection)).as_slice(),
            [AdapterRequest::StopObservation { .. }]
        ));
        model.adapter_submission_succeeded(&stop[0]);
        let replacement = model.reconcile_observations();
        if selection.is_raw() {
            assert!(matches!(
                replacement.as_slice(),
                [AdapterRequest::RequestObservation { .. }]
            ));
        } else {
            assert!(
                matches!(replacement.as_slice(), [AdapterRequest::RequestSelectedObservation { selection: current, .. }] if *current == selection)
            );
        }
    }
    let replacement_source = NodeIdentity::new(ConnectionGeneration(1), 11);
    let stop = model.reduce_intent(ClientIntent::RequestObservation {
        observation: observation.clone(),
        kind: ObservationKind::NdArray,
        source: replacement_source,
    });
    assert!(matches!(
        stop.as_slice(),
        [AdapterRequest::StopObservation { .. }]
    ));
    model.adapter_submission_succeeded(&stop[0]);
    assert!(
        matches!(model.reconcile_observations().as_slice(), [AdapterRequest::RequestObservation { source, .. }] if *source == replacement_source)
    );
}

#[test]
fn route_failure_preserves_other_selections_and_raw_failure_preserves_classified_progress() {
    let mut model = ClientModel::default();
    model.reduce_event(super::tests::graph(1, 10, 1));
    let source = frame(1, None, None).source;
    let raw = request_selection(&mut model, None, None);
    let high = request_selection(&mut model, Some(O::Fringed), Some(T::High));
    let low = request_selection(&mut model, None, Some(T::Low));
    publish_frame(&mut model, frame(1, Some(O::Fringed), Some(T::High)));
    publish_frame(&mut model, frame(2, Some(O::Unfringed), Some(T::Low)));
    let selected = NdArraySelection {
        optical_classification: Some(O::Fringed),
        trigger_state: Some(T::High),
    };
    let failed = |selection| AdapterEvent::ObservationSelectionInvalidated {
        generation: ConnectionGeneration(1),
        source,
        kind: ObservationKind::NdArray,
        selection,
        diagnostic: None,
    };
    model.reduce_event(failed(selected));
    assert!(
        model
            .snapshot()
            .ndarray_frame_selected(source, selected)
            .is_none()
    );
    assert!(model.snapshot().ndarray_frame(source).is_some());
    assert!(
        model
            .snapshot()
            .ndarray_frame_for(source, Some(T::Low))
            .is_some()
    );
    assert_eq!(
        model
            .snapshot()
            .observation(&high, ObservationKind::NdArray)
            .unwrap()
            .state,
        ObservationState::Stale
    );
    assert_eq!(
        model
            .snapshot()
            .observation(&raw, ObservationKind::NdArray)
            .unwrap()
            .state,
        ObservationState::Established
    );
    assert_eq!(
        model
            .snapshot()
            .observation(&low, ObservationKind::NdArray)
            .unwrap()
            .state,
        ObservationState::Established
    );
    model.reduce_event(failed(NdArraySelection::default()));
    assert!(model.snapshot().ndarray_frame(source).is_none());
    assert!(
        model
            .snapshot()
            .ndarray_frame_for(source, Some(T::Low))
            .is_some()
    );
    model.reduce_event(AdapterEvent::SelectedSample {
        generation: ConnectionGeneration(1),
        selection: selected,
        frame: frame(3, Some(O::Fringed), Some(T::High)),
    });
    assert!(
        model
            .snapshot()
            .ndarray_frame_selected(source, selected)
            .is_some()
    );
    assert_eq!(
        model
            .snapshot()
            .observation(&raw, ObservationKind::NdArray)
            .unwrap()
            .state,
        ObservationState::Stale
    );
}
