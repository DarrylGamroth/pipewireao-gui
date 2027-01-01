use super::parameters::{
    parse_ndarray_capture_format, sample_buffer_parameters, sample_stream_parameters,
};
use super::*;
use crate::pipewire_worker::PortSnapshot;
use crossbeam_queue::ArrayQueue;
use pipewireao_gui::client::ViewBinding;
use spa::pod::{
    Object, Pod, Property, Value, deserialize::PodDeserializer, serialize::PodSerializer,
};
use std::sync::atomic::{AtomicBool, AtomicU32};

fn ndarray_capture_format_fixture(shape: &[u32], schemas: &[&str]) -> Vec<u8> {
    ndarray_capture_format_fixture_with_layout(
        shape,
        schemas,
        spa::param::format::NdArrayLayout::RowMajor,
    )
}

fn ndarray_capture_format_fixture_with_layout(
    shape: &[u32],
    schemas: &[&str],
    layout: spa::param::format::NdArrayLayout,
) -> Vec<u8> {
    let format = spa::param::format::NdArrayFormat::new(
        spa::param::format::ElementType::U16Le,
        shape.to_vec(),
        layout,
        None,
    )
    .unwrap();
    let mut properties = format.properties();
    properties.extend(schemas.iter().map(|schema| {
        Property::new(
            spa::sys::SPA_FORMAT_NDARRAY_schema,
            Value::String((*schema).into()),
        )
    }));
    let object = Object {
        type_: spa::sys::SPA_TYPE_OBJECT_Format,
        id: spa::sys::SPA_PARAM_Format,
        properties,
    };
    PodSerializer::serialize(std::io::Cursor::new(Vec::new()), &Value::Object(object))
        .unwrap()
        .0
        .into_inner()
}

fn negotiated_ndarray_capture_format(plain: &[u8]) -> Vec<u8> {
    let plain = Pod::from_bytes(plain).unwrap();
    let mut storage = [0u64; 128];
    let mut builder = std::mem::MaybeUninit::<spa::sys::spa_pod_builder>::uninit();
    let mut negotiated = std::ptr::null_mut();
    // Use the public SPA negotiation helper and aligned bounded storage to
    // reproduce the fixed ChoiceNone Array/String representation received
    // from the live queue, without constructing a second POD codec.
    unsafe {
        spa::sys::spa_pod_builder_init(
            builder.as_mut_ptr(),
            storage.as_mut_ptr().cast(),
            std::mem::size_of_val(&storage) as u32,
        );
        assert_eq!(
            spa::sys::spa_pod_filter(
                builder.as_mut_ptr(),
                &mut negotiated,
                plain.as_raw_ptr(),
                plain.as_raw_ptr(),
            ),
            0
        );
        assert!(!negotiated.is_null());
        Pod::from_raw(negotiated).as_bytes().to_vec()
    }
}

fn assert_sample_metadata_parameters(parameters: &[Vec<u8>], kind: ObservationKind) {
    let metadata = parameters
        .iter()
        .filter_map(|bytes| {
            let Value::Object(object) = PodDeserializer::deserialize_any_from(bytes).unwrap().1
            else {
                panic!()
            };
            (object.type_ == spa::sys::SPA_TYPE_OBJECT_ParamMeta).then_some(object)
        })
        .collect::<Vec<_>>();
    assert_eq!(
        metadata.len(),
        6,
        "{kind:?} independent metadata capabilities"
    );
    for (index, object) in metadata.iter().enumerate() {
        let expected = [
            spa::sys::SPA_META_Header,
            spa::sys::SPA_META_AcquisitionIdentity,
            spa::sys::SPA_META_ExposureTiming,
            spa::sys::SPA_META_OpticalChopping,
            spa::sys::SPA_META_ElectricalTrigger,
            spa::sys::SPA_META_ReferenceTimestamp,
        ][index];
        assert!(object.properties.contains(&Property::new(
            spa::sys::SPA_PARAM_META_type,
            Value::Id(spa::utils::Id(expected))
        )));
        assert!(object.properties.contains(&Property::new(
            spa::sys::SPA_PARAM_META_size,
            Value::Int(unsafe { spa::sys::spa_meta_record_size(expected) } as i32)
        )));
        assert!(object.properties.contains(&Property::new(
            spa::sys::SPA_PARAM_META_required,
            Value::Bool(index == 0)
        )));
    }
}

#[test]
fn sample_stream_advertises_metadata_by_observation_kind() {
    for kind in [ObservationKind::Video, ObservationKind::NdArray] {
        assert_sample_metadata_parameters(&sample_stream_parameters(kind).unwrap(), kind);
    }
}

#[test]
fn sample_buffers_advertise_metadata_by_observation_kind() {
    for kind in [ObservationKind::Video, ObservationKind::NdArray] {
        let parameters = sample_buffer_parameters(512, 32).unwrap();
        assert_sample_metadata_parameters(&parameters, kind);
        let Value::Object(buffers) = PodDeserializer::deserialize_any_from(&parameters[0])
            .unwrap()
            .1
        else {
            panic!("Buffers parameter must be an object");
        };
        // Advertising optional metadata must not require it from every producer.
        assert!(
            buffers
                .properties
                .iter()
                .all(|property| property.key != spa::sys::SPA_PARAM_BUFFERS_metaType)
        );
    }
}

#[cfg(target_pointer_width = "64")]
#[test]
fn wide_buffer_metadata_does_not_expand_the_sample_pool_budget() {
    let wide = (1_usize << 32) + 4;
    let parameters = sample_buffer_parameters(wide * 2, wide).unwrap();
    let Value::Object(buffers) = PodDeserializer::deserialize_any_from(&parameters[0])
        .unwrap()
        .1
    else {
        panic!("Buffers parameter must be an object");
    };
    for (key, value) in [
        (spa::sys::SPA_PARAM_BUFFERS_size, wide * 2),
        (spa::sys::SPA_PARAM_BUFFERS_stride, wide),
    ] {
        assert!(
            buffers
                .properties
                .contains(&Property::new(key, Value::Long(value as i64)))
        );
    }
    assert!(SampleBufferPool::new(wide).is_err());
    assert!(sample_buffer_parameters(usize::MAX, 4).is_err());
    assert!(sample_buffer_parameters(4, usize::MAX).is_err());
}

#[test]
fn ndarray_capture_accepts_plain_and_negotiated_fixed_formats() {
    let plain = ndarray_capture_format_fixture(&[352, 352], &["org.pipewireao.test/raw/1"]);
    let negotiated = negotiated_ndarray_capture_format(&plain);
    // This is the former whole-object decoder's fail-before discriminator.
    assert!(matches!(
        PodDeserializer::deserialize_any_from(&negotiated),
        Err(spa::pod::deserialize::DeserializeError::InvalidType)
    ));
    for bytes in [&plain, &negotiated] {
        let parsed = parse_ndarray_capture_format(Pod::from_bytes(bytes).unwrap()).unwrap();
        assert_eq!(parsed.native.shape(), &[352, 352]);
        assert_eq!(
            parsed.native.element_type(),
            spa::param::format::ElementType::U16Le
        );
        assert_eq!(
            parsed.native.layout(),
            spa::param::format::NdArrayLayout::RowMajor
        );
        assert_eq!(parsed.native.byte_count(), 247_808);
        assert_eq!(parsed.schema, "org.pipewireao.test/raw/1");
    }
}

