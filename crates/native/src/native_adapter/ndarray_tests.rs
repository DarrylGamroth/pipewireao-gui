use super::*;
use pipewireao_gui::client::SampleHeader;
use spa::param::format::{ElementType as NativeElement, NdArrayLayout as NativeLayout};

fn adapter() -> NativeAdapter {
    NativeAdapter {
        worker: PipeWireWorker::for_test(),
        last_graph: None,
        last_video_revision: BTreeMap::new(),
        last_ndarray_revision: BTreeMap::new(),
        last_selected_revision: BTreeMap::new(),
        last_group_revision: BTreeMap::new(),
        property_error_revisions: BTreeMap::new(),
        disconnected_emitted: false,
        profile: None,
    }
}

fn assert_frame_metadata(
    actual: &NdArrayFrameSnapshot,
    native: &pipewire_worker::NdArrayFrameSnapshot,
    source: NodeIdentity,
    element: NdArrayElementType,
    layout: NdArrayLayout,
) {
    assert_eq!(actual.source, source);
    assert_eq!(actual.sample_revision, native.sample_revision);
    assert_eq!(actual.header, native.header);
    assert_eq!(actual.native_shape, native.native_shape);
    assert_eq!(actual.native_rank, native.native_rank);
    assert_eq!(actual.rows, native.rows);
    assert_eq!(actual.columns, native.columns);
    assert_eq!(actual.element_type, element);
    assert_eq!(actual.layout, layout);
    assert_eq!(actual.schema, native.schema);
    assert_eq!(&actual.bytes[..], &native.bytes[..]);
}

#[test]
fn explicit_native_invalidation_reasons_preserve_client_diagnostics() {
    use pipewire_worker::SampleInvalidation;
    let graph = pipewire_worker::GraphSnapshot {
        generation: 17,
        nodes: vec![pipewire_worker::NodeSnapshot {
            id: 10,
            object_serial: Some(1010),
            ..Default::default()
        }],
        ..Default::default()
    };
    let adapter = adapter();
    for (invalidation, expected) in [
        (SampleInvalidation::AcquisitionBoundary, None),
        (SampleInvalidation::Retired(None), None),
        (
            SampleInvalidation::Retired(Some("sample stream failed".into())),
            Some("sample stream failed"),
        ),
    ] {
        let mut samples = PipeWireWorker::for_test().sample_poll_snapshot();
        samples
            .invalidations
            .push(((ObservationKind::NdArray, 10), invalidation));
        let events = adapter.observation_invalidations(&graph, &samples);
        let [
            AdapterEvent::ObservationInvalidated {
                generation,
                source,
                kind,
                diagnostic,
            },
        ] = events.as_slice()
        else {
            panic!("one native invalidation")
        };
        assert_eq!(*generation, ConnectionGeneration(17));
        assert_eq!(source.object_serial, Some(1010));
        assert_eq!(*kind, ObservationKind::NdArray);
        assert_eq!(diagnostic.as_deref(), expected);
    }
}

