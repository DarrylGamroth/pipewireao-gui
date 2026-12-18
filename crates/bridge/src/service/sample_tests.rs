use super::*;
use crate::{
    backend::observation::check_invalidation,
    pipewire_worker::{PipeWireWorker, SampleInvalidation},
};
use pipewireao_gui::client::{ConnectionGeneration, NodeIdentity};

type OwnedSample = (u64, Vec<u8>, Vec<u8>);
fn sample(
    samples: crate::pipewire_worker::SamplePollSnapshot,
    source: NodeIdentity,
    kind: ObservationKind,
    previous_revision: Option<u64>,
) -> Result<Option<OwnedSample>, String> {
    sample_for_limit(samples, source, kind, previous_revision, wire::MAX_SAMPLE)
}
fn sample_for_limit(
    samples: crate::pipewire_worker::SamplePollSnapshot,
    source: NodeIdentity,
    kind: ObservationKind,
    previous_revision: Option<u64>,
    max_sample: usize,
) -> Result<Option<OwnedSample>, String> {
    crate::backend::observation::copy_sample_for_limit(
        samples,
        source,
        kind,
        previous_revision,
        max_sample,
    )?
    .map(|sample| {
        Ok((
            sample.sample_revision(),
            sample_metadata(&sample)?,
            sample_bytes(&sample).to_vec(),
        ))
    })
    .transpose()
}
fn source() -> NodeIdentity {
    NodeIdentity::with_object_serial(ConnectionGeneration(7), 3, Some(9))
}

fn ndarray_fixture(bytes: Vec<u8>) -> crate::pipewire_worker::SamplePollSnapshot {
    let mut samples = PipeWireWorker::for_test().sample_poll_snapshot();
    samples.ndarray_frames.insert(
        3,
        crate::pipewire_worker::NdArrayFrameSnapshot {
            metadata_records: Vec::new(),
            trigger_classification: None,
            optical_classification: None,
            acquisition: None,
            node_id: 3,
            sample_revision: 11,
            header: None,
            native_shape: vec![(bytes.len() / 4) as u32],
            native_rank: 1,
            rows: 1,
            columns: (bytes.len() / 4) as u32,
            element_type: spa::param::format::ElementType::F32Le,
            layout: spa::param::format::NdArrayLayout::RowMajor,
            schema: "bridge/test-f32/1".into(),
            bytes: Arc::new(crate::pipewire_worker::ReusableBytes::for_test(bytes)),
        },
    );
    samples
}

#[test]
fn native_ndarray_copy_preserves_shape_header_and_numeric_bits() {
    let bits = [0x7fc0_1234u32, 0x8000_0000, 0x7f80_0000, 0xff80_0000];
    let bytes = bits
        .iter()
        .flat_map(|x| x.to_le_bytes())
        .collect::<Vec<_>>();
    let (revision, metadata, copied) = sample(
        ndarray_fixture(bytes.clone()),
        source(),
        ObservationKind::NdArray,
        None,
    )
    .unwrap()
    .unwrap();
    assert_eq!(revision, 11);
    assert_eq!(bytes, copied);
    let fields = wire::fields(&metadata).unwrap();
    assert!(matches!(&fields[4], Value::Struct(shape) if shape == &vec![id(4)]));
    assert!(matches!(&fields[7], Value::String(schema) if schema == "bridge/test-f32/1"));
    assert!(matches!(fields[8], Value::None));
    assert!(matches!(fields[9], Value::Bool(false)));
}

#[test]
fn native_rank_three_sample_preserves_full_shape_and_both_layouts() {
    use spa::param::format::NdArrayLayout;
    let bytes: Vec<u8> = (0..30u32).flat_map(u32::to_le_bytes).collect();
    for layout in [NdArrayLayout::RowMajor, NdArrayLayout::ColumnMajor] {
        let mut native = ndarray_fixture(bytes.clone());
        let frame = native.ndarray_frames.get_mut(&3).unwrap();
        frame.native_shape = vec![2, 3, 5];
        frame.native_rank = 3;
        frame.rows = 3;
        frame.columns = 5;
        frame.layout = layout;
        let (_, metadata, payload) = sample(native, source(), ObservationKind::NdArray, None)
            .unwrap()
            .unwrap();
        let fields = wire::fields(&metadata).unwrap();
        assert_eq!(fields[4], Value::Struct(vec![id(2), id(3), id(5)]));
        assert_eq!(fields[6], id(layout.as_raw()));
        assert_eq!(payload, bytes);
    }
}