#[test]
fn ndarray_capture_checks_known_schema_types_and_accepts_custom_schemas() {
    for schema in [crate::schemas::RAW_DETECTOR_PIXELS_V1, "custom/raw/1"] {
        let bytes = ndarray_capture_format_fixture(&[2, 3], &[schema]);
        assert!(parse_ndarray_capture_format(Pod::from_bytes(&bytes).unwrap()).is_ok());
    }
    let bytes =
        ndarray_capture_format_fixture(&[2, 3], &[crate::schemas::SHACK_HARTMANN_SUMMARY_V1]);
    assert!(
        parse_ndarray_capture_format(Pod::from_bytes(&bytes).unwrap())
            .err()
            .unwrap()
            .contains("requires F32_LE, received U16_LE")
    );
}

#[test]
fn ndarray_capture_preserves_bounded_higher_rank_and_matrix_extents() {
    use spa::param::format::NdArrayLayout;
    for layout in [NdArrayLayout::RowMajor, NdArrayLayout::ColumnMajor] {
        for shape in [
            vec![2, 3, 5],
            vec![1; spa::sys::SPA_NDARRAY_MAX_DIMENSIONS as usize],
        ] {
            let bytes = ndarray_capture_format_fixture_with_layout(
                &shape,
                &["org.pipewireao.test/raw/1"],
                layout,
            );
            let parsed = parse_ndarray_capture_format(Pod::from_bytes(&bytes).unwrap()).unwrap();
            assert_eq!(parsed.native.shape(), shape);
            assert_eq!(parsed.native.layout(), layout);
            assert_eq!(
                parsed.display_shape,
                [shape[shape.len() - 2], shape[shape.len() - 1]]
            );
            assert_eq!(
                parsed.native.byte_count(),
                shape
                    .iter()
                    .map(|&extent| extent as usize)
                    .product::<usize>()
                    * 2
            );
        }
    }
    let shape = vec![1; spa::sys::SPA_NDARRAY_MAX_DIMENSIONS as usize + 1];
    let bytes = ndarray_capture_format_fixture(&shape, &["org.pipewireao.test/raw/1"]);
    assert!(parse_ndarray_capture_format(Pod::from_bytes(&bytes).unwrap()).is_err());
}

#[test]
fn ndarray_capture_rejects_nonfixed_negotiation() {
    let bytes = ndarray_capture_format_fixture(&[352, 352], &["org.pipewireao.test/raw/1"]);
    let (_, Value::Object(mut object)) = PodDeserializer::deserialize_any_from(&bytes).unwrap()
    else {
        panic!("fixture must be an object");
    };
    let element = object
        .properties
        .iter_mut()
        .find(|property| property.key == spa::sys::SPA_FORMAT_NDARRAY_elementType)
        .unwrap();
    element.value = Value::Choice(spa::pod::ChoiceValue::Id(spa::utils::Choice(
        spa::utils::ChoiceFlags::empty(),
        spa::utils::ChoiceEnum::Enum {
            default: spa::utils::Id(spa::param::format::ElementType::U16Le.as_raw()),
            alternatives: vec![
                spa::utils::Id(spa::param::format::ElementType::U16Le.as_raw()),
                spa::utils::Id(spa::param::format::ElementType::F32Le.as_raw()),
            ],
        },
    )));
    let bytes = PodSerializer::serialize(std::io::Cursor::new(Vec::new()), &Value::Object(object))
        .unwrap()
        .0
        .into_inner();
    assert!(
        parse_ndarray_capture_format(Pod::from_bytes(&bytes).unwrap())
            .err()
            .unwrap()
            .contains("fixed after negotiation")
    );
}

#[test]
fn ndarray_capture_rejects_missing_empty_or_duplicate_schema() {
    for schemas in [
        &[][..],
        &[""][..],
        &["org.pipewireao.test/raw/1", "org.pipewireao.test/raw/1"][..],
    ] {
        let bytes = ndarray_capture_format_fixture(&[352, 352], schemas);
        assert!(
            parse_ndarray_capture_format(Pod::from_bytes(&bytes).unwrap())
                .err()
                .unwrap()
                .contains("schema")
        );
    }
}

#[test]
fn rejected_ndarray_format_discards_prior_capture_and_retires_latest_sample() {
    let previous = ndarray_capture_format_fixture(&[2, 2], &["org.pipewireao.test/raw/1"]);
    let format =
        Arc::new(parse_ndarray_capture_format(Pod::from_bytes(&previous).unwrap()).unwrap());
    let pool = SampleBufferPool::new(format.native.byte_count()).unwrap();
    let captured = Arc::new(ArrayQueue::new(1));
    assert!(
        captured
            .push(CapturedSample::NdArray(CapturedNdArrayFrame {
                metadata_records: super::metadata::CapturedMetadata::default(),
                trigger_classification: None,
                optical_classification: None,
                acquisition: None,
                sample_revision: 18,
                header: None,
                format: Arc::clone(&format),
                bytes: pool.acquire().unwrap(),
                pool: Arc::clone(&pool),
            }))
            .is_ok()
    );
    let mut samples = LatestSamples::default();
    samples.set_ndarray_interests([(10, 1)].into());
    samples.replace_ndarray_frame(
        10,
        NdArrayFrameSnapshot {
            metadata_records: Vec::new(),
            trigger_classification: None,
            optical_classification: None,
            acquisition: None,
            node_id: 10,
            sample_revision: 17,
            header: None,
            native_shape: vec![2, 2],
            native_rank: 2,
            rows: 2,
            columns: 2,
            element_type: spa::param::format::ElementType::U16Le,
            layout: spa::param::format::NdArrayLayout::RowMajor,
            schema: format.schema.clone(),
            bytes: Arc::new(ReusableBytes {
                bytes: pool.acquire().unwrap(),
                pool: Some(Arc::clone(&pool)),
            }),
        },
    );
    let mut capture = SampleCapture {
        accepted_classes: 0,
        selection_mask: Arc::new(std::sync::atomic::AtomicU16::new(0x1ff)),
        acquisition: None,
        kind: ObservationKind::NdArray,
        sample_revision: 18,
        format: SampleFormat::NdArray(format),
        diagnostic: Arc::new(Mutex::new(None)),
        stream_node_id: Arc::new(AtomicU32::new(20)),
        streaming: Arc::new(AtomicBool::new(true)),
        failed: Arc::new(AtomicBool::new(false)),
        pool: Some(Arc::clone(&pool)),
        captured,
        accept_frame: Arc::new(AtomicBool::new(true)),
        collect_group: Arc::new(AtomicBool::new(false)),
        last_header: None,
    };
    assert_eq!(pool.available.len(), SAMPLE_BUFFER_COUNT - 2);

    // An unsupported rank occupies the same byte count as the valid matrix,
    // so leaving the prior capture state could silently mislabel it.
    let mut invalid_shape = vec![1; spa::sys::SPA_NDARRAY_MAX_DIMENSIONS as usize + 1];
    invalid_shape[0] = 2;
    invalid_shape[1] = 2;
    let invalid = ndarray_capture_format_fixture(&invalid_shape, &["org.pipewireao.test/raw/1"]);
    let error = parse_ndarray_capture_format(Pod::from_bytes(&invalid).unwrap())
        .err()
        .unwrap();
    reject_sample_format(&mut capture, error.clone());
    assert!(matches!(capture.format, SampleFormat::None));
    assert!(capture.pool.is_none());
    assert!(capture.captured.is_empty());
    assert!(!capture.accept_frame.load(Ordering::Acquire));
    assert!(capture.failed.load(Ordering::Acquire));
    assert_eq!(capture.sample_revision, 18);
    assert_eq!(pool.available.len(), 0);

    let placement = Ok(ObservationPlacement::Ready(None));
    assert!(should_retire_sample_observation(
        Some(&placement),
        None,
        capture.failed.load(Ordering::Acquire),
    ));
    let diagnostic = capture.diagnostic.lock().unwrap().take();
    assert_eq!(diagnostic, Some(error.clone()));
    // Exercise the existing failed-observation retirement's latest-sample
    // operation; failure keeps the prior revision but invalidates its payload.
    samples.retire_frame(ObservationKind::NdArray, 10, diagnostic);
    assert!(samples.ndarray_frame(10).is_none());
    assert_eq!(samples.last_revision(ObservationKind::NdArray, 10), 17);
    assert_eq!(
        samples.poll_snapshot().invalidations,
        vec![(
            (ObservationKind::NdArray, 10),
            SampleInvalidation::Retired(Some(error))
        )]
    );
    assert_eq!(pool.available.len(), 0);
}

