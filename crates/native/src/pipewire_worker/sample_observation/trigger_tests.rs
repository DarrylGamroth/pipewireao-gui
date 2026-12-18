use super::*;
use pipewireao_gui::{client::SampleAcquisition, operator_view::TriggerState};

fn acquisition(generation: u64, sequence: u64) -> SampleAcquisition {
    SampleAcquisition {
        domain: [1; 16],
        generation,
        sequence,
    }
}

#[test]
fn batch_keeps_both_electrical_states_and_newest_unclassified_frame_in_order() {
    let mut frames = [
        None, None, None, None, None, None, None, None, None, None, None, None,
    ];
    for (order, state) in [
        (1, Some(TriggerState::High)),
        (2, Some(TriggerState::Low)),
        (7, Some(TriggerState::High)),
        (10, None),
    ] {
        keep_class_frame(
            &mut frames,
            order,
            sample_class(state, None),
            (order, state),
        );
    }
    assert_eq!(
        take_class_frame(&mut frames),
        Some((2, Some(TriggerState::Low)))
    );
    assert_eq!(
        take_class_frame(&mut frames),
        Some((7, Some(TriggerState::High)))
    );
    assert_eq!(take_class_frame(&mut frames), Some((10, None)));
    assert!(take_class_frame(&mut frames).is_none());
}

fn capture() -> SampleCapture {
    SampleCapture {
        accepted_classes: 0,
        selection_mask: Arc::new(std::sync::atomic::AtomicU16::new(0x1ff)),
        acquisition: None,
        kind: ObservationKind::NdArray,
        sample_revision: 0,
        format: SampleFormat::None,
        diagnostic: Arc::new(Mutex::new(None)),
        stream_node_id: Arc::new(std::sync::atomic::AtomicU32::new(1)),
        streaming: Arc::new(std::sync::atomic::AtomicBool::new(true)),
        failed: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        pool: Some(
            SampleBufferPool::with_buffer_count(4, 1024, NDARRAY_SAMPLE_BUFFER_COUNT).unwrap(),
        ),
        captured: Arc::new(crossbeam_queue::ArrayQueue::new(4)),
        accept_frame: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        collect_group: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        last_header: None,
    }
}

#[test]
fn epoch_changes_clear_phase_history_even_without_accepting_a_frame() {
    let mut capture = capture();
    let pool = capture.pool.as_ref().unwrap().clone();
    observe_acquisition(&mut capture, Some(acquisition(1, 1)));
    assert!(matches!(
        capture.captured.pop(),
        Some(CapturedSample::AcquisitionBoundary)
    ));
    // Sequence gaps and the opposite phase do not invent or reset an epoch.
    observe_acquisition(&mut capture, Some(acquisition(1, 99)));
    assert!(capture.captured.is_empty());
    observe_acquisition(&mut capture, Some(acquisition(2, 1)));
    assert!(matches!(
        capture.captured.pop(),
        Some(CapturedSample::AcquisitionBoundary)
    ));
    let mut changed_domain = acquisition(2, 2);
    changed_domain.domain = [2; 16];
    observe_acquisition(&mut capture, Some(changed_domain));
    assert!(matches!(
        capture.captured.pop(),
        Some(CapturedSample::AcquisitionBoundary)
    ));
    observe_acquisition(&mut capture, None);
    assert!(matches!(
        capture.captured.pop(),
        Some(CapturedSample::AcquisitionBoundary)
    ));
    assert!(!capture.accept_frame.load(Ordering::Acquire));
    assert!(Arc::ptr_eq(capture.pool.as_ref().unwrap(), &pool));
    assert_eq!(pool.available.len(), NDARRAY_SAMPLE_BUFFER_COUNT);
}