#[test]
fn telemetry_prefix_reaches_bridge_replay_without_reaching_selected_frames() {
    use pipewireao_gui::{
        client::{NdArraySelection, ObservationHistory, SampleHeader, SampleSnapshot},
        operator_view::OpticalClassification,
    };
    let selection = NdArraySelection {
        optical_classification: Some(OpticalClassification::Fringed),
        trigger_state: None,
    };
    let mut samples = ndarray_fixture(2f32.to_le_bytes().to_vec());
    let frame = samples.ndarray_frames.get_mut(&3).unwrap();
    let header = |sequence| SampleHeader {
        sequence,
        flags: 0,
        offset: 0,
        timestamp_nanoseconds: Some(sequence as i64 * 100),
        discontinuity: false,
        corrupted: false,
    };
    frame.header = Some(header(2));
    frame.optical_classification = selection.optical_classification;
    samples
        .ndarray_optical_frames
        .insert((3, OpticalClassification::Fringed), frame.clone());
    let mut prefix = Vec::new();
    ObservationHistory::append_pending(&mut prefix, header(1), &1f32.to_le_bytes());
    samples.ndarray_history.insert(3, Arc::new(prefix.clone()));
    let raw = NdArraySelection::default();
    for order in [[raw, selection], [selection, raw]] {
        let mut copied = std::collections::BTreeMap::new();
        for selector in order {
            let sample = crate::observation::copy_for_selection(
                &samples,
                source(),
                ObservationKind::NdArray,
                None,
                4,
                selector,
                &mut copied,
            )
            .unwrap()
            .unwrap();
            let SampleSnapshot::NdArray(frame) = sample.as_ref() else {
                panic!()
            };
            assert_eq!(&frame.bytes[..], &2f32.to_le_bytes());
            let mut history = ObservationHistory::default();
            history.push(frame);
            let previous = history.before(frame, None);
            if selector.is_raw() {
                assert_eq!(previous, prefix);
            } else {
                assert!(previous.is_empty());
            }
        }
    }
}

#[test]
fn shared_payload_copy_does_not_hide_an_established_selectors_boundary() {
    use pipewireao_gui::{client::NdArraySelection, operator_view::OpticalClassification};
    let selection = NdArraySelection {
        optical_classification: Some(OpticalClassification::Fringed),
        trigger_state: None,
    };
    let mut samples = ndarray_fixture(vec![0; 4]);
    let frame = samples.ndarray_frames.get_mut(&3).unwrap();
    frame.optical_classification = selection.optical_classification;
    samples
        .ndarray_optical_frames
        .insert((3, OpticalClassification::Fringed), frame.clone());
    let mut copied = std::collections::BTreeMap::new();
    let raw = crate::observation::copy_for_selection(
        &samples,
        source(),
        ObservationKind::NdArray,
        None,
        4,
        NdArraySelection::default(),
        &mut copied,
    )
    .unwrap()
    .unwrap();
    let selected = crate::observation::copy_for_selection(
        &samples,
        source(),
        ObservationKind::NdArray,
        Some(10),
        4,
        selection,
        &mut copied,
    )
    .unwrap()
    .unwrap();
    assert!(Arc::ptr_eq(&raw, &selected));
    samples.invalidations.push((
        (ObservationKind::NdArray, 3),
        SampleInvalidation::AcquisitionBoundary,
    ));
    assert!(
        crate::observation::copy_for_selection(
            &samples,
            source(),
            ObservationKind::NdArray,
            None,
            4,
            NdArraySelection::default(),
            &mut copied
        )
        .unwrap()
        .is_some()
    );
    assert!(
        crate::observation::copy_for_selection(
            &samples,
            source(),
            ObservationKind::NdArray,
            Some(10),
            4,
            selection,
            &mut copied
        )
        .is_err()
    );
}