#[test]
fn rejected_video_format_clears_previous_gray8_capture() {
    let mut format = spa::param::video::VideoInfoRaw::default();
    format.set_format(spa::param::video::VideoFormat::GRAY8);
    format.set_size(spa::utils::Rectangle {
        width: 2,
        height: 2,
    });
    let pool = SampleBufferPool::new(4).unwrap();
    let captured = Arc::new(ArrayQueue::new(1));
    assert!(
        captured
            .push(CapturedSample::Video(CapturedVideoFrame {
                metadata_records: super::metadata::CapturedMetadata::default(),
                trigger_classification: None,
                optical_classification: None,
                acquisition: None,
                sample_revision: 7,
                header: None,
                width: 2,
                height: 2,
                format: VideoPixelFormat::Gray8,
                pixels: pool.acquire().unwrap(),
                pool: Arc::clone(&pool),
            }))
            .is_ok()
    );
    let mut capture = SampleCapture {
        accepted_classes: 0,
        selection_mask: Arc::new(std::sync::atomic::AtomicU16::new(0x1ff)),
        acquisition: None,
        kind: ObservationKind::Video,
        sample_revision: 7,
        format: SampleFormat::Video(format),
        diagnostic: Arc::new(Mutex::new(None)),
        stream_node_id: Arc::new(AtomicU32::new(20)),
        streaming: Arc::new(AtomicBool::new(true)),
        failed: Arc::new(AtomicBool::new(false)),
        pool: Some(Arc::clone(&pool)),
        captured,
        accept_frame: Arc::new(AtomicBool::new(true)),
        collect_group: Arc::new(AtomicBool::new(false)),
        last_header: None,
    };
    let error = "unsupported video sample pixel format: RGB".to_owned();
    reject_sample_format(&mut capture, error.clone());
    assert!(matches!(capture.format, SampleFormat::None));
    assert!(capture.pool.is_none());
    assert!(capture.captured.is_empty());
    assert!(!capture.accept_frame.load(Ordering::Acquire));
    assert!(capture.failed.load(Ordering::Acquire));
    assert_eq!(*capture.diagnostic.lock().unwrap(), Some(error));
    assert_eq!(capture.sample_revision, 7);
    assert_eq!(pool.available.len(), 0);
}

fn queue_output(loop_name: Option<&str>) -> NodeSnapshot {
    NodeSnapshot {
        id: 10,
        media_class: "Video/Source".into(),
        device_api: "pipewireao.queue".into(),
        queue_id: "detector-observation".into(),
        info_properties_received: true,
        info_properties: Arc::new(
            loop_name
                .map(|name| ("node.loop.name".into(), name.into()))
                .into_iter()
                .collect(),
        ),
        ..NodeSnapshot::default()
    }
}

#[test]
fn changed_queue_loop_retires_without_a_diagnostic_before_first_sample() {
    let mut node = queue_output(Some("observer-old"));
    node.media_class = "Data/Source".into();
    node.object_serial = Some(1010);
    let mut changed = node.clone();
    changed.info_properties = Arc::new(std::collections::BTreeMap::from([(
        "node.loop.name".into(),
        "observer-new".into(),
    )]));
    assert_eq!(
        (changed.id, changed.object_serial, &changed.queue_id),
        (node.id, node.object_serial, &node.queue_id)
    );
    let placement = sample_observation_placement(Some(&changed));
    assert!(should_retire_sample_observation(
        Some(&placement),
        Some("observer-old"),
        false,
    ));
    // This is the same diagnostic selection used by reconciliation for a
    // nonfailed stream whose otherwise valid placement has changed.
    let diagnostic = placement.as_ref().err().cloned();
    assert_eq!(diagnostic, None);
    let mut samples = LatestSamples::default();
    samples.retire_frame(ObservationKind::NdArray, changed.id, diagnostic);
    let poll = samples.poll_snapshot();
    assert!(poll.ndarray_frames.is_empty());
    assert_eq!(
        poll.invalidations,
        vec![(
            (ObservationKind::NdArray, node.id),
            SampleInvalidation::Retired(None)
        )]
    );
}

#[test]
fn retirement_takes_precedence_over_acquisition_boundary_in_either_order() {
    for diagnostic in [None, Some("sample stream failed".to_owned())] {
        for boundary_first in [false, true] {
            let mut samples = LatestSamples::default();
            if boundary_first {
                samples.retire_acquisition_boundary(10);
            }
            samples.retire_frame(ObservationKind::NdArray, 10, diagnostic.clone());
            if !boundary_first {
                samples.retire_acquisition_boundary(10);
            }
            assert_eq!(
                samples.poll_snapshot().invalidations,
                vec![(
                    (ObservationKind::NdArray, 10),
                    SampleInvalidation::Retired(diagnostic.clone())
                )]
            );
            assert!(samples.poll_snapshot().invalidations.is_empty());
        }
    }
    let mut samples = LatestSamples::default();
    samples.retire_acquisition_boundary(10);
    assert_eq!(
        samples.poll_snapshot().invalidations,
        vec![(
            (ObservationKind::NdArray, 10),
            SampleInvalidation::AcquisitionBoundary
        )]
    );
}

#[test]
fn sample_creation_waits_for_full_node_properties() {
    let mut node = NodeSnapshot {
        id: 10,
        media_class: "Video/Source".into(),
        ..NodeSnapshot::default()
    };
    assert_eq!(
        sample_observation_placement(Some(&node)),
        Ok(ObservationPlacement::Pending)
    );
    node = queue_output(Some("observer-loop"));
    assert_eq!(
        sample_observation_placement(Some(&node)),
        Ok(ObservationPlacement::Ready(Some("observer-loop".into())))
    );
    node.info_properties_received = false;
    assert_eq!(
        sample_observation_placement(Some(&node)),
        Ok(ObservationPlacement::Pending)
    );
}

#[test]
fn only_recognized_queue_outputs_inherit_loop_selection() {
    let node = queue_output(Some("observer-loop"));
    let mut other = node.clone();
    other.queue_id.clear();
    assert_eq!(
        sample_observation_placement(Some(&other)),
        Ok(ObservationPlacement::Ready(None))
    );
    other = node.clone();
    other.device_api = "other-device".into();
    assert_eq!(
        sample_observation_placement(Some(&other)),
        Ok(ObservationPlacement::Ready(None))
    );
    other = node.clone();
    other.media_class = "Video/Sink".into();
    assert_eq!(
        sample_observation_placement(Some(&other)),
        Ok(ObservationPlacement::Ready(None))
    );
    other = node;
    other.media_class = "Data/Source".into();
    assert_eq!(
        sample_observation_placement(Some(&other)),
        Ok(ObservationPlacement::Ready(Some("observer-loop".into())))
    );
}

#[test]
fn queues_without_an_advertised_loop_keep_default_placement() {
    assert_eq!(
        sample_observation_placement(Some(&queue_output(None))),
        Ok(ObservationPlacement::Ready(None))
    );
}