fn frame(
    pool: &Arc<SampleBufferPool>,
    sequence: u64,
    trigger: Option<TriggerState>,
) -> NdArrayFrameSnapshot {
    NdArrayFrameSnapshot {
        metadata_records: Vec::new(),
        trigger_classification: trigger.map(Into::into),
        optical_classification: None,
        node_id: 1,
        acquisition: Some(acquisition(1, sequence)),
        sample_revision: sequence,
        header: None,
        native_shape: vec![1],
        native_rank: 1,
        rows: 1,
        columns: 1,
        element_type: spa::param::format::ElementType::F32Le,
        layout: spa::param::format::NdArrayLayout::RowMajor,
        schema: "test/flux/1".into(),
        bytes: Arc::new(ReusableBytes {
            bytes: pool.acquire().unwrap(),
            pool: Some(Arc::clone(pool)),
        }),
    }
}

#[test]
fn retention_keeps_only_requested_selectors_and_releases_retired_interests() {
    use pipewireao_gui::operator_view::{OpticalClassification as O, TriggerState as T};
    let pool = SampleBufferPool::with_buffer_count(4, 1024, 12).unwrap();
    let mut samples = LatestSamples::default();
    let selected = NdArraySelection {
        optical_classification: Some(O::Fringed),
        trigger_state: Some(T::High),
    };
    samples.set_ndarray_interests([(1, 1 | selected.mask_bit())].into());
    let mut matching = frame(&pool, 1, Some(T::High));
    matching.optical_classification = Some(O::Fringed);
    samples.replace_ndarray_frame(1, matching);
    for revision in 2..=20 {
        let mut contradictory = frame(&pool, revision, Some(T::Low));
        contradictory.optical_classification = Some(O::Unfringed);
        samples.replace_ndarray_frame(1, contradictory);
    }
    let snapshot = samples.poll_snapshot();
    assert_eq!(snapshot.ndarray_frames[&1].sample_revision, 20);
    assert_eq!(
        snapshot
            .ndarray_frame_selected(1, selected)
            .unwrap()
            .sample_revision,
        1
    );
    assert_eq!(snapshot.ndarray_pair_frames.len(), 1);
    assert!(snapshot.ndarray_trigger_frames.is_empty());
    assert!(snapshot.ndarray_optical_frames.is_empty());
    drop(snapshot);
    samples.set_ndarray_interests([(1, 1)].into());
    assert!(samples.poll_snapshot().ndarray_pair_frames.is_empty());
    // Reopening a selector while its source stalls cannot recover retired history.
    samples.set_ndarray_interests([(1, selected.mask_bit())].into());
    let reopened = samples.poll_snapshot();
    assert!(reopened.ndarray_frames.is_empty());
    assert!(reopened.ndarray_frame_selected(1, selected).is_none());
    samples.replace_ndarray_frame(1, frame(&pool, 21, Some(T::High)));
    assert!(
        samples
            .poll_snapshot()
            .ndarray_frame_selected(1, selected)
            .is_none()
    );
    let mut fresh = frame(&pool, 22, Some(T::High));
    fresh.optical_classification = Some(O::Fringed);
    samples.replace_ndarray_frame(1, fresh);
    assert_eq!(
        samples
            .poll_snapshot()
            .ndarray_frame_selected(1, selected)
            .unwrap()
            .sample_revision,
        22
    );
    samples.set_ndarray_interests(HashMap::new());
    let stopped = samples.poll_snapshot();
    assert!(stopped.ndarray_pair_frames.is_empty());
    assert!(stopped.ndarray_frames.is_empty());
}

#[test]
fn independent_trigger_admission_prevents_cross_callback_cadence_aliasing() {
    let admit = |capture: &mut SampleCapture, state: Option<TriggerState>| {
        admit_class_frame(capture, sample_class(state, None))
    };
    let mut capture = capture();
    let high = Some(TriggerState::High);
    let low = Some(TriggerState::Low);
    capture.accept_frame.store(true, Ordering::Release);
    assert!(admit(&mut capture, high));
    assert!(!capture.accept_frame.load(Ordering::Acquire));
    assert!(admit(&mut capture, low));
    assert!(!admit(&mut capture, high));
    assert!(!admit(&mut capture, low));
    assert!(!admit(&mut capture, None));
    capture.accept_frame.store(true, Ordering::Release);
    assert!(admit(&mut capture, high));
    assert!(admit(&mut capture, low));
    observe_acquisition(&mut capture, Some(acquisition(2, 1)));
    assert!(admit(&mut capture, low));
}