#[test]
fn initial_ndarray_boundaries_allow_waiting_and_the_first_fresh_sample() {
    let acquisition = pipewireao_gui::client::SampleAcquisition {
        domain: [1; 16],
        generation: 2,
        sequence: 99,
    };
    // Format negotiation and the first Acquisition epoch can arrive in separate
    // polls, before any sample, or alongside the first owned replacement frame.
    for fresh_frame in [false, true] {
        let mut samples = ndarray_fixture(vec![0; 4]);
        samples.ndarray_frames.get_mut(&3).unwrap().acquisition = Some(acquisition);
        if !fresh_frame {
            samples.ndarray_frames.clear();
        }
        samples.invalidations.push((
            (ObservationKind::NdArray, 3),
            SampleInvalidation::AcquisitionBoundary,
        ));
        let received = sample(samples, source(), ObservationKind::NdArray, None)
            .expect("initial boundary must not retire a healthy pending observation");
        assert_eq!(received.is_some(), fresh_frame);
        if let Some((revision, metadata, bytes)) = received {
            assert_eq!(revision, 11);
            let pipewireao_gui::client::SampleSnapshot::NdArray(frame) =
                wire::project_sample(&metadata, source(), bytes).unwrap()
            else {
                panic!("ndarray")
            };
            assert_eq!(frame.acquisition, Some(acquisition));
        } else {
            assert!(
                sample(
                    ndarray_fixture(vec![0; 4]),
                    source(),
                    ObservationKind::NdArray,
                    None,
                )
                .unwrap()
                .is_some()
            );
        }
    }
}

#[test]
fn ndarray_boundaries_after_a_sample_and_reported_failures_still_invalidate() {
    for (previous, invalidation) in [
        (Some(10), SampleInvalidation::AcquisitionBoundary),
        (
            None,
            SampleInvalidation::Retired(Some("invalid acquisition payload".to_owned())),
        ),
        (
            Some(10),
            SampleInvalidation::Retired(Some("sample stream failed".to_owned())),
        ),
    ] {
        for fresh_frame in [false, true] {
            let mut samples = ndarray_fixture(vec![0; 4]);
            if !fresh_frame {
                samples.ndarray_frames.clear();
            }
            samples
                .invalidations
                .push(((ObservationKind::NdArray, 3), invalidation.clone()));
            assert!(sample(samples, source(), ObservationKind::NdArray, previous).is_err());
        }
    }
}

#[test]
fn diagnostic_free_retirement_before_first_sample_is_fatal() {
    for fresh_frame in [false, true] {
        let mut samples = ndarray_fixture(vec![0; 4]);
        if !fresh_frame {
            samples.ndarray_frames.clear();
        }
        samples.invalidations.push((
            (ObservationKind::NdArray, 3),
            SampleInvalidation::Retired(None),
        ));
        assert!(sample(samples, source(), ObservationKind::NdArray, None).is_err());
    }
}

#[test]
fn retirement_invalidates_previous_sample() {
    let bytes = vec![0; 16];
    assert!(
        sample(
            ndarray_fixture(bytes.clone()),
            source(),
            ObservationKind::NdArray,
            None
        )
        .unwrap()
        .is_some()
    );
    let mut retired = ndarray_fixture(bytes);
    retired.ndarray_frames.clear();
    retired.invalidations.push((
        (ObservationKind::NdArray, 3),
        SampleInvalidation::Retired(Some("format retired".into())),
    ));
    assert!(check_invalidation(&retired, source(), ObservationKind::NdArray, Some(11)).is_err());
    assert!(sample(retired, source(), ObservationKind::NdArray, None).is_err());
}

#[test]
fn setup_failure_is_reported_before_the_first_sample_for_only_the_rejected_source() {
    let mut samples = PipeWireWorker::for_test().sample_poll_snapshot();
    assert!(
        sample(samples.clone(), source(), ObservationKind::Video, None)
            .unwrap()
            .is_none()
    );
    let diagnostic = "invalid source metadata profile";
    samples.invalidations.push((
        (ObservationKind::Video, 3),
        SampleInvalidation::Retired(Some(diagnostic.into())),
    ));
    assert_eq!(
        sample(samples.clone(), source(), ObservationKind::Video, None).unwrap_err(),
        diagnostic
    );
    let idle = NodeIdentity::with_object_serial(ConnectionGeneration(7), 4, Some(10));
    assert!(
        sample(samples, idle, ObservationKind::Video, None)
            .unwrap()
            .is_none()
    );
}