#[test]
fn queue_loop_selection_requires_an_exact_bounded_name() {
    for name in [
        "",
        "1234567890123456",
        "observer*",
        "observer?",
        "[observer]",
        "observer\\x",
        "!(rtc)",
        "@(observer)",
        "+(loop)",
        "a\0b",
        "éééééééé",
    ] {
        let error = sample_observation_placement(Some(&queue_output(Some(name)))).unwrap_err();
        assert!(error.contains("node 10"));
        assert!(error.contains("node.loop.name"));
    }
    for name in ["x", "123456789012345", "ééééééé"] {
        assert_eq!(
            sample_observation_placement(Some(&queue_output(Some(name)))),
            Ok(ObservationPlacement::Ready(Some(name.into())))
        );
    }
}

#[test]
fn queue_capture_properties_inherit_only_the_selected_loop() {
    for kind in [ObservationKind::Video, ObservationKind::NdArray] {
        let properties =
            stream::sample_stream_properties(kind, 10, "gui-test", Some("observer-loop"));
        assert_eq!(properties.get("node.loop.name"), Some("observer-loop"));
        assert_eq!(properties.get("node.name"), Some("gui-test"));
        assert_eq!(properties.get("target.object"), Some("10"));
        for key in [
            "node.group",
            "node.link-group",
            "node.driver",
            "node.loop.class",
        ] {
            assert_eq!(properties.get(key), None);
        }
        let properties = stream::sample_stream_properties(kind, 10, "gui-test", None);
        assert_eq!(properties.get("node.loop.name"), None);
    }
}

#[test]
fn loop_changes_removal_and_invalid_selection_retire_the_capture() {
    let selected = sample_observation_placement(Some(&queue_output(Some("observer-loop"))));
    assert!(!should_retire_sample_observation(
        Some(&selected),
        Some("observer-loop"),
        false
    ));
    assert!(should_retire_sample_observation(
        Some(&selected),
        Some("old-loop"),
        false
    ));
    assert!(should_retire_sample_observation(
        Some(&selected),
        None,
        false
    ));
    assert!(should_retire_sample_observation(
        Some(&selected),
        Some("observer-loop"),
        true
    ));

    let removed = sample_observation_placement(Some(&queue_output(None)));
    assert!(should_retire_sample_observation(
        Some(&removed),
        Some("observer-loop"),
        false
    ));
    assert!(!should_retire_sample_observation(
        Some(&removed),
        None,
        false
    ));
    let invalid = sample_observation_placement(Some(&queue_output(Some("observer*"))));
    assert!(should_retire_sample_observation(
        Some(&invalid),
        Some("observer-loop"),
        false
    ));
}

#[test]
fn gone_sources_and_reconnect_discovery_retire_prior_placement() {
    let gone = sample_observation_placement(None);
    assert!(should_retire_sample_observation(
        Some(&gone),
        Some("observer-loop"),
        false
    ));
    assert!(should_retire_sample_observation(
        None,
        Some("observer-loop"),
        false
    ));

    let mut replacement = queue_output(Some("replacement"));
    replacement.info_properties_received = false;
    let pending = sample_observation_placement(Some(&replacement));
    assert_eq!(pending, Ok(ObservationPlacement::Pending));
    assert!(should_retire_sample_observation(
        Some(&pending),
        Some("observer-loop"),
        false
    ));
    replacement.info_properties_received = true;
    let ready = sample_observation_placement(Some(&replacement));
    assert_eq!(
        ready,
        Ok(ObservationPlacement::Ready(Some("replacement".into())))
    );
    assert!(!should_retire_sample_observation(
        Some(&ready),
        Some("replacement"),
        false
    ));
}

#[test]
fn packed_video_chunk_accepts_zero_stride_as_row_width() {
    assert_eq!(video_stride(0, 3), Some(3));
    let source = [1, 2, 3, 4, 5, 6];
    let mut destination = [0; 6];
    copy_chunk_rows(&source, 0, 6, 3, 3, 2, &mut destination).unwrap();
    assert_eq!(destination, source);
}

#[test]
fn video_chunk_copy_handles_wrapped_pipewire_storage() {
    let source = [5, 6, 1, 2, 3, 4];
    let mut destination = [0; 6];
    copy_chunk_rows(&source, 2, 6, 3, 3, 2, &mut destination).unwrap();
    assert_eq!(destination, [1, 2, 3, 4, 5, 6]);
}

#[test]
fn ndarray_chunk_copy_handles_wrapped_pipewire_storage() {
    let source = [4, 5, 1, 2, 3];
    let mut destination = [0; 5];
    copy_chunk_bytes(&source, 2, 5, &mut destination).unwrap();
    assert_eq!(destination, [1, 2, 3, 4, 5]);
}

#[test]
fn format_generations_keep_recycled_buffers_separate() {
    let old_pool = SampleBufferPool::new(4).unwrap();
    let old_bytes = old_pool.acquire().unwrap();
    let retained = ReusableBytes {
        bytes: old_bytes,
        pool: Some(Arc::clone(&old_pool)),
    };
    let replacement_pool = SampleBufferPool::new(8).unwrap();

    drop(retained);

    assert_eq!(old_pool.available.len(), SAMPLE_BUFFER_COUNT);
    for _ in 0..SAMPLE_BUFFER_COUNT {
        assert_eq!(replacement_pool.acquire().unwrap().len(), 8);
    }
}

#[test]
fn sample_pool_discards_a_buffer_with_the_wrong_size() {
    let pool = SampleBufferPool::new(8).unwrap();
    let buffer = pool.acquire().unwrap();
    assert_eq!(pool.available.len(), SAMPLE_BUFFER_COUNT - 1);

    pool.recycle(vec![0; 4].into());
    assert_eq!(pool.available.len(), SAMPLE_BUFFER_COUNT - 1);

    pool.recycle(buffer);
    assert_eq!(pool.available.len(), SAMPLE_BUFFER_COUNT);
}

#[test]
fn retiring_one_observation_kind_preserves_the_other_latest_frame() {
    let video_pool = SampleBufferPool::new(1).unwrap();
    let ndarray_pool = SampleBufferPool::new(1).unwrap();
    let mut samples = LatestSamples::default();
    samples.set_ndarray_interests([(10, 1)].into());
    samples.replace_video_frame(
        10,
        VideoFrameSnapshot {
            metadata_records: Vec::new(),
            trigger_classification: None,
            optical_classification: None,
            acquisition: None,
            node_id: 10,
            sample_revision: 1,
            header: None,
            width: 1,
            height: 1,
            format: VideoPixelFormat::Gray8,
            pixels: Arc::new(ReusableBytes {
                bytes: video_pool.acquire().unwrap(),
                pool: Some(Arc::clone(&video_pool)),
            }),
        },
    );
    samples.replace_ndarray_frame(
        10,
        NdArrayFrameSnapshot {
            metadata_records: Vec::new(),
            trigger_classification: None,
            optical_classification: None,
            acquisition: None,
            node_id: 10,
            sample_revision: 1,
            header: None,
            native_shape: vec![1, 1],
            native_rank: 2,
            rows: 1,
            columns: 1,
            element_type: spa::param::format::ElementType::F32Le,
            layout: spa::param::format::NdArrayLayout::RowMajor,
            schema: "org.pipewireao.test/scalar/1".into(),
            bytes: Arc::new(ReusableBytes {
                bytes: ndarray_pool.acquire().unwrap(),
                pool: Some(Arc::clone(&ndarray_pool)),
            }),
        },
    );

    samples.retire_frame(
        ObservationKind::Video,
        10,
        Some("sample stream failed".into()),
    );

    assert!(samples.video_frame(10).is_none());
    assert!(samples.ndarray_frame(10).is_some());
    assert_eq!(samples.last_revision(ObservationKind::Video, 10), 1);
    assert_eq!(
        samples.poll_snapshot().invalidations,
        vec![(
            (ObservationKind::Video, 10),
            SampleInvalidation::Retired(Some("sample stream failed".into()))
        )]
    );
}