#[test]
fn optical_classes_survive_batches_without_electrical_trigger_identity() {
    use pipewireao_gui::operator_view::OpticalClassification as O;
    let mut frames = [
        None, None, None, None, None, None, None, None, None, None, None, None,
    ];
    for (order, optical) in [
        (1, O::Fringed),
        (2, O::Unfringed),
        (3, O::Fringed),
        (4, O::Mixed),
    ] {
        keep_class_frame(
            &mut frames,
            order,
            sample_class(None, Some(optical)),
            (order, optical),
        );
    }
    assert_eq!(take_class_frame(&mut frames), Some((2, O::Unfringed)));
    assert_eq!(take_class_frame(&mut frames), Some((3, O::Fringed)));
    assert_eq!(take_class_frame(&mut frames), Some((4, O::Mixed)));
    assert!(take_class_frame(&mut frames).is_none());
    let mut capture = capture();
    capture.accept_frame.store(true, Ordering::Release);
    assert!(admit_class_frame(
        &mut capture,
        sample_class(None, Some(O::Fringed))
    ));
    assert!(admit_class_frame(
        &mut capture,
        sample_class(None, Some(O::Unfringed))
    ));
    assert!(!admit_class_frame(
        &mut capture,
        sample_class(None, Some(O::Fringed))
    ));
}

#[test]
fn record_contract_distinguishes_unavailable_absent_and_invalid_optical() {
    let mut header: spa::sys::spa_meta_header = unsafe { std::mem::zeroed() };
    let mut optical = spa::sys::spa_meta_optical_chopping {
        flags: 0,
        classification: 0,
    };
    let metas = [
        spa::sys::spa_meta {
            type_: spa::sys::SPA_META_Header,
            size: 32,
            data: std::ptr::from_mut(&mut header).cast(),
        },
        spa::sys::spa_meta {
            type_: spa::sys::SPA_META_OpticalChopping,
            size: 8,
            data: std::ptr::from_mut(&mut optical).cast(),
        },
    ];
    assert!(unsafe { metadata::sample_metadata(&[]) }.is_err());
    assert_eq!(
        unsafe { metadata::sample_metadata(&metas) }
            .unwrap()
            .optical_classification,
        None
    );
    unsafe {
        (*metas[1].data.cast::<spa::sys::spa_meta_optical_chopping>()).flags =
            spa::sys::SPA_META_RECORD_VALID;
    }
    assert_eq!(
        unsafe { metadata::sample_metadata(&metas) }
            .unwrap()
            .optical_classification,
        Some(pipewireao_gui::operator_view::OpticalClassification::Absent)
    );
    unsafe {
        (*metas[1].data.cast::<spa::sys::spa_meta_optical_chopping>()).classification = 99;
    }
    assert!(unsafe { metadata::sample_metadata(&metas) }.is_err());
    assert!(unsafe { metadata::sample_metadata(&[metas[0], metas[0]]) }.is_err());
}