#[test]
fn video_wire_round_trips_validated_facts_and_their_absence() {
    use pipewireao_gui::{
        client::{SampleAcquisition, SampleMetadataRecord},
        operator_view::{OpticalClassification, TriggerClassification},
    };
    for present in [false, true] {
        let acquisition = present.then_some(SampleAcquisition {
            domain: [5; 16],
            generation: u64::MAX - 1,
            sequence: u64::MAX,
        });
        let metadata_records = acquisition
            .map(|identity| SampleMetadataRecord {
                type_id: spa::sys::SPA_META_AcquisitionIdentity,
                name: "Acquisition identity".into(),
                validity: Some(true),
                fields: vec![],
                bytes: [
                    spa::sys::SPA_META_RECORD_VALID.to_ne_bytes().as_slice(),
                    &[0; 4],
                    &identity.domain,
                    &identity.generation.to_ne_bytes(),
                    &identity.sequence.to_ne_bytes(),
                ]
                .concat(),
                timing: None,
            })
            .into_iter()
            .collect::<Vec<_>>();
        let optical_classification = present.then_some(OpticalClassification::Fringed);
        let trigger_classification = present.then_some(TriggerClassification::High);
        let mut samples = PipeWireWorker::for_test().sample_poll_snapshot();
        samples.video_frames.insert(
            3,
            crate::pipewire_worker::VideoFrameSnapshot {
                metadata_records: metadata_records.clone(),
                acquisition,
                optical_classification,
                trigger_classification,
                node_id: 3,
                sample_revision: 11,
                header: None,
                width: 2,
                height: 1,
                format: crate::pipewire_worker::VideoPixelFormat::Gray8,
                pixels: Arc::new(crate::pipewire_worker::ReusableBytes::for_test(vec![2, 4])),
            },
        );
        let (_, metadata, payload) = sample(samples, source(), ObservationKind::Video, None)
            .unwrap()
            .unwrap();
        let fields = wire::fields(&metadata).unwrap();
        assert_eq!(fields[9], Value::Bool(present));
        if !present {
            assert!(fields[10..13].iter().all(|field| *field == Value::None));
        }
        let SampleSnapshot::Video(frame) =
            wire::project_sample_kind(&metadata, source(), ObservationKind::Video, payload)
                .unwrap()
        else {
            panic!("wire sample should project to video");
        };
        assert_eq!(frame.acquisition, acquisition);
        assert_eq!(frame.optical_classification, optical_classification);
        assert_eq!(frame.trigger_classification, trigger_classification);
        assert_eq!(frame.metadata_records, metadata_records);
        assert_eq!(&**frame.pixels, &[2, 4]);
    }
}