#[test]
fn retired_stream_revisions_continue_until_source_removal() {
    let video_pool = SampleBufferPool::new(1).unwrap();
    let ndarray_pool = SampleBufferPool::new(4).unwrap();
    let mut samples = LatestSamples::default();
    samples.set_ndarray_interests([(10, 1)].into());
    samples.replace_video_frame(
        10,
        VideoFrameSnapshot {
            metadata_records: Vec::new(),
            trigger_classification: None,
            optical_classification: None,
            acquisition: None,
            node_id: 10,
            sample_revision: 17,
            header: None,
            width: 1,
            height: 1,
            format: VideoPixelFormat::Gray8,
            pixels: Arc::new(ReusableBytes {
                bytes: video_pool.acquire().unwrap(),
                pool: Some(Arc::clone(&video_pool)),
            }),
        },
    );
    samples.replace_ndarray_frame(
        10,
        NdArrayFrameSnapshot {
            metadata_records: Vec::new(),
            trigger_classification: None,
            optical_classification: None,
            acquisition: None,
            node_id: 10,
            sample_revision: 23,
            header: None,
            native_shape: vec![1, 1],
            native_rank: 2,
            rows: 1,
            columns: 1,
            element_type: spa::param::format::ElementType::F32Le,
            layout: spa::param::format::NdArrayLayout::RowMajor,
            schema: "test/matrix/1".into(),
            bytes: Arc::new(ReusableBytes {
                bytes: ndarray_pool.acquire().unwrap(),
                pool: Some(Arc::clone(&ndarray_pool)),
            }),
        },
    );

    for kind in [ObservationKind::Video, ObservationKind::NdArray] {
        let previous = samples.last_revision(kind, 10);
        samples.retire_frame(kind, 10, None);
        let mut replacement_capture_revision = samples.last_revision(kind, 10);
        assert_eq!(replacement_capture_revision, previous);
        assert_eq!(
            next_sample_revision(&mut replacement_capture_revision),
            previous + 1
        );
    }
    assert_eq!(samples.poll_snapshot().invalidations.len(), 2);
    samples.remove_source_frames(10);
    assert_eq!(samples.last_revision(ObservationKind::Video, 10), 0);
    assert_eq!(samples.last_revision(ObservationKind::NdArray, 10), 0);
}

#[test]
fn retirement_and_recovery_frames_share_one_atomic_poll_snapshot() {
    let video_pool = SampleBufferPool::new(1).unwrap();
    let frame = |revision| VideoFrameSnapshot {
        metadata_records: Vec::new(),
        trigger_classification: None,
        optical_classification: None,
        acquisition: None,
        node_id: 10,
        sample_revision: revision,
        header: None,
        width: 1,
        height: 1,
        format: VideoPixelFormat::Gray8,
        pixels: Arc::new(ReusableBytes {
            bytes: vec![revision as u8].into(),
            pool: Some(Arc::clone(&video_pool)),
        }),
    };
    let mut samples = LatestSamples::default();
    samples.replace_video_frame(10, frame(17));
    samples.retire_frame(ObservationKind::Video, 10, Some("stream failed".into()));
    samples.replace_video_frame(10, frame(18));

    let poll = samples.poll_snapshot();
    assert_eq!(poll.invalidations.len(), 1);
    assert_eq!(poll.video_frames[&10].sample_revision, 18);

    samples.replace_video_frame(10, frame(19));
    assert_eq!(poll.video_frames[&10].sample_revision, 18);
    let next_poll = samples.poll_snapshot();
    assert!(next_poll.invalidations.is_empty());
    assert_eq!(next_poll.video_frames[&10].sample_revision, 19);
}

#[test]
fn sample_revision_advances_for_each_capture() {
    let mut sample_revision = 0;
    assert_eq!(next_sample_revision(&mut sample_revision), 1);
    assert_eq!(next_sample_revision(&mut sample_revision), 2);
}

#[test]
fn replacement_stream_first_revision_exceeds_retired_frame() {
    let pool = SampleBufferPool::new(1).unwrap();
    let mut samples = LatestSamples::default();
    samples.replace_video_frame(
        10,
        VideoFrameSnapshot {
            metadata_records: Vec::new(),
            trigger_classification: None,
            optical_classification: None,
            acquisition: None,
            node_id: 10,
            sample_revision: 17,
            header: None,
            width: 1,
            height: 1,
            format: VideoPixelFormat::Gray8,
            pixels: Arc::new(ReusableBytes {
                bytes: pool.acquire().unwrap(),
                pool: Some(Arc::clone(&pool)),
            }),
        },
    );
    let previous_revision = samples.video_frame(10).unwrap().sample_revision;
    samples.retire_frame(ObservationKind::Video, 10, None);
    let mut replacement_capture_revision = samples.last_revision(ObservationKind::Video, 10);
    let first_replacement_revision = next_sample_revision(&mut replacement_capture_revision);
    assert!(first_replacement_revision > previous_revision);
}

#[test]
fn sample_pool_rejects_unbounded_storage_requests() {
    assert!(SampleBufferPool::new(0).is_err());
    assert!(SampleBufferPool::new(MAX_SAMPLE_BYTE_COUNT + 1).is_err());
}

#[test]
fn sample_pool_rejects_above_worker_byte_limit_before_allocating_storage() {
    const BRIDGE_BYTE_LIMIT: usize = 8 * 1024 * 1024;
    let samples = LatestSamples::with_sample_byte_limit(BRIDGE_BYTE_LIMIT).unwrap();
    for rejected in [BRIDGE_BYTE_LIMIT + 1, MAX_SAMPLE_BYTE_COUNT, usize::MAX] {
        assert!(SampleBufferPool::with_byte_limit(rejected, samples.sample_byte_limit()).is_err());
    }
    let pool =
        SampleBufferPool::with_byte_limit(BRIDGE_BYTE_LIMIT, samples.sample_byte_limit()).unwrap();
    assert_eq!(pool.byte_count, BRIDGE_BYTE_LIMIT);
    assert_eq!(pool.available.len(), SAMPLE_BUFFER_COUNT);
    for _ in 0..SAMPLE_BUFFER_COUNT {
        assert_eq!(pool.acquire().unwrap().len(), BRIDGE_BYTE_LIMIT);
    }
}

#[test]
fn sample_byte_limit_is_validated_and_native_default_remains_128_mib() {
    assert!(LatestSamples::with_sample_byte_limit(0).is_err());
    assert!(LatestSamples::with_sample_byte_limit(MAX_SAMPLE_BYTE_COUNT + 1).is_err());
    assert!(LatestSamples::with_sample_byte_limit(1).is_ok());
    assert!(LatestSamples::with_sample_byte_limit(MAX_SAMPLE_BYTE_COUNT).is_ok());
    assert_eq!(
        LatestSamples::default().sample_byte_limit(),
        MAX_SAMPLE_BYTE_COUNT
    );
    // Native capture still admits formats above the bridge's optional cap.
    assert!(SampleBufferPool::new(8 * 1024 * 1024 + 1).is_ok());
    let mut samples = LatestSamples::with_sample_byte_limit(8 * 1024 * 1024).unwrap();
    samples.clear();
    assert_eq!(samples.sample_byte_limit(), 8 * 1024 * 1024);
}