#[test]
fn callback_batch_preserves_matching_pair_before_contradictory_exposures() {
    use pipewireao_gui::operator_view::{OpticalClassification as O, TriggerState as T};
    for exposures in [
        [
            (Some(O::Fringed), Some(T::High)),
            (Some(O::Fringed), Some(T::Low)),
            (Some(O::Unfringed), Some(T::High)),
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
    ] {
        let mut frames = [
            None, None, None, None, None, None, None, None, None, None, None, None,
        ];
        for (index, (optical, trigger)) in exposures.into_iter().enumerate() {
            let order = index as u64 + 1;
            keep_class_frame(&mut frames, order, sample_class(trigger, optical), order);
        }
        retain_class_frames(&mut frames, 0x1ff);
        if exposures[0] == (Some(O::Fringed), Some(T::High)) {
            assert_eq!(take_class_frame(&mut frames), Some(1));
        }
        let mut last = None;
        while let Some(order) = take_class_frame(&mut frames) {
            last = Some(order);
        }
        assert_eq!(last, Some(3));
    }
}

#[test]
fn batch_retains_latest_union_of_requested_raw_optical_electrical_and_pairs() {
    let mut frames = [
        None, None, None, None, None, None, None, None, None, None, None, None,
    ];
    // Latest optical images have a different trigger from the latest electrical ones.
    for (class, order) in [
        (0, 9),
        (1, 3),
        (2, 2),
        (3, 8),
        (4, 4),
        (5, 5),
        (6, 7),
        (7, 6),
        (8, 1),
    ] {
        keep_class_frame(&mut frames, order, class, class);
    }
    retain_class_frames(&mut frames, 0x1ff);
    let mut retained = Vec::new();
    while let Some(class) = take_class_frame(&mut frames) {
        retained.push(class);
    }
    assert_eq!(retained, vec![8, 4, 5, 7, 6, 3, 0]);
}

#[test]
fn independent_identity_is_independent_of_publication_and_classifications() {
    for optical in 0u32..=3 {
        for trigger in [None, Some(0u32), Some(1), Some(2), Some(3)] {
            let mut header: spa::sys::spa_meta_header = unsafe { std::mem::zeroed() };
            header.seq = 7;
            header.pts = 123;
            let mut identity = spa::sys::spa_meta_acquisition_identity {
                flags: spa::sys::SPA_META_RECORD_VALID,
                reserved: 0,
                domain: [1; 16],
                generation: u64::MAX,
                sequence: u64::MAX - 1,
            };
            let mut optical = spa::sys::spa_meta_optical_chopping {
                flags: spa::sys::SPA_META_RECORD_VALID,
                classification: optical,
            };
            let mut electrical = spa::sys::spa_meta_electrical_trigger {
                flags: spa::sys::SPA_META_RECORD_VALID,
                classification: trigger.unwrap_or(0),
            };
            let mut metas = vec![
                spa::sys::spa_meta {
                    type_: spa::sys::SPA_META_Header,
                    size: 32,
                    data: std::ptr::from_mut(&mut header).cast(),
                },
                spa::sys::spa_meta {
                    type_: spa::sys::SPA_META_AcquisitionIdentity,
                    size: 40,
                    data: std::ptr::from_mut(&mut identity).cast(),
                },
                spa::sys::spa_meta {
                    type_: spa::sys::SPA_META_OpticalChopping,
                    size: 8,
                    data: std::ptr::from_mut(&mut optical).cast(),
                },
            ];
            if trigger.is_some() {
                metas.push(spa::sys::spa_meta {
                    type_: spa::sys::SPA_META_ElectricalTrigger,
                    size: 8,
                    data: std::ptr::from_mut(&mut electrical).cast(),
                });
            }
            let result = unsafe { metadata::sample_metadata(&metas) }.unwrap();
            assert_eq!(result.acquisition.unwrap().sequence, u64::MAX - 1);
            assert_eq!(result.acquisition.unwrap().generation, u64::MAX);
            assert!(result.optical_classification.is_some());
            assert_eq!(result.trigger_classification.is_some(), trigger.is_some());
        }
    }
    let retired = spa::sys::spa_meta {
        type_: 13,
        size: 0,
        data: std::ptr::null_mut(),
    };
    assert!(unsafe { metadata::sample_metadata(&[retired]) }.is_err());
}

#[test]
fn callback_owned_records_preserve_reference_timestamp_and_opaque_bytes_after_reuse() {
    use spa::sys as s;
    let mut header: s::spa_meta_header = unsafe { std::mem::zeroed() };
    let mut reference = s::spa_meta_reference_timestamp {
        clock: s::SPA_META_CLOCK_TAI,
        reserved: 0,
        timestamp_nsec: u64::MAX - 1,
        duration_nsec: u64::MAX,
    };
    let mut opaque = [u64::MAX];
    let mut busy = [7u64];
    let raw = [
        s::spa_meta {
            type_: s::SPA_META_Header,
            size: 32,
            data: std::ptr::from_mut(&mut header).cast(),
        },
        s::spa_meta {
            type_: s::SPA_META_ReferenceTimestamp,
            size: 24,
            data: std::ptr::from_mut(&mut reference).cast(),
        },
        s::spa_meta {
            type_: 0x3fe,
            size: 8,
            data: opaque.as_mut_ptr().cast(),
        },
        s::spa_meta {
            type_: s::SPA_META_Busy,
            size: 8,
            data: busy.as_mut_ptr().cast(),
        },
    ];
    let owned = {
        let records = unsafe { spa::buffer::meta::MetadataRecords::from_raw(&raw, &[]) }.unwrap();
        metadata::CapturedMetadata::copy_from(records)
    };
    unsafe {
        std::ptr::write_bytes(raw[1].data, 0, 24);
        *raw[2].data.cast::<u64>() = 0;
    }
    let owned = owned.into_owned();
    assert_eq!(owned.len(), 3);
    assert_eq!(owned[2].bytes, u64::MAX.to_ne_bytes());
    assert_eq!(owned[2].validity, None);
    assert!(owned[1].fields.contains(&("Clock".into(), "TAI".into())));
    assert!(
        owned[1]
            .fields
            .contains(&("Timestamp (ns)".into(), (u64::MAX - 1).to_string()))
    );
    assert!(
        !owned[1]
            .fields
            .iter()
            .any(|(name, _)| name == "Reference duration (ns)")
    );
    let json = serde_json::to_string(&owned).unwrap();
    assert!(json.contains("\"18446744073709551614\""));
    assert_eq!(
        owned[1].timing,
        Some(pipewireao_gui::client::SampleTiming::Reference {
            clock: pipewireao_gui::client::SampleClock::Tai,
            timestamp_nanoseconds: (u64::MAX - 1).to_string(),
            duration_nanoseconds: None,
        })
    );
}

#[test]
fn owned_timing_keeps_exposure_flags_signed_start_and_reference_sentinels() {
    use pipewireao_gui::client::{SampleClock, SampleTiming, validate_sample_metadata_records};
    use spa::sys as s;
    for (flags, clock, start, duration, expected) in [
        (
            s::SPA_META_EXPOSURE_START_VALID,
            s::SPA_META_CLOCK_MODEL,
            i64::MIN,
            0,
            Some(SampleTiming::Exposure {
                clock: SampleClock::Model,
                start_nanoseconds: Some(i64::MIN.to_string()),
                duration_nanoseconds: None,
            }),
        ),
        (
            s::SPA_META_EXPOSURE_DURATION_VALID,
            0,
            0,
            u64::MAX,
            Some(SampleTiming::Exposure {
                clock: SampleClock::Unavailable,
                start_nanoseconds: None,
                duration_nanoseconds: Some(u64::MAX.to_string()),
            }),
        ),
        (
            3,
            s::SPA_META_CLOCK_MONOTONIC,
            i64::MAX,
            1,
            Some(SampleTiming::Exposure {
                clock: SampleClock::Monotonic,
                start_nanoseconds: Some(i64::MAX.to_string()),
                duration_nanoseconds: Some("1".into()),
            }),
        ),
        (0, 0, 0, 0, None),
    ] {
        let mut exposure = s::spa_meta_exposure_timing {
            flags,
            clock,
            start_nsec: start,
            duration_nsec: duration,
        };
        let raw = [s::spa_meta {
            type_: s::SPA_META_ExposureTiming,
            size: 24,
            data: std::ptr::from_mut(&mut exposure).cast(),
        }];
        let records = unsafe { spa::buffer::meta::MetadataRecords::from_raw(&raw, &[]) }.unwrap();
        let captured = metadata::CapturedMetadata::copy_from(records);
        unsafe {
            std::ptr::write_bytes(raw[0].data, 0, 24);
        }
        let owned = captured.into_owned();
        assert_eq!(owned[0].timing, expected);
        assert!(validate_sample_metadata_records(&owned).is_ok());
    }
    for (clock, timestamp, duration, valid) in [
        (s::SPA_META_CLOCK_REALTIME, 0, 0, true),
        (s::SPA_META_CLOCK_TAI, u64::MAX - 1, u64::MAX - 1, true),
        (s::SPA_META_CLOCK_TAI, 1, u64::MAX, true),
        (0, 0, 0, false),
    ] {
        let mut reference = s::spa_meta_reference_timestamp {
            clock,
            reserved: 0,
            timestamp_nsec: timestamp,
            duration_nsec: duration,
        };
        let raw = [s::spa_meta {
            type_: s::SPA_META_ReferenceTimestamp,
            size: 24,
            data: std::ptr::from_mut(&mut reference).cast(),
        }];
        let records = unsafe { spa::buffer::meta::MetadataRecords::from_raw(&raw, &[]) }.unwrap();
        let owned = metadata::owned_records(records);
        assert_eq!(owned[0].timing.is_some(), valid);
        assert!(validate_sample_metadata_records(&owned).is_ok());
        if let Some(SampleTiming::Reference {
            duration_nanoseconds,
            ..
        }) = &owned[0].timing
        {
            assert_eq!(
                *duration_nanoseconds,
                (duration != u64::MAX).then(|| duration.to_string())
            );
        }
        reference.timestamp_nsec = u64::MAX;
        assert!(unsafe { spa::buffer::meta::MetadataRecords::from_raw(&raw, &[]) }.is_err());
        assert_eq!(reference.timestamp_nsec, u64::MAX);
    }
}

#[test]
fn cold_header_clock_labels_do_not_supply_reference_timestamp() {
    let mut records = vec![pipewireao_gui::client::SampleMetadataRecord {
        timing: None,
        type_id: spa::sys::SPA_META_Header,
        name: "Header".into(),
        validity: Some(true),
        fields: vec![("Presentation clock".into(), "unavailable".into())],
        bytes: vec![0; 32],
    }];
    let properties = [("pipewireao.header.pts.clock".into(), "model".into())].into();
    metadata::label_header_timeline(&mut records, Some(&properties));
    assert!(
        records[0]
            .fields
            .contains(&("Presentation clock".into(), "model".into()))
    );
    assert_eq!(records[0].bytes, vec![0; 32]);
    metadata::label_header_timeline(&mut records, None);
    assert!(
        records[0]
            .fields
            .contains(&("Presentation clock".into(), "unavailable".into()))
    );
}

#[test]
fn group_only_capture_admits_raw_without_standalone_selectors() {
    let mut capture = capture();
    capture.selection_mask.store(0, Ordering::Release);
    capture.collect_group.store(true, Ordering::Release);
    capture.accept_frame.store(true, Ordering::Release);
    assert!(admit_class_frame(&mut capture, sample_class(None, None)));
    assert!(!admit_class_frame(
        &mut capture,
        sample_class(Some(TriggerState::High), None)
    ));
    capture.collect_group.store(false, Ordering::Release);
    capture.accept_frame.store(true, Ordering::Release);
    assert!(!admit_class_frame(&mut capture, sample_class(None, None)));
}

#[test]
fn rare_pair_does_not_consume_newest_raw_winner_in_same_callback() {
    use pipewireao_gui::operator_view::OpticalClassification as O;
    let selected = NdArraySelection {
        optical_classification: Some(O::Fringed),
        trigger_state: Some(TriggerState::High),
    }
    .mask_bit();
    let mut capture = capture();
    capture
        .selection_mask
        .store(1 | selected, Ordering::Release);
    capture.accept_frame.store(true, Ordering::Release);
    let mut frames = std::array::from_fn(|_| None);
    let rare = sample_class(Some(TriggerState::High), Some(O::Fringed));
    let raw = sample_class(None, None);
    keep_class_frame(&mut frames, 1, rare, (1, rare));
    keep_class_frame(&mut frames, 100, raw, (100, raw));
    let masks = class_request_masks(&frames, 1 | selected);
    retain_class_frames(&mut frames, 1 | selected);
    assert_eq!(masks[rare], selected);
    assert_eq!(masks[raw], 1);
    let mut admitted = Vec::new();
    while let Some((revision, class)) = take_class_frame(&mut frames) {
        if admit_selected_frame(&mut capture, masks[class]) {
            admitted.push(revision);
        }
    }
    assert_eq!(admitted, vec![1, 100]);
}

#[test]
fn raw_telemetry_retains_only_unpolled_samples_from_the_current_epoch() {
    use pipewireao_gui::client::{
        ConnectionGeneration, NodeIdentity, ObservationHistory, SampleHeader,
    };
    let pool = SampleBufferPool::with_prepared_limit(4, 1024, true).unwrap();
    assert!(pool.available.len() >= TELEMETRY_BATCH);
    let mut samples = LatestSamples::default();
    samples.set_ndarray_interests([(1, 1)].into());
    let measurement = |sequence, generation| {
        let mut f = frame(&pool, sequence, None);
        f.acquisition = Some(acquisition(generation, sequence));
        f.header = Some(SampleHeader {
            sequence,
            flags: 0,
            offset: 0,
            timestamp_nanoseconds: Some(sequence as i64 * 100),
            discontinuity: sequence == 3,
            corrupted: false,
        });
        f
    };
    for i in 1..=4 {
        samples.replace_ndarray_frame(1, measurement(i, 1));
    }
    let mut poll = samples.poll_snapshot();
    let source = NodeIdentity::with_object_serial(ConnectionGeneration(7), 1, Some(9));
    let live = crate::native_adapter::raw_snapshot(
        source,
        poll.ndarray_frames.remove(&1).unwrap(),
        poll.ndarray_history.remove(&1),
    );
    assert_eq!(live.header.unwrap().sequence, 4);
    let mut ring = ObservationHistory::default();
    ring.push(&live);
    let prefix = ring.before(&live, None);
    let seqs = prefix
        .as_chunks::<21>()
        .0
        .iter()
        .map(|row| u64::from_le_bytes(row[..8].try_into().unwrap()))
        .collect::<Vec<_>>();
    assert_eq!(seqs, [1, 2, 3]);
    assert_eq!(prefix[2 * 21 + 16], 1);
    let recorded = ring.read(&live, &mut pipewireao_gui::client::HistoryReader::new(true));
    assert_eq!(recorded.len(), 3 * 29);
    assert_eq!(recorded[17..25], 1u64.to_le_bytes());
    assert!(samples.poll_snapshot().ndarray_history.is_empty());
    // A re-published group revision does not become a new measurement.
    samples.replace_ndarray_frame(1, measurement(4, 1));
    samples.replace_ndarray_frame(1, measurement(5, 1));
    assert!(samples.poll_snapshot().ndarray_history.is_empty());
    for (sequence, generation) in [(6, 1), (7, 1), (8, 2), (9, 2)] {
        samples.replace_ndarray_frame(1, measurement(sequence, generation));
    }
    let poll = samples.poll_snapshot();
    assert_eq!(poll.ndarray_history[&1].len(), 29);
    assert_eq!(poll.ndarray_history[&1][0], 8);
    samples.replace_ndarray_frame(1, measurement(10, 2));
    samples.replace_ndarray_frame(1, measurement(11, 2));
    samples.set_ndarray_interests(Default::default());
    assert!(samples.poll_snapshot().ndarray_history.is_empty());
}