#[test]
fn acquisition_identity_round_trips_without_electrical_fact_duplication() {
    use pipewireao_gui::client::{SampleAcquisition, SampleSnapshot};
    for acquisition in [
        None,
        Some(SampleAcquisition {
            domain: [1; 16],
            generation: 2,
            sequence: 99,
        }),
        Some(SampleAcquisition {
            domain: [1; 16],
            generation: 2,
            sequence: 100,
        }),
        Some(SampleAcquisition {
            domain: [1; 16],
            generation: 2,
            sequence: 101,
        }),
    ] {
        let mut samples = ndarray_fixture(vec![0; 4]);
        samples.ndarray_frames.get_mut(&3).unwrap().acquisition = acquisition;
        let (_, metadata, bytes) = sample(samples, source(), ObservationKind::NdArray, None)
            .unwrap()
            .unwrap();
        let SampleSnapshot::NdArray(frame) =
            wire::project_sample(&metadata, source(), bytes).unwrap()
        else {
            panic!("ndarray")
        };
        assert_eq!(frame.acquisition, acquisition);
        let mut values = wire::fields(&metadata).unwrap();
        assert_eq!(values[9], Value::Bool(acquisition.is_some()));
        values[9] = Value::Bool(acquisition.is_none());
        assert!(
            wire::project_sample(
                &wire::pod(&Value::Struct(values)).unwrap(),
                source(),
                vec![0; 4]
            )
            .is_err()
        );
        if acquisition.is_some() {
            let mut values = wire::fields(&metadata).unwrap();
            if let Value::Struct(fields) = &mut values[10] {
                fields.push(Value::Id(spa::utils::Id(1)));
            }
            assert!(
                wire::project_sample(
                    &wire::pod(&Value::Struct(values)).unwrap(),
                    source(),
                    vec![0; 4]
                )
                .is_err()
            );
            let mut values = wire::fields(&metadata).unwrap();
            if let Value::Struct(fields) = &mut values[10] {
                fields[2] = Value::String("invalid sequence".into());
            }
            assert!(
                wire::project_sample(
                    &wire::pod(&Value::Struct(values)).unwrap(),
                    source(),
                    vec![0; 4]
                )
                .is_err()
            );
        }
    }
}

#[test]
fn rank_three_sample_bridge_keeps_the_quantity_axis_and_exact_bytes() {
    use pipewireao_gui::client::SampleSnapshot;
    let bytes = (0..30)
        .flat_map(|value| (value as f32).to_le_bytes())
        .collect::<Vec<_>>();
    let mut samples = ndarray_fixture(bytes.clone());
    let frame = samples.ndarray_frames.get_mut(&3).unwrap();
    frame.native_rank = 3;
    frame.native_shape = vec![2, 3, 5];
    frame.rows = 3;
    frame.columns = 5;
    let (_, metadata, copied) = sample(samples, source(), ObservationKind::NdArray, None)
        .unwrap()
        .unwrap();
    let SampleSnapshot::NdArray(frame) = wire::project_sample(&metadata, source(), copied).unwrap()
    else {
        panic!("ndarray")
    };
    assert_eq!(
        (
            frame.native_rank,
            frame.native_shape.as_slice(),
            frame.rows,
            frame.columns
        ),
        (3, &[2, 3, 5][..], 3, 5)
    );
    assert_eq!(&frame.bytes[..], &bytes);
}

#[test]
fn typed_sample_projection_preserves_every_native_element_and_layout_id() {
    use spa::param::format::{ElementType, NdArrayLayout};
    // Includes public native types outside the portable client's supported set:
    // those IDs must cross the codec unchanged through Unsupported(raw).
    let elements = [
        ElementType::Bool8,
        ElementType::I8,
        ElementType::U8,
        ElementType::I16Le,
        ElementType::U16Le,
        ElementType::I32Le,
        ElementType::U32Le,
        ElementType::I64Le,
        ElementType::U64Le,
        ElementType::I128Le,
        ElementType::U128Le,
        ElementType::F32Le,
        ElementType::F64Le,
        ElementType::F16Le,
        ElementType::from_raw(0xffff_fffe),
    ];
    for element in elements {
        for layout in [
            NdArrayLayout::RowMajor,
            NdArrayLayout::ColumnMajor,
            NdArrayLayout::from_raw(0xffff_fffd),
        ] {
            let mut native = ndarray_fixture(vec![0xab; 16]);
            let frame = native.ndarray_frames.get_mut(&3).unwrap();
            frame.element_type = element;
            frame.layout = layout;
            frame.header = Some(pipewireao_gui::client::SampleHeader {
                sequence: u64::MAX,
                flags: 0x8000_0001,
                offset: u32::MAX,
                timestamp_nanoseconds: Some(-123),
                discontinuity: true,
                corrupted: true,
            });
            let (_, metadata, bytes) = sample(native, source(), ObservationKind::NdArray, None)
                .unwrap()
                .unwrap();
            let fields = wire::fields(&metadata).unwrap();
            assert_eq!(fields[5], id(element.as_raw()));
            assert_eq!(fields[6], id(layout.as_raw()));
            assert_eq!(
                fields[8],
                Value::Struct(vec![
                    long(u64::MAX),
                    id(0x8000_0001),
                    id(u32::MAX),
                    Value::Long(-123),
                    Value::Bool(true),
                    Value::Bool(true)
                ])
            );
            assert_eq!(bytes, vec![0xab; 16]);
        }
    }
}