#[test]
fn desired_observations_share_a_source_and_move_one_binding_independently() {
    let mut desired = DesiredSampleObservations::new();
    let layout = ObservationId::new("wavefront-sensor", ViewBinding::Layout);
    let slopes = ObservationId::new("wavefront-sensor", ViewBinding::Slopes);
    set_desired_sample_observation(
        &mut desired,
        ObservationKind::NdArray,
        layout.clone(),
        Some(10),
    );
    set_desired_sample_observation(
        &mut desired,
        ObservationKind::NdArray,
        slopes.clone(),
        Some(10),
    );

    assert_eq!(desired[&(ObservationKind::NdArray, 10)].len(), 2);

    set_desired_sample_observation(
        &mut desired,
        ObservationKind::NdArray,
        layout.clone(),
        Some(11),
    );
    assert_eq!(
        desired[&(ObservationKind::NdArray, 10)],
        HashSet::from([slopes.clone()])
    );
    assert_eq!(
        desired[&(ObservationKind::NdArray, 11)],
        HashSet::from([layout])
    );

    set_desired_sample_observation(&mut desired, ObservationKind::NdArray, slopes, None);
    assert!(!desired.contains_key(&(ObservationKind::NdArray, 10)));
    assert!(desired.contains_key(&(ObservationKind::NdArray, 11)));
}

#[test]
fn sample_links_require_an_unambiguous_port() {
    let one = HashMap::from([(
        20,
        PortSnapshot {
            id: 20,
            object_serial: None,
            node_id: 10,
            name: "output".into(),
            direction: Direction::Output,
        },
    )]);
    assert_eq!(
        unique_sample_port(&one, 10, Direction::Output, "source"),
        Ok(20)
    );

    let multiple = HashMap::from([
        (20, one[&20].clone()),
        (
            21,
            PortSnapshot {
                id: 21,
                object_serial: None,
                node_id: 10,
                name: "monitor".into(),
                direction: Direction::Output,
            },
        ),
    ]);
    assert!(
        unique_sample_port(&multiple, 10, Direction::Output, "source")
            .unwrap_err()
            .contains("multiple")
    );
}

#[test]
fn port_observation_native_reconciliation_removes_stale_subscription_only() {
    use pipewireao_gui::client::PortObservation;
    let mut model = PipeWireGraphState {
        core_cookie: None,
        generation: 1,
        revision: 0,
        connection_status: super::super::ConnectionStatus::Connected,
        clients: HashMap::new(),
        nodes: HashMap::from([(
            10,
            NodeSnapshot {
                id: 10,
                object_serial: Some(1010),
                name: "queue-output".into(),
                media_class: "Data/Source".into(),
                device_api: "pipewireao.queue".into(),
                queue_id: "queue".into(),
                info_properties: std::sync::Arc::new(std::collections::BTreeMap::from([
                    ("queue.storage".into(), "copy".into()),
                    ("queue.overflow".into(), "drop-oldest".into()),
                    ("queue.max-buffers".into(), "1".into()),
                ])),
                ..NodeSnapshot::default()
            },
        )]),
        ports: HashMap::from([(
            20,
            PortSnapshot {
                id: 20,
                object_serial: Some(2020),
                node_id: 10,
                name: "output".into(),
                direction: Direction::Output,
            },
        )]),
        links: HashMap::new(),
        diagnostic: None,
    };
    let snapshot = model.observation_snapshot();
    let port =
        PortObservation::resolve(&snapshot, snapshot.nodes[0].identity.unwrap(), 20).unwrap();
    let selected = ObservationId::new("selected-port", ViewBinding::Source);
    let configured = ObservationId::new("configured-view", ViewBinding::Source);
    let state = SampleObservationState::new(Arc::new(Mutex::new(LatestSamples::default())));
    set_desired_sample_observation(
        &mut state.desired.borrow_mut(),
        ObservationKind::NdArray,
        selected.clone(),
        Some(10),
    );
    set_desired_sample_observation(
        &mut state.desired.borrow_mut(),
        ObservationKind::NdArray,
        configured.clone(),
        Some(10),
    );
    state.ports.borrow_mut().insert(selected.clone(), port);
    invalidate_port_observations(&state, &snapshot);
    assert_eq!(
        state.desired.borrow()[&(ObservationKind::NdArray, 10)].len(),
        2
    );
    model.ports.get_mut(&20).unwrap().object_serial = Some(9999);
    invalidate_port_observations(&state, &model.observation_snapshot());
    assert!(state.ports.borrow().is_empty());
    assert_eq!(
        state.desired.borrow()[&(ObservationKind::NdArray, 10)],
        HashSet::from([configured])
    );
}

#[test]
fn ordinary_observation_uses_each_timer_tick_despite_small_wakeup_jitter() {
    let samples = Arc::new(Mutex::new(LatestSamples::default()));
    let observations = SampleObservationState::new(samples);
    let period = Duration::from_millis(33);
    observations.set_display_period(period);
    let origin = Instant::now();
    observations.next_display.set(origin);
    assert!(observations.presentation_due(origin + period + Duration::from_micros(200), period));
    // The next absolute timer tick can wake slightly earlier relative to the
    // previous callback. It is still a complete scheduled observation period.
    assert!(
        observations.presentation_due(origin + 2 * period + Duration::from_micros(100), period)
    );
    assert!(observations.presentation_due(origin + 3 * period, period));
    // A faster coherent collection timer still decimates presentation.
    assert!(!observations.presentation_due(
        origin + 3 * period + Duration::from_millis(2),
        Duration::from_millis(2)
    ));
    assert!(observations.presentation_due(origin + 4 * period, Duration::from_millis(2)));
}

#[test]
fn sample_independent_layouts_reject_incompatible_peer_size() {
    let ours = sample_stream_parameters(ObservationKind::NdArray)
        .unwrap()
        .remove(2);
    let Value::Object(mut peer) = PodDeserializer::deserialize_any_from(&ours).unwrap().1 else {
        panic!()
    };
    peer.properties
        .iter_mut()
        .find(|p| p.key == spa::sys::SPA_PARAM_META_size)
        .unwrap()
        .value = Value::Int(96);
    let peer = PodSerializer::serialize(std::io::Cursor::new(Vec::new()), &Value::Object(peer))
        .unwrap()
        .0
        .into_inner();
    let mut storage = [0u64; 128];
    let mut builder = std::mem::MaybeUninit::<spa::sys::spa_pod_builder>::uninit();
    let mut result = std::ptr::null_mut();
    unsafe {
        spa::sys::spa_pod_builder_init(
            builder.as_mut_ptr(),
            storage.as_mut_ptr().cast(),
            std::mem::size_of_val(&storage) as u32,
        );
        assert!(
            spa::sys::spa_pod_filter(
                builder.as_mut_ptr(),
                &mut result,
                Pod::from_bytes(&peer).unwrap().as_raw_ptr(),
                Pod::from_bytes(&ours).unwrap().as_raw_ptr()
            ) < 0
        );
    }
}

#[test]
fn ndarray_capture_admits_bounded_three_axis_quantity_packets_without_flattening() {
    let bytes = ndarray_capture_format_fixture(&[2, 3, 5], &["test/pupil-field/1"]);
    let (_, Value::Object(mut object)) = PodDeserializer::deserialize_any_from(&bytes).unwrap()
    else {
        panic!("format")
    };
    object
        .properties
        .iter_mut()
        .find(|property| property.key == spa::sys::SPA_FORMAT_NDARRAY_elementType)
        .unwrap()
        .value = Value::Id(spa::utils::Id(
        spa::param::format::ElementType::F32Le.as_raw(),
    ));
    let bytes = PodSerializer::serialize(std::io::Cursor::new(Vec::new()), &Value::Object(object))
        .unwrap()
        .0
        .into_inner();
    let parsed = parse_ndarray_capture_format(Pod::from_bytes(&bytes).unwrap()).unwrap();
    assert_eq!(parsed.native.shape(), &[2, 3, 5]);
    assert_eq!(parsed.display_shape, [3, 5]);
    assert_eq!(parsed.native.byte_count(), 120);
    assert_eq!(
        parsed.native.element_type(),
        spa::param::format::ElementType::F32Le
    );
    assert_eq!(parsed.schema, "test/pupil-field/1");
}