#[test]
fn ndarray_sample_and_group_conversion_preserve_metadata_and_owned_bytes() {
    let element_types = [
        (NativeElement::Bool8, NdArrayElementType::Bool8),
        (NativeElement::I8, NdArrayElementType::I8),
        (NativeElement::U8, NdArrayElementType::U8),
        (NativeElement::I16Le, NdArrayElementType::I16Le),
        (NativeElement::U16Le, NdArrayElementType::U16Le),
        (NativeElement::I32Le, NdArrayElementType::I32Le),
        (NativeElement::U32Le, NdArrayElementType::U32Le),
        (NativeElement::I64Le, NdArrayElementType::I64Le),
        (NativeElement::U64Le, NdArrayElementType::U64Le),
        (NativeElement::I128Le, NdArrayElementType::I128Le),
        (NativeElement::U128Le, NdArrayElementType::U128Le),
        (NativeElement::F32Le, NdArrayElementType::F32Le),
        (NativeElement::F64Le, NdArrayElementType::F64Le),
        (
            NativeElement::from_raw(0x7fff),
            NdArrayElementType::Unsupported(0x7fff),
        ),
    ];
    let layouts = [
        (NativeLayout::RowMajor, NdArrayLayout::RowMajor),
        (NativeLayout::ColumnMajor, NdArrayLayout::ColumnMajor),
        (
            NativeLayout::from_raw(0x7ffe),
            NdArrayLayout::Unsupported(0x7ffe),
        ),
    ];
    let sources = [11, 22, 33, 44];
    let graph = pipewire_worker::GraphSnapshot {
        generation: 17,
        // Standalone samples follow graph order; group members follow source order.
        nodes: sources
            .iter()
            .rev()
            .map(|id| pipewire_worker::NodeSnapshot {
                id: *id,
                object_serial: Some(u64::from(*id) + 100),
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    };
    for (native_element, expected_element) in element_types {
        for (native_layout, expected_layout) in layouts {
            for (native_shape, rows, columns) in
                [(vec![7], 1, 7), (vec![3, 5], 3, 5), (vec![2, 3, 5], 3, 5)]
            {
                let rank = native_shape.len() as u32;
                let frames: [_; 4] = std::array::from_fn(|index| {
                    let byte_count = native_shape
                        .iter()
                        .map(|&extent| extent as usize)
                        .product::<usize>()
                        * native_element.size().unwrap_or(1);
                    pipewire_worker::NdArrayFrameSnapshot {
                        metadata_records: Vec::new(),
                        trigger_classification: None,
                        optical_classification: None,
                        acquisition: None,
                        node_id: sources[index],
                        sample_revision: 40 + index as u64,
                        header: (index != 3).then_some(SampleHeader {
                            sequence: 91,
                            flags: 5,
                            offset: 3,
                            timestamp_nanoseconds: Some(-321),
                            discontinuity: true,
                            corrupted: false,
                        }),
                        native_shape: native_shape.clone(),
                        native_rank: rank,
                        rows,
                        columns,
                        element_type: native_element,
                        layout: native_layout,
                        schema: format!("test-schema-{rank}-{index}"),
                        bytes: Arc::new(pipewire_worker::ReusableBytes::for_test(
                            (0..byte_count).map(|byte| (byte + index) as u8).collect(),
                        )),
                    }
                });
                let standalone = frames.each_ref().map(Clone::clone);
                let schema_pointers = standalone.each_ref().map(|frame| frame.schema.as_ptr());
                let native_bytes = frames.each_ref().map(|frame| Arc::downgrade(&frame.bytes));
                let mut samples = pipewire_worker::SamplePollSnapshot {
                    ndarray_history: Default::default(),
                    ndarray_pair_frames: Default::default(),
                    ndarray_optical_frames: Default::default(),
                    ndarray_trigger_frames: Default::default(),
                    video_frames: Default::default(),
                    ndarray_frames: sources.into_iter().zip(standalone).collect(),
                    invalidations: Vec::new(),
                    ndarray_groups: [(
                        "matrix".into(),
                        pipewire_worker::NdArrayObservationGroup {
                            sources: sources.to_vec(),
                            frames: frames.into_iter().collect(),
                        },
                    )]
                    .into(),
                    invalidated_groups: Vec::new(),
                };
                let mut adapter = adapter();
                let standalone_events = adapter.sample_events(&graph, &mut samples);
                assert!(samples.ndarray_frames.is_empty());
                assert_eq!(standalone_events.len(), 4);
                let standalone = standalone_events
                    .into_iter()
                    .zip(&graph.nodes)
                    .map(|(event, node)| {
                        let AdapterEvent::Sample {
                            generation,
                            sample: SampleSnapshot::NdArray(frame),
                        } = event
                        else {
                            panic!("expected standalone ndarray sample");
                        };
                        assert_eq!(generation, ConnectionGeneration(graph.generation));
                        assert_eq!(
                            frame.source,
                            NativeAdapter::node_identity(graph.generation, node)
                        );
                        (frame.source, frame)
                    })
                    .collect::<BTreeMap<_, _>>();
                let mut group_events = adapter.group_events(&graph, &mut samples);
                assert_eq!(group_events.len(), 1);
                let AdapterEvent::NdArrayObservationGroup {
                    generation,
                    view_id,
                    frames: grouped,
                } = group_events.pop().unwrap()
                else {
                    panic!("expected ndarray observation group");
                };
                assert_eq!(generation, ConnectionGeneration(graph.generation));
                assert_eq!(view_id, "matrix");
                for (index, native) in samples.ndarray_groups["matrix"].frames.iter().enumerate() {
                    let source = NodeIdentity::with_object_serial(
                        ConnectionGeneration(graph.generation),
                        u64::from(sources[index]),
                        Some(u64::from(sources[index]) + 100),
                    );
                    let single = &standalone[&source];
                    let group = &grouped[index];
                    assert_frame_metadata(
                        single,
                        native,
                        source,
                        expected_element,
                        expected_layout,
                    );
                    assert_frame_metadata(group, native, source, expected_element, expected_layout);
                    assert_eq!(single.schema.as_ptr(), schema_pointers[index]);
                    assert_ne!(group.schema.as_ptr(), native.schema.as_ptr());
                    assert_ne!(single.bytes.as_ptr(), native.bytes.as_ptr());
                    assert_ne!(group.bytes.as_ptr(), native.bytes.as_ptr());
                    assert_ne!(single.bytes.as_ptr(), group.bytes.as_ptr());
                    // The consumed standalone descriptor and temporary group clone are released.
                    assert_eq!(Arc::strong_count(&native.bytes), 1);
                }
                assert!(adapter.group_events(&graph, &mut samples).is_empty());
                let expected_bytes = grouped
                    .iter()
                    .map(|frame| frame.bytes.to_vec())
                    .collect::<Vec<_>>();
                drop(samples);
                assert!(native_bytes.iter().all(|bytes| bytes.upgrade().is_none()));
                for (frame, expected) in grouped.iter().zip(expected_bytes) {
                    assert_eq!(&frame.bytes[..], expected.as_slice());
                    assert_eq!(&standalone[&frame.source].bytes[..], expected.as_slice());
                }
            }
        }
    }
}

#[test]
fn wfs_group_conversion_preserves_identity_header_and_owned_bytes() {
    for count in [2, 3, 5] {
        let sources = [11, 22, 33, 44, 55][..count].to_vec();
        let graph = pipewire_worker::GraphSnapshot {
            generation: 17,
            nodes: sources
                .iter()
                .map(|id| pipewire_worker::NodeSnapshot {
                    id: *id,
                    object_serial: Some(u64::from(*id) + 100),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        let header = SampleHeader {
            sequence: 7,
            timestamp_nanoseconds: Some(700),
            flags: 0,
            offset: 0,
            discontinuity: false,
            corrupted: false,
        };
        let frames = sources
            .iter()
            .map(|id| pipewire_worker::NdArrayFrameSnapshot {
                metadata_records: Vec::new(),
                trigger_classification: None,
                optical_classification: None,
                acquisition: None,
                node_id: *id,
                sample_revision: 9,
                header: Some(header),
                native_shape: vec![1],
                native_rank: 1,
                rows: 1,
                columns: 1,
                element_type: NativeElement::F64Le,
                layout: NativeLayout::RowMajor,
                schema: format!("test/member/{id}"),
                bytes: Arc::new(pipewire_worker::ReusableBytes::for_test(
                    (*id as f64).to_le_bytes().to_vec(),
                )),
            })
            .collect();
        let mut samples = pipewire_worker::SamplePollSnapshot {
            ndarray_history: Default::default(),
            ndarray_pair_frames: Default::default(),
            ndarray_optical_frames: Default::default(),
            ndarray_trigger_frames: Default::default(),
            ndarray_groups: [(
                "wfs".into(),
                pipewire_worker::NdArrayObservationGroup {
                    sources: sources.clone(),
                    frames,
                },
            )]
            .into(),
            video_frames: Default::default(),
            ndarray_frames: Default::default(),
            invalidations: Vec::new(),
            invalidated_groups: Vec::new(),
        };
        let mut adapter = adapter();
        let mut events = adapter.group_events(&graph, &mut samples);
        let AdapterEvent::NdArrayObservationGroup { frames, .. } = events.pop().unwrap() else {
            panic!("expected group");
        };
        assert_eq!(frames.len(), count);
        for (index, frame) in frames.iter().enumerate() {
            assert_frame_metadata(
                frame,
                &samples.ndarray_groups["wfs"].frames[index],
                NativeAdapter::node_identity(17, &graph.nodes[index]),
                NdArrayElementType::F64Le,
                NdArrayLayout::RowMajor,
            );
            assert_eq!(frame.header, Some(header));
            assert_ne!(
                frame.bytes.as_ptr(),
                samples.ndarray_groups["wfs"].frames[index].bytes.as_ptr()
            );
        }
        assert!(adapter.group_events(&graph, &mut samples).is_empty());
        samples.ndarray_groups.clear();
        assert!(adapter.group_events(&graph, &mut samples).is_empty());
        assert!(adapter.last_group_revision.is_empty());
        if count == 5 {
            assert_eq!(frames[4].schema, "test/member/55");
            assert_eq!(&frames[4].bytes[..], &55_f64.to_le_bytes());
        }
    }
}

#[test]
fn trigger_frames_merge_chronologically_without_replaying_cached_phases() {
    use pipewireao_gui::{client::SampleAcquisition, operator_view::TriggerState};
    let graph = pipewire_worker::GraphSnapshot {
        generation: 1,
        nodes: vec![pipewire_worker::NodeSnapshot {
            id: 10,
            object_serial: Some(7),
            ..Default::default()
        }],
        ..Default::default()
    };
    let frame = |revision, state: Option<TriggerState>| pipewire_worker::NdArrayFrameSnapshot {
        metadata_records: Vec::new(),
        trigger_classification: state.map(Into::into),
        optical_classification: None,
        acquisition: Some(SampleAcquisition {
            domain: [1; 16],
            generation: 1,
            sequence: revision,
        }),
        node_id: 10,
        sample_revision: revision,
        header: None,
        native_shape: vec![1],
        native_rank: 1,
        rows: 1,
        columns: 1,
        element_type: NativeElement::F32Le,
        layout: NativeLayout::RowMajor,
        schema: "test/phase/1".into(),
        bytes: Arc::new(pipewire_worker::ReusableBytes::for_test(vec![
            revision as u8;
            4
        ])),
    };
    let mut samples = PipeWireWorker::for_test().sample_poll_snapshot();
    samples
        .ndarray_trigger_frames
        .insert((10, TriggerState::High), frame(1, Some(TriggerState::High)));
    samples
        .ndarray_trigger_frames
        .insert((10, TriggerState::Low), frame(2, Some(TriggerState::Low)));
    samples.ndarray_frames.insert(10, frame(3, None));
    let mut adapter = adapter();
    let events = adapter.sample_events(&graph, &mut samples);
    let revisions = events
        .into_iter()
        .map(|event| {
            let frame = match event {
                AdapterEvent::Sample {
                    sample: SampleSnapshot::NdArray(frame),
                    ..
                } => frame,
                AdapterEvent::SelectedSample {
                    selection, frame, ..
                } => {
                    assert!(selection.matches_frame(&frame));
                    frame
                }
                _ => panic!("ndarray sample"),
            };
            assert_eq!(frame.acquisition.unwrap().sequence, frame.sample_revision);
            assert_eq!(&frame.bytes[..], &[frame.sample_revision as u8; 4]);
            frame.sample_revision
        })
        .collect::<Vec<_>>();
    assert_eq!(revisions, [1, 2, 3]);
    assert!(adapter.sample_events(&graph, &mut samples).is_empty());
    samples.ndarray_frames.insert(10, frame(100, None));
    assert!(matches!(
        adapter.sample_events(&graph, &mut samples).as_slice(),
        [AdapterEvent::Sample { .. }]
    ));
    samples
        .ndarray_trigger_frames
        .insert((10, TriggerState::High), frame(4, Some(TriggerState::High)));
    let late = adapter.sample_events(&graph, &mut samples);
    assert!(
        matches!(late.as_slice(), [AdapterEvent::SelectedSample { frame, .. }] if frame.sample_revision == 4)
    );
}

#[test]
fn requested_views_share_one_client_payload_per_native_sample() {
    use pipewireao_gui::operator_view::{OpticalClassification as O, TriggerState as T};
    let graph = pipewire_worker::GraphSnapshot {
        generation: 1,
        nodes: vec![pipewire_worker::NodeSnapshot {
            id: 10,
            ..Default::default()
        }],
        ..Default::default()
    };
    let frame = pipewire_worker::NdArrayFrameSnapshot {
        metadata_records: Vec::new(),
        trigger_classification: Some(T::High.into()),
        optical_classification: Some(O::Fringed),
        acquisition: None,
        node_id: 10,
        sample_revision: 1,
        header: None,
        native_shape: vec![1],
        native_rank: 1,
        rows: 1,
        columns: 1,
        element_type: NativeElement::F32Le,
        layout: NativeLayout::RowMajor,
        schema: "test/1".into(),
        bytes: Arc::new(pipewire_worker::ReusableBytes::for_test(vec![0; 4])),
    };
    let mut samples = PipeWireWorker::for_test().sample_poll_snapshot();
    samples.ndarray_frames.insert(10, frame.clone());
    samples
        .ndarray_trigger_frames
        .insert((10, T::High), frame.clone());
    samples
        .ndarray_optical_frames
        .insert((10, O::Fringed), frame.clone());
    samples
        .ndarray_pair_frames
        .insert((10, Some(O::Fringed), Some(T::High)), frame);
    let events = adapter().sample_events(&graph, &mut samples);
    let frames = events
        .iter()
        .map(|event| match event {
            AdapterEvent::Sample {
                sample: SampleSnapshot::NdArray(frame),
                ..
            }
            | AdapterEvent::SelectedSample { frame, .. } => frame,
            _ => panic!("ndarray sample"),
        })
        .collect::<Vec<_>>();
    assert_eq!(frames.len(), 4);
    assert!(
        frames
            .iter()
            .all(|frame| Arc::ptr_eq(&frames[0].bytes, &frame.bytes))
    );
}