#[test]
fn optical_metadata_round_trips_without_acquisition_and_rejects_unknown_classification() {
    use pipewireao_gui::{client::SampleSnapshot, operator_view::OpticalClassification as O};
    for optical in [O::Absent, O::Unfringed, O::Fringed, O::Mixed] {
        let mut samples = ndarray_fixture(vec![0; 4]);
        samples
            .ndarray_frames
            .get_mut(&3)
            .unwrap()
            .optical_classification = Some(optical);
        let (_, metadata, bytes) = sample(samples, source(), ObservationKind::NdArray, None)
            .unwrap()
            .unwrap();
        let SampleSnapshot::NdArray(frame) =
            wire::project_sample(&metadata, source(), bytes).unwrap()
        else {
            panic!("ndarray");
        };
        assert_eq!(frame.optical_classification, Some(optical));
        assert_eq!(frame.acquisition, None);
        let mut values = wire::fields(&metadata).unwrap();
        values[11] = Value::Id(spa::utils::Id(99));
        assert!(
            wire::project_sample(
                &wire::pod(&Value::Struct(values)).unwrap(),
                source(),
                vec![0; 4]
            )
            .is_err()
        );
    }
}

#[test]
fn electrical_classification_preserves_missing_and_every_explicit_state() {
    use pipewireao_gui::{
        client::{SampleAcquisition, SampleSnapshot},
        operator_view::TriggerClassification as T,
    };
    for classification in [
        None,
        Some(T::Absent),
        Some(T::Low),
        Some(T::High),
        Some(T::Mixed),
    ] {
        for identity in [false, true] {
            let mut samples = ndarray_fixture(vec![0; 4]);
            let frame = samples.ndarray_frames.get_mut(&3).unwrap();
            frame.trigger_classification = classification;
            frame.acquisition = identity.then_some(SampleAcquisition {
                domain: [1; 16],
                generation: u64::MAX,
                sequence: 9,
            });
            let (_, metadata, bytes) = sample(samples, source(), ObservationKind::NdArray, None)
                .unwrap()
                .unwrap();
            let SampleSnapshot::NdArray(frame) =
                wire::project_sample(&metadata, source(), bytes).unwrap()
            else {
                panic!("ndarray")
            };
            assert_eq!(frame.trigger_classification, classification);
            assert_eq!(
                frame.trigger_state(),
                classification.and_then(T::trigger_state)
            );
            assert_eq!(frame.acquisition.is_some(), identity);
            if classification.is_some() {
                let mut values = wire::fields(&metadata).unwrap();
                values[12] = Value::Id(spa::utils::Id(4));
                assert!(
                    wire::project_sample(
                        &wire::pod(&Value::Struct(values)).unwrap(),
                        source(),
                        vec![0; 4]
                    )
                    .is_err()
                );
            }
        }
    }
}