#[test]
fn independent_record_size_negotiation_rejects_old_properties_capacities() {
    let ours = sample_stream_parameters(ObservationKind::NdArray)
        .unwrap()
        .pop()
        .unwrap();
    for capacity in [8, 16, 24, 64, 128, 3968, 4096] {
        let Value::Object(mut peer) = PodDeserializer::deserialize_any_from(&ours).unwrap().1
        else {
            panic!("Meta");
        };
        peer.properties
            .iter_mut()
            .find(|property| property.key == spa::sys::SPA_PARAM_META_size)
            .unwrap()
            .value = Value::Int(capacity);
        let peer = PodSerializer::serialize(std::io::Cursor::new(Vec::new()), &Value::Object(peer))
            .unwrap()
            .0
            .into_inner();
        let mut storage = [0u64; 128];
        let mut builder = std::mem::MaybeUninit::<spa::sys::spa_pod_builder>::uninit();
        let mut result = std::ptr::null_mut();
        unsafe {
            spa::sys::spa_pod_builder_init(
                builder.as_mut_ptr(),
                storage.as_mut_ptr().cast(),
                std::mem::size_of_val(&storage) as u32,
            );
            let status = spa::sys::spa_pod_filter(
                builder.as_mut_ptr(),
                &mut result,
                Pod::from_bytes(&peer).unwrap().as_raw_ptr(),
                Pod::from_bytes(&ours).unwrap().as_raw_ptr(),
            );
            assert_eq!(status >= 0, capacity == 24);
            if capacity != 24 {
                continue;
            }
            spa::sys::spa_pod_fixate(result);
            let object = Pod::from_raw(result).as_object().unwrap();
            let size = object
                .props()
                .find(|property| property.key().0 == spa::sys::SPA_PARAM_META_size)
                .unwrap();
            let mut values = 0;
            let mut type_ = 0;
            let pod =
                spa::sys::spa_pod_get_values(size.value().as_raw_ptr(), &mut values, &mut type_);
            assert_eq!(Pod::from_raw(pod).get_int().unwrap(), capacity);
        }
    }
}

#[test]
fn rejected_metadata_invalidates_before_capture_while_idle_sources_remain_subscribed() {
    let samples = Mutex::new(LatestSamples::default());
    let rejected = (ObservationKind::Video, 49);
    let idle = (ObservationKind::Video, 59);
    let negotiating = (ObservationKind::Video, 69);
    let error = "invalid source metadata profile";
    let profiles = SourceMetadataProfiles::from([
        (50, (49, Some(501), Some(Err(error.into())))),
        (60, (59, Some(601), Some(Ok(vec![])))),
        (70, (69, Some(701), None)),
    ]);
    let placement = Ok(ObservationPlacement::Ready(None));
    let rejected_setup = sample_observation_setup(
        &samples,
        rejected,
        &placement,
        &source_metadata_profile(&profiles, rejected.1),
    );
    assert!(matches!(rejected_setup, Err(message) if message == error));
    assert!(
        sample_observation_setup(
            &samples,
            idle,
            &placement,
            &source_metadata_profile(&profiles, idle.1),
        )
        .unwrap()
        .is_some()
    );
    assert!(
        sample_observation_setup(
            &samples,
            negotiating,
            &placement,
            &source_metadata_profile(&profiles, negotiating.1),
        )
        .unwrap()
        .is_none()
    );
    let snapshot = samples.into_inner().unwrap().poll_snapshot();
    assert!(snapshot.video_frames.is_empty());
    assert_eq!(
        snapshot.invalidations,
        [(rejected, SampleInvalidation::Retired(Some(error.into())))]
    );
}

#[test]
fn active_metadata_profile_survives_pending_refresh_of_same_exact_port() {
    let layout = vec![parameters::MetadataLayout {
        type_id: spa::sys::SPA_META_Header,
        size: size_of::<spa::sys::spa_meta_header>() as u32,
    }];
    let port = (50, Some(501));
    let mut profiles = SourceMetadataProfiles::from([(50, (49, port.1, Some(Ok(layout.clone()))))]);
    assert!(metadata_matches_observation(
        Some(&source_metadata_profile(&profiles, 49)),
        port,
        &layout
    ));
    profiles.get_mut(&50).unwrap().2 = None;
    let pending = source_metadata_profile(&profiles, 49);
    assert!(matches!(pending, SourceMetadataProfile::Pending(_)));
    assert!(metadata_matches_observation(Some(&pending), port, &layout));
    // A new attachment cannot start until the complete profile is ready.
    assert!(!matches!(pending, SourceMetadataProfile::Ready(_, _)));
    profiles.get_mut(&50).unwrap().2 = Some(Ok(layout.clone()));
    assert!(metadata_matches_observation(
        Some(&source_metadata_profile(&profiles, 49)),
        port,
        &layout
    ));
}

#[test]
fn active_metadata_profile_retires_for_changed_error_missing_or_replaced_sources() {
    let layout = vec![parameters::MetadataLayout {
        type_id: spa::sys::SPA_META_Header,
        size: size_of::<spa::sys::spa_meta_header>() as u32,
    }];
    let mut changed_layout = layout.clone();
    changed_layout.push(parameters::MetadataLayout {
        type_id: spa::sys::SPA_META_AcquisitionIdentity,
        size: size_of::<spa::sys::spa_meta_acquisition_identity>() as u32,
    });
    let port = (50, Some(501));
    for profiles in [
        SourceMetadataProfiles::new(),
        SourceMetadataProfiles::from([(50, (49, Some(501), Some(Ok(changed_layout))))]),
        SourceMetadataProfiles::from([(
            50,
            (49, Some(501), Some(Err("invalid source metadata".into()))),
        )]),
        // Reused global ID, new incarnation, including during a pending pass.
        SourceMetadataProfiles::from([(50, (49, Some(502), None))]),
        SourceMetadataProfiles::from([(50, (49, Some(502), Some(Ok(layout.clone()))))]),
        SourceMetadataProfiles::from([(52, (49, Some(501), None))]),
        SourceMetadataProfiles::from([(52, (49, Some(501), Some(Ok(layout.clone()))))]),
        // An unknown incarnation cannot inherit an existing validated profile.
        SourceMetadataProfiles::from([(50, (49, None, None))]),
        SourceMetadataProfiles::from([(50, (49, None, Some(Ok(layout.clone()))))]),
        // Ambiguous output ports and a reassigned node cannot preserve the binding.
        SourceMetadataProfiles::from([(50, (49, Some(501), None)), (52, (49, Some(502), None))]),
        SourceMetadataProfiles::from([(50, (53, Some(501), None))]),
    ] {
        let profile = source_metadata_profile(&profiles, 49);
        assert!(
            !metadata_matches_observation(Some(&profile), port, &layout),
            "{profile:?}"
        );
    }
}

#[test]
fn metadata_profile_requires_known_port_serial_even_for_ready_unknown_incarnations() {
    let layout = vec![parameters::MetadataLayout {
        type_id: spa::sys::SPA_META_Header,
        size: size_of::<spa::sys::spa_meta_header>() as u32,
    }];
    let unknown = (50, None);
    let ready = SourceMetadataProfile::Ready(unknown, layout.clone());
    assert!(!metadata_matches_observation(
        Some(&ready),
        unknown,
        &layout
    ));
    assert!(!metadata_matches_observation(
        Some(&ready),
        (50, Some(501)),
        &layout
    ));
    let profiles = SourceMetadataProfiles::from([(50, (49, None, Some(Ok(layout))))]);
    assert!(matches!(
        source_metadata_profile(&profiles, 49),
        SourceMetadataProfile::Error(_)
    ));
}

#[test]
#[ignore = "requires PIPEWIREAO_GUI_REGISTRY_TEST_REMOTE naming a test-owned native daemon"]
fn grouped_first_link_preserves_the_metadata_port_between_presentations() {
    use crate::pipewire_worker::ConnectionStatus;
    let remote = std::env::var("PIPEWIREAO_GUI_REGISTRY_TEST_REMOTE").unwrap();
    let loop_ = pw::main_loop::MainLoopRc::new(None).unwrap();
    let context = pw::context::ContextRc::new(&loop_, None).unwrap();
    let core = context
        .connect_rc(Some(pw::properties::properties! {
            "remote.name" => remote.as_str(),
        }))
        .unwrap();
    // Drive the real worker with synthetic registry snapshots, holding dispatch
    // until after checking which Link requests obtained a local proxy.
    let state = Rc::new(SampleObservationState::new(Arc::default()));
    state.link_factory.set(Some(50)); // The synthetic registry supplies a direct factory.
    let pending = state.clone();
    let connection = core.clone();
    let _listener = core
        .add_listener_local()
        .done(move |id, sequence| {
            if id == pw::core::PW_ID_CORE {
                assert_eq!(
                    pending.advance_retiring_observations(&connection, sequence),
                    None
                );
            }
        })
        .register();
    let drain = || {
        let deadline = Instant::now() + Duration::from_secs(3);
        while state.has_retiring_observations() {
            assert!(Instant::now() < deadline);
            loop_
                .loop_()
                .iterate(pw::loop_::Timeout::Finite(Duration::from_millis(5)));
        }
    };
    let model = Rc::new(RefCell::new(PipeWireGraphState {
        generation: 1,
        core_cookie: None,
        revision: 0,
        connection_status: ConnectionStatus::Connected,
        clients: HashMap::new(),
        nodes: HashMap::new(),
        ports: HashMap::new(),
        links: HashMap::new(),
        diagnostic: None,
    }));
    let kind = ObservationKind::NdArray;
    for (id, view, role) in [
        (10, "pending", ViewBinding::Source),
        (11, "pending", ViewBinding::Flux),
        (12, "ready", ViewBinding::Source),
        (13, "ready", ViewBinding::Flux),
    ] {
        let mut node = queue_output(None);
        node.id = id;
        model.borrow_mut().nodes.insert(id, node);
        state.set_source_metadata(id + 10, id, Some(u64::from(id)), Some(Ok(vec![])));
        set_sample_observation(
            &core,
            &state,
            kind,
            ObservationId::new(view, role),
            Some(id),
            &model.borrow().nodes,
            None,
        )
        .unwrap();
    }
    state.set_display_period(Duration::from_secs(60));
    assert!(state.presentation_due(Instant::now(), Duration::from_secs(60)));
    for id in [12, 13] {
        let active = state.active.borrow();
        let observation = &active[&(kind, id)];
        observation.streaming.store(true, Ordering::Release);
        observation.link_active.store(true, Ordering::Release);
    }
    let period = state.collection_period();
    assert!(period < state.display_period.get());
    let latest = GraphSnapshots::default();
    let notify: NativeNotifier = Arc::new(|| {});
    let tick = || update_sample_observations(&core, &state, &model, &latest, &notify, period);
    let linked = || state.active.borrow()[&(kind, 10)].link.borrow().is_some();
    state.active.borrow()[&(kind, 10)]
        .stream_node_id
        .store(30, Ordering::Release);
    let port = |id, serial| PortSnapshot {
        id,
        object_serial: Some(serial),
        node_id: 10,
        name: "output".into(),
        direction: Direction::Output,
    };
    model.borrow_mut().ports.insert(20, port(20, 10));
    tick();
    assert!(!linked());
    state.remove_port_metadata(20);
    model.borrow_mut().ports.remove(&20);
    model.borrow_mut().ports.insert(
        31,
        PortSnapshot {
            id: 31,
            node_id: 30,
            direction: Direction::Input,
            ..port(31, 30)
        },
    );
    for id in [24, 20] {
        model.borrow_mut().ports.insert(id, port(id, 100));
        state.set_source_metadata(id, 10, Some(100), Some(Ok(vec![])));
        tick();
        assert!(
            !linked(),
            "submitted replacement Port {id} with old metadata"
        );
        assert_eq!(
            state.active.borrow()[&(kind, 10)].metadata_port,
            (20, Some(10))
        );
        state.remove_port_metadata(id);
        model.borrow_mut().ports.remove(&id);
    }
    assert_eq!(state.collection_period(), period);
    model.borrow_mut().ports.insert(20, port(20, 100));
    state.set_source_metadata(20, 10, Some(100), Some(Ok(vec![])));
    state.set_display_period(Duration::from_secs(60));
    tick();
    assert!(!state.active.borrow().contains_key(&(kind, 10)));
    assert!(state.has_retiring_observations());
    drain();
    state.set_display_period(Duration::from_secs(60));
    tick();
    {
        let active = state.active.borrow();
        let fresh = &active[&(kind, 10)];
        assert_eq!(fresh.metadata_port, (20, Some(100)));
        fresh.stream_node_id.store(30, Ordering::Release);
    }
    tick();
    assert!(linked());
    assert_eq!(state.remove_source(&core, 10), None);
    drain();
    assert!(!state.active.borrow().contains_key(&(kind, 10)));
    for id in [12, 13] {
        assert!(state.active.borrow().contains_key(&(kind, id)));
    }
}

#[test]
fn pending_sample_link_requires_an_exact_source_and_ready_input() {
    let output = PortSnapshot {
        id: 20,
        object_serial: Some(u64::MAX - 1),
        node_id: 10,
        direction: Direction::Output,
        name: "source".into(),
    };
    let input = PortSnapshot {
        id: 31,
        node_id: 30,
        direction: Direction::Input,
        name: "input".into(),
        object_serial: Some(31),
    };
    let selected = (output.id, output.object_serial);
    let mut ports = HashMap::from([(20, output.clone()), (31, input)]);
    assert!(sample_ports_ready(&ports, 10, selected, 30));
    assert!(!sample_ports_ready(&ports, 10, selected, 32));
    assert!(!sample_ports_ready(&ports, 11, selected, 30));
    for replacement in [
        PortSnapshot {
            object_serial: None,
            ..output.clone()
        },
        PortSnapshot {
            object_serial: Some(42),
            ..output.clone()
        },
        PortSnapshot {
            direction: Direction::Input,
            ..output.clone()
        },
    ] {
        ports.insert(20, replacement);
        assert!(!sample_ports_ready(&ports, 10, selected, 30));
        assert!(!sample_ports_ready(&ports, 10, (20, None), 30));
    }
    ports.remove(&20);
    ports.insert(24, PortSnapshot { id: 24, ..output });
    assert!(!sample_ports_ready(&ports, 10, selected, 30));
    assert!(sample_ports_ready(&ports, 10, (24, selected.1), 30));
}

#[test]
fn managed_link_survives_pause_but_not_replacement_or_loss() {
    let managed = ManagedObservation::new(7);
    let now = Instant::now();
    let later = managed.deadline + Duration::from_secs(1);
    assert_eq!(managed.active(None, now), Ok(false));
    assert!(managed.active(None, later).is_err());
    let mut link = crate::pipewire_worker::LinkSnapshot {
        id: 11,
        object_serial: Some(12),
        output_node_id: 1,
        output_port_id: 2,
        input_node_id: 3,
        input_port_id: 4,
        state: "active".into(),
    };
    assert_eq!(managed.active(Some(&link), now), Ok(true));
    link.state = "paused".into();
    assert_eq!(managed.active(Some(&link), later), Ok(false));
    link.state = "active".into();
    assert_eq!(managed.active(Some(&link), later), Ok(true));
    link.object_serial = Some(13);
    assert!(managed.active(Some(&link), later).is_err());
    assert!(managed.active(None, later).is_err());
}