#[test]
fn independent_record_list_preserves_reference_nanoseconds_empty_slots_and_opaque_payloads() {
    use pipewireao_gui::client::{SampleMetadataRecord, SampleSnapshot};
    let records = vec![
        SampleMetadataRecord {
            timing: Some(pipewireao_gui::client::SampleTiming::Reference {
                clock: pipewireao_gui::client::SampleClock::Tai,
                timestamp_nanoseconds: (u64::MAX - 1).to_string(),
                duration_nanoseconds: None,
            }),
            type_id: spa::sys::SPA_META_ReferenceTimestamp,
            name: "Reference timestamp".into(),
            validity: Some(true),
            fields: vec![
                ("Timestamp (ns)".into(), (u64::MAX - 1).to_string()),
                ("Clock".into(), "TAI".into()),
            ],
            bytes: [
                spa::sys::SPA_META_CLOCK_TAI.to_ne_bytes().as_slice(),
                &[0; 4],
                &(u64::MAX - 1).to_ne_bytes(),
                &u64::MAX.to_ne_bytes(),
            ]
            .concat(),
        },
        SampleMetadataRecord {
            timing: None,
            type_id: spa::sys::SPA_META_OpticalChopping,
            name: "Optical chopping".into(),
            validity: Some(false),
            fields: vec![],
            bytes: vec![0; 8],
        },
        SampleMetadataRecord {
            timing: None,
            type_id: 0x3fe,
            name: "Unknown optional record".into(),
            validity: None,
            fields: vec![],
            bytes: u64::MAX.to_ne_bytes().to_vec(),
        },
        SampleMetadataRecord {
            timing: Some(pipewireao_gui::client::SampleTiming::Exposure {
                clock: pipewireao_gui::client::SampleClock::Unavailable,
                start_nanoseconds: None,
                duration_nanoseconds: Some(u64::MAX.to_string()),
            }),
            type_id: spa::sys::SPA_META_ExposureTiming,
            name: "Exposure timing".into(),
            validity: Some(true),
            fields: vec![],
            bytes: vec![],
        },
    ];
    for kind in [ObservationKind::Video, ObservationKind::NdArray] {
        let mut samples = ndarray_fixture(vec![0; 4]);
        samples.ndarray_frames.get_mut(&3).unwrap().metadata_records = records.clone();
        samples.video_frames.insert(
            3,
            crate::pipewire_worker::VideoFrameSnapshot {
                metadata_records: records.clone(),
                trigger_classification: None,
                optical_classification: None,
                acquisition: None,
                node_id: 3,
                sample_revision: 11,
                header: None,
                width: 4,
                height: 1,
                format: crate::pipewire_worker::VideoPixelFormat::Gray8,
                pixels: Arc::new(crate::pipewire_worker::ReusableBytes::for_test(vec![0; 4])),
            },
        );
        let (_, metadata, bytes) = sample(samples, source(), kind, None).unwrap().unwrap();
        let projected = wire::project_sample_kind(&metadata, source(), kind, bytes).unwrap();
        let projected_records = match projected {
            SampleSnapshot::Video(frame) => frame.metadata_records,
            SampleSnapshot::NdArray(frame) => frame.metadata_records,
        };
        assert_eq!(projected_records, records);
        for invalid in [
            Value::None,
            Value::Struct(vec![id(1), id(0), Value::String("0".into()), Value::None]),
            Value::Struct(vec![id(1), id(99), Value::String("0".into()), Value::None]),
            Value::Struct(vec![
                id(1),
                id(3),
                Value::String(u64::MAX.to_string()),
                Value::None,
            ]),
            Value::Struct(vec![
                id(1),
                id(3),
                Value::String("0".into()),
                Value::String(u64::MAX.to_string()),
            ]),
            Value::Struct(vec![id(0), id(4), Value::String("1".into()), Value::None]),
        ] {
            let mut fields = wire::fields(&metadata).unwrap();
            let Value::Struct(records) = &mut fields[13] else {
                unreachable!()
            };
            let Value::Struct(record) = &mut records[0] else {
                unreachable!()
            };
            record[5] = invalid;
            assert!(
                wire::project_sample_kind(
                    &wire::pod(&Value::Struct(fields)).unwrap(),
                    source(),
                    kind,
                    vec![0; 4]
                )
                .is_err()
            );
        }
        let mut fields = wire::fields(&metadata).unwrap();
        let Value::Struct(records) = &mut fields[13] else {
            unreachable!()
        };
        let Value::Struct(record) = &mut records[0] else {
            unreachable!()
        };
        record.pop();
        assert!(
            wire::project_sample_kind(
                &wire::pod(&Value::Struct(fields)).unwrap(),
                source(),
                kind,
                vec![0; 4]
            )
            .is_err()
        );
        let mut fields = wire::fields(&metadata).unwrap();
        if let Value::Struct(records) = &mut fields[13] {
            records.push(records[0].clone());
        }
        assert!(
            wire::project_sample_kind(
                &wire::pod(&Value::Struct(fields)).unwrap(),
                source(),
                kind,
                vec![0; 4]
            )
            .is_err()
        );
    }
}
