use super::{assembly::Assembler, projection::*};
use crate::{
    bridge_pod::{self, Value},
    client::*,
};

fn source() -> NodeIdentity {
    NodeIdentity::with_object_serial(ConnectionGeneration(7), 42, Some(u64::MAX))
}
fn metadata_value(
    kind: ObservationKind,
    shape: &[u32],
    element: u32,
    layout: u32,
    revision: u64,
) -> Value {
    Value::Struct(vec![
        Value::Id(42),
        Value::Long(-1),
        Value::Long(revision as i64),
        Value::Id(if kind == ObservationKind::Video { 0 } else { 1 }),
        Value::Struct(shape.iter().map(|d| Value::Id(*d)).collect()),
        Value::Id(element),
        Value::Id(layout),
        Value::String(if kind == ObservationKind::Video {
            String::new()
        } else {
            "owner/schema/1".into()
        }),
        Value::Struct(vec![
            Value::Long(-2),
            Value::Id(16),
            Value::Id(3),
            Value::Long(-5),
            Value::Bool(true),
            Value::Bool(false),
        ]),
        Value::Bool(false),
        Value::None,
        Value::None,
        Value::None,
        Value::Struct(vec![]),
    ])
}
fn meta(kind: ObservationKind, shape: &[u32], element: u32, layout: u32, revision: u64) -> Vec<u8> {
    bridge_pod::encode(&metadata_value(kind, shape, element, layout, revision)).unwrap()
}
fn chunk<'a>(offset: u64, total: u64, metadata: &'a [u8], bytes: &'a [u8]) -> SampleChunk<'a> {
    SampleChunk {
        offset: offset as i64,
        total: total as i64,
        metadata,
        bytes,
    }
}
fn node_row(extended: bool) -> Value {
    let mut row = vec![
        Value::Id(42),
        Value::Long(-1),
        Value::String("queue".into()),
        Value::String("Data/Source".into()),
        Value::String("Running".into()),
        Value::String("queue42".into()),
        Value::Long(4),
        Value::Long(5),
    ];
    if extended {
        row.extend([
            Value::String("pipewireao.queue".into()),
            Value::String("summary".into()),
            Value::Struct(vec![Value::Struct(vec![
                Value::String("owner.schema".into()),
                Value::String("declared".into()),
            ])]),
        ]);
    }
    Value::Struct(row)
}
fn registry_value(rows: Vec<Value>) -> Value {
    Value::Struct(vec![
        Value::Long(-2),
        Value::String("Connected".into()),
        Value::None,
        Value::Struct(rows),
        Value::Struct(vec![]),
        Value::Struct(vec![]),
    ])
}

fn channel_registry_value(catalog: Option<String>) -> Value {
    let Value::Struct(mut row) = node_row(true) else {
        unreachable!()
    };
    row.extend([
        Value::Long(-3),
        catalog.map(Value::String).unwrap_or(Value::None),
    ]);
    let Value::Struct(mut fields) = registry_value(vec![Value::Struct(row)]) else {
        unreachable!()
    };
    fields[4] = Value::Struct(vec![Value::Struct(vec![
        Value::Id(11),
        Value::Id(42),
        Value::String("out".into()),
        Value::String("Output".into()),
        Value::Long(i64::MIN),
    ])]);
    fields[5] = Value::Struct(vec![Value::Struct(vec![
        Value::Id(12),
        Value::Id(42),
        Value::Id(11),
        Value::Id(43),
        Value::Id(13),
        Value::Long(-2),
    ])]);
    Value::Struct(fields)
}

#[test]
fn channel_transport_extended_registry_roundtrip_preserves_catalog_and_serials() {
    let catalog = "x".repeat(MAX_NDARRAY_CHANNELS_BYTES);
    let encoded = bridge_pod::encode(&channel_registry_value(Some(catalog.clone()))).unwrap();
    let projected = registry(
        &bridge_pod::decode(&encoded).unwrap(),
        ConnectionGeneration(7),
    )
    .unwrap();
    let node = &projected.graph.nodes[0];
    assert_eq!(node.identity, Some(source()));
    assert_eq!(node.client_id, Some(u64::MAX - 2));
    assert_eq!(
        node.props_params.as_ref().unwrap()[NDARRAY_CHANNELS_PROPERTY],
        ObservedPropertyValue::Value(PropertyValue::String(catalog))
    );
    assert_eq!(
        projected.graph.ports[0].object_serial,
        Some(i64::MIN as u64)
    );
    assert_eq!(projected.graph.links[0].object_serial, Some(u64::MAX - 1));

    let without = registry(&channel_registry_value(None), ConnectionGeneration(7)).unwrap();
    assert!(without.graph.nodes[0].props_params.is_none());
    assert_eq!(without.graph.nodes[0].client_id, Some(u64::MAX - 2));
    assert!(
        registry(
            &channel_registry_value(Some("x".repeat(MAX_NDARRAY_CHANNELS_BYTES + 1))),
            ConnectionGeneration(7)
        )
        .is_err()
    );
}

#[test]
fn channel_transport_legacy_rows_remain_accepted_without_inferred_metadata() {
    for node_fields in [8, 10, 11] {
        let Value::Struct(mut value) = channel_registry_value(None) else {
            unreachable!()
        };
        let Value::Struct(nodes) = &mut value[3] else {
            unreachable!()
        };
        let Value::Struct(node) = &mut nodes[0] else {
            unreachable!()
        };
        node.truncate(node_fields);
        for (field, width) in [(4, 4), (5, 5)] {
            let Value::Struct(rows) = &mut value[field] else {
                unreachable!()
            };
            let Value::Struct(row) = &mut rows[0] else {
                unreachable!()
            };
            row.truncate(width);
        }
        let wire = bridge_pod::encode(&Value::Struct(value)).unwrap();
        let projected =
            registry(&bridge_pod::decode(&wire).unwrap(), ConnectionGeneration(7)).unwrap();
        assert!(projected.graph.nodes[0].client_id.is_none());
        assert!(projected.graph.nodes[0].props_params.is_none());
        assert!(projected.graph.ports[0].object_serial.is_none());
        assert!(projected.graph.links[0].object_serial.is_none());
    }
}

#[test]
fn registry_keeps_local_generation_full_width_serial_and_declared_info() {
    let registry = registry(
        &registry_value(vec![node_row(true)]),
        ConnectionGeneration(7),
    )
    .unwrap();
    assert_eq!(registry.revision, u64::MAX - 1);
    assert_eq!(registry.graph.nodes[0].identity, Some(source()));
    assert_eq!(
        registry.graph.nodes[0].info_properties["owner.schema"],
        "declared"
    );
    assert!(
        registry
            .verify_source(source(), ObservationKind::NdArray)
            .is_ok()
    );
    assert!(
        registry
            .verify_source(source(), ObservationKind::Video)
            .is_err()
    );
    let foreign = NodeIdentity {
        connection_generation: ConnectionGeneration(99),
        ..source()
    };
    assert!(
        registry
            .verify_source(foreign, ObservationKind::NdArray)
            .is_err()
    );
    assert!(
        super::projection::registry(
            &registry_value(vec![node_row(true), node_row(true)]),
            ConnectionGeneration(7)
        )
        .is_err()
    );
}
#[test]
fn legacy_registry_does_not_infer_queue_device_api() {
    let registry = registry(
        &registry_value(vec![node_row(false)]),
        ConnectionGeneration(7),
    )
    .unwrap();
    assert_eq!(registry.graph.nodes[0].device_api, "");
    assert!(
        registry
            .verify_source(source(), ObservationKind::NdArray)
            .is_err()
    );
}
#[test]
fn hello_rejects_writable_or_unknown_transport_limits() {
    let valid = Value::Struct(vec![
        Value::String("pipewireao-bridge.v5".into()),
        Value::Bool(true),
        Value::Int(MAX_SAMPLE as i32),
        Value::Int(CHUNK_BYTES as i32),
        Value::Bool(true),
    ]);
    assert!(hello(&valid).is_ok());
    let Value::Struct(mut fields) = valid else {
        unreachable!()
    };
    fields[1] = Value::Bool(false);
    assert!(hello(&Value::Struct(fields)).is_err());
}
#[test]
fn sample_chunk_borrows_wire_bytes_and_rejects_invalid_pod_shapes() {
    let metadata = [7; 5];
    let fields = |pixels: &[u8]| {
        vec![
            Value::Long(-2),
            Value::Long(123),
            Value::Bytes(metadata.to_vec()),
            Value::Bytes(pixels.to_vec()),
        ]
    };
    for len in 1..=9 {
        let pixels = vec![21; len];
        let wire = bridge_pod::encode(&Value::Struct(fields(&pixels))).unwrap();
        let chunk = SampleChunk::decode(&wire).unwrap();
        assert_eq!((chunk.offset, chunk.total), (-2, 123));
        assert_eq!(chunk.metadata, metadata);
        assert_eq!(chunk.bytes, pixels);
        assert!(std::ptr::eq(chunk.metadata.as_ptr(), wire[48..].as_ptr()));
        assert!(std::ptr::eq(chunk.bytes.as_ptr(), wire[64..].as_ptr()));
        assert!(SampleChunk::decode(&wire[..wire.len() - 1]).is_err());
    }

    let valid = fields(&[1, 2, 3]);
    let mut missing = valid.clone();
    missing.pop();
    let mut wrong_type = valid.clone();
    wrong_type[0] = Value::Int(0);
    let mut extra = valid;
    extra.push(Value::None);
    for value in [
        Value::Bytes(vec![0; 16]),
        Value::Struct(missing),
        Value::Struct(wrong_type),
        Value::Struct(extra),
    ] {
        assert!(SampleChunk::decode(&bridge_pod::encode(&value).unwrap()).is_err());
    }
}

#[test]
fn frame_is_published_only_after_complete_ordered_assembly_and_preserves_native_header() {
    let metadata = meta(ObservationKind::Video, &[2, 3], 27, 0, 9);
    let mut assembler = Assembler::default();
    assert!(
        assembler
            .push(
                1,
                chunk(0, 12, &metadata, &[1; 4]),
                source(),
                ObservationKind::Video
            )
            .unwrap()
            .is_none()
    );
    let sample = assembler
        .push(
            1,
            chunk(4, 12, &metadata, &[2; 8]),
            source(),
            ObservationKind::Video,
        )
        .unwrap()
        .unwrap();
    let SampleSnapshot::Video(frame) = sample else {
        panic!("expected video")
    };
    assert_eq!(
        (frame.width, frame.height, frame.format),
        (3, 2, VideoPixelFormat::Gray16Le)
    );
    assert_eq!(frame.source, source());
    assert_eq!(&frame.pixels[..4], &[1; 4]);
    assert_eq!(&frame.pixels[4..], &[2; 8]);
    let header = frame.header.unwrap();
    assert_eq!(
        (
            header.sequence,
            header.timestamp_nanoseconds,
            header.flags,
            header.offset
        ),
        (u64::MAX - 1, Some(-5), 16, 3)
    );
    assert!(header.discontinuity);
    assert!(
        assembler
            .push(
                1,
                chunk(0, 12, &metadata, &[0; 12]),
                source(),
                ObservationKind::Video
            )
            .is_err()
    );
    assert!(
        assembler
            .push(
                2,
                chunk(0, 12, &metadata, &[0; 12]),
                source(),
                ObservationKind::Video
            )
            .is_err()
    );
}
#[test]
fn assembly_rejects_changed_metadata_overlap_gaps_and_interleaved_frames() {
    let metadata = meta(ObservationKind::NdArray, &[8], 3, 1, 1);
    let changed_metadata = meta(ObservationKind::NdArray, &[8], 3, 1, 2);
    for bad in [
        chunk(0, 8, &metadata, &[1; 4]),
        chunk(5, 8, &metadata, &[1; 3]),
        chunk(4, 9, &metadata, &[1; 4]),
        chunk(4, 8, &changed_metadata, &[1; 4]),
    ] {
        let mut assembler = Assembler::default();
        assert!(
            assembler
                .push(
                    1,
                    chunk(0, 8, &metadata, &[0; 4]),
                    source(),
                    ObservationKind::NdArray
                )
                .unwrap()
                .is_none()
        );
        assert!(
            assembler
                .push(1, bad, source(), ObservationKind::NdArray)
                .is_err()
        );
    }
    let mut assembler = Assembler::default();
    assembler
        .push(
            1,
            chunk(0, 8, &metadata, &[0; 4]),
            source(),
            ObservationKind::NdArray,
        )
        .unwrap();
    assert!(
        assembler
            .push(
                2,
                chunk(4, 8, &metadata, &[0; 4]),
                source(),
                ObservationKind::NdArray
            )
            .is_err()
    );
}
#[test]
fn metadata_rejects_identity_kind_size_shape_layout_and_acquisition_claims() {
    for (kind, shape, element, layout) in [
        (ObservationKind::Video, vec![3], 25, 0),
        (ObservationKind::Video, vec![1, 1], 26, 0),
        (ObservationKind::Video, vec![1, 2, 3], 25, 0),
        (
            ObservationKind::NdArray,
            vec![1; MAX_NDARRAY_DIMENSIONS + 1],
            3,
            1,
        ),
        (ObservationKind::NdArray, vec![0], 3, 1),
        (ObservationKind::NdArray, vec![u32::MAX, u32::MAX], 19, 1),
        (ObservationKind::NdArray, vec![1], 18, 0),
        (ObservationKind::NdArray, vec![1], 12, 1),
    ] {
        assert!(metadata(&meta(kind, &shape, element, layout, 1), source(), kind).is_err());
    }
    let bytes = meta(ObservationKind::NdArray, &[2], 3, 1, 1);
    assert!(
        metadata(
            &bytes,
            NodeIdentity {
                object_serial: Some(1),
                ..source()
            },
            ObservationKind::NdArray
        )
        .is_err()
    );
    assert!(metadata(&bytes, source(), ObservationKind::Video).is_err());
    let Value::Struct(mut fields) = metadata_value(ObservationKind::NdArray, &[2], 3, 1, 1) else {
        unreachable!()
    };
    fields[9] = Value::Bool(true);
    assert!(
        metadata(
            &bridge_pod::encode(&Value::Struct(fields)).unwrap(),
            source(),
            ObservationKind::NdArray
        )
        .is_err()
    );
}
#[test]
fn ndarray_uses_owner_ids_and_preserves_rank_schema_layout_and_bytes() {
    for (shape, rows, columns) in [(vec![3], 1, 3), (vec![2, 3], 2, 3), (vec![2, 3, 5], 3, 5)] {
        for layout in [1, 2] {
            let metadata = meta(ObservationKind::NdArray, &shape, 18, layout, 2);
            let count = shape.iter().product::<u32>();
            let data = (0..count)
                .flat_map(|i| (i as f32).to_le_bytes())
                .collect::<Vec<_>>();
            let mut assembler = Assembler::default();
            let sample = assembler
                .push(
                    1,
                    chunk(0, data.len() as u64, &metadata, &data),
                    source(),
                    ObservationKind::NdArray,
                )
                .unwrap()
                .unwrap();
            let SampleSnapshot::NdArray(frame) = sample else {
                panic!("expected ndarray")
            };
            assert_eq!(
                (frame.native_rank, frame.rows, frame.columns),
                (shape.len() as u32, rows, columns)
            );
            assert_eq!(frame.element_type, NdArrayElementType::F32Le);
            assert_eq!(frame.native_shape, shape);
            assert_eq!(
                frame.layout,
                if layout == 1 {
                    NdArrayLayout::RowMajor
                } else {
                    NdArrayLayout::ColumnMajor
                }
            );
            assert_eq!(frame.schema, "owner/schema/1");
            assert_eq!(&frame.bytes[..], data);
        }
    }
}
#[test]
fn malformed_bool_values_and_oversized_or_partial_chunks_never_publish() {
    let metadata = meta(ObservationKind::NdArray, &[2], 1, 1, 1);
    assert!(
        Assembler::default()
            .push(
                1,
                chunk(0, 2, &metadata, &[0, 2]),
                source(),
                ObservationKind::NdArray
            )
            .is_err()
    );
    let metadata = meta(
        ObservationKind::NdArray,
        &[(CHUNK_BYTES + 1) as u32],
        3,
        1,
        1,
    );
    assert!(
        Assembler::default()
            .push(
                1,
                chunk(
                    0,
                    (CHUNK_BYTES + 1) as u64,
                    &metadata,
                    &vec![0; CHUNK_BYTES + 1]
                ),
                source(),
                ObservationKind::NdArray
            )
            .is_err()
    );
    assert!(
        Assembler::default()
            .push(
                1,
                chunk(0, (MAX_SAMPLE + 1) as u64, &metadata, &[0]),
                source(),
                ObservationKind::NdArray
            )
            .is_err()
    );
}
#[test]
fn parameter_replies_validate_full_identity_record_indices_and_pods() {
    let pod = bridge_pod::encode(&Value::None).unwrap();
    let row = Value::Struct(vec![Value::Id(0), Value::Bytes(pod)]);
    let value = |rows| {
        Value::Struct(vec![
            Value::Id(42),
            Value::Long(-1),
            Value::Long(8),
            Value::Long(9),
            Value::Id(2),
            Value::Struct(rows),
        ])
    };
    let reply = parameters(&value(vec![row.clone()]), ConnectionGeneration(7)).unwrap();
    assert_eq!(reply.source, source());
    assert_eq!(
        (
            reply.prop_info_revision,
            reply.props_revision,
            reply.parameter
        ),
        (8, 9, 2)
    );
    assert!(parameters(&value(vec![row.clone(), row]), ConnectionGeneration(7)).is_err());
    assert!(
        parameters(
            &value(vec![Value::Struct(vec![
                Value::Id(0),
                Value::Bytes(vec![0; 8])
            ])]),
            ConnectionGeneration(7)
        )
        .is_err()
    );
}

#[test]
fn parameter_replies_allow_large_prop_info_lists_and_bound_each_parameter() {
    use crate::bridge_properties::{MAX_PROP_INFO_RECORDS, MAX_PROPS_RECORDS};
    let pod = bridge_pod::encode(&Value::None).unwrap();
    let reply = |parameter, count| {
        let rows = (0..count)
            .map(|index| Value::Struct(vec![Value::Id(index as u32), Value::Bytes(pod.clone())]))
            .collect();
        Value::Struct(vec![
            Value::Id(42),
            Value::Long(-1),
            Value::Long(8),
            Value::Long(9),
            Value::Id(parameter),
            Value::Struct(rows),
        ])
    };
    for (parameter, limit) in [(1, MAX_PROP_INFO_RECORDS), (2, MAX_PROPS_RECORDS)] {
        let accepted = parameters(&reply(parameter, limit), ConnectionGeneration(7)).unwrap();
        assert_eq!(accepted.records.len(), limit);
        assert!(parameters(&reply(parameter, limit + 1), ConnectionGeneration(7)).is_err());
    }
}

#[test]
fn socket_sessions_reject_cross_socket_generations_and_require_one_valid_hello() {
    use crate::bridge_protocol::{self, Header, Kind};
    let hello_value = Value::Struct(vec![
        Value::String("pipewireao-bridge.v5".into()),
        Value::Bool(true),
        Value::Int(MAX_SAMPLE as i32),
        Value::Int(CHUNK_BYTES as i32),
        Value::Bool(true),
    ]);
    let frame = |kind, generation, value: &Value| {
        bridge_protocol::encode(
            Header {
                kind,
                request_id: 0,
                generation,
            },
            &bridge_pod::encode(value).unwrap(),
            MAX_REPLY,
        )
        .unwrap()
    };
    let hello1 = frame(Kind::Hello, 17, &hello_value);
    let hello2 = frame(Kind::Hello, 99, &hello_value);
    let mut events = Session::default();
    let mut samples = Session::default();
    assert!(
        events
            .receive(&frame(
                Kind::Registry,
                17,
                &registry_value(vec![node_row(true)])
            ))
            .is_err()
    );
    events.receive(&hello1).unwrap();
    samples.receive(&hello2).unwrap();
    assert_eq!(events.generation, Some(17));
    assert_eq!(samples.generation, Some(99));
    assert!(events.receive(&hello1).is_err());
    assert!(
        samples
            .receive(&frame(
                Kind::Registry,
                17,
                &registry_value(vec![node_row(true)])
            ))
            .is_err()
    );
    samples
        .receive(&frame(
            Kind::Registry,
            99,
            &registry_value(vec![node_row(true)]),
        ))
        .unwrap();
}

#[test]
fn admission_accepts_every_declared_binding_and_shares_exact_source_kind() {
    use super::admission::{DEFAULT_SOURCE_LIMIT, admit};
    use std::collections::BTreeSet;
    let original = ObservationId::new("pixels", ViewBinding::Source);
    let ids = BTreeSet::from([original.clone()]);
    let retired = BTreeSet::new();
    let active = [(source(), ObservationKind::NdArray, &ids)];
    for binding in [
        ViewBinding::Source,
        ViewBinding::Layout,
        ViewBinding::Slopes,
        ViewBinding::Flux,
        ViewBinding::Validity,
        ViewBinding::Summary,
        ViewBinding::Demanded,
        ViewBinding::Applied,
        ViewBinding::EngineeringOffset,
        ViewBinding::Residual,
        ViewBinding::CorrectionRole,
        ViewBinding::ConstraintFeedback,
    ] {
        assert_eq!(
            admit(
                &ObservationId::new("other", binding),
                source(),
                ObservationKind::NdArray,
                &active,
                &retired,
                DEFAULT_SOURCE_LIMIT
            )
            .unwrap(),
            Some(0)
        );
    }
    let replaced = NodeIdentity {
        object_serial: Some(8),
        ..source()
    };
    assert_eq!(
        admit(
            &ObservationId::new("replacement", ViewBinding::Demanded),
            replaced,
            ObservationKind::NdArray,
            &active,
            &retired,
            DEFAULT_SOURCE_LIMIT
        )
        .unwrap(),
        None
    );
    assert!(
        admit(
            &original,
            replaced,
            ObservationKind::NdArray,
            &active,
            &retired,
            DEFAULT_SOURCE_LIMIT
        )
        .is_err()
    );
    assert!(
        admit(
            &original,
            source(),
            ObservationKind::Video,
            &active,
            &retired,
            DEFAULT_SOURCE_LIMIT
        )
        .is_err()
    );
    assert!(
        admit(
            &original,
            source(),
            ObservationKind::NdArray,
            &[],
            &ids,
            DEFAULT_SOURCE_LIMIT
        )
        .is_err()
    );
}

#[test]
fn admission_enforces_source_limit_without_blocking_sharing() {
    use super::admission::{DEFAULT_SOURCE_LIMIT, admit};
    use std::collections::BTreeSet;
    for limit in [1, 2, DEFAULT_SOURCE_LIMIT] {
        let ids = (0..limit)
            .map(|index| {
                BTreeSet::from([ObservationId::new(
                    format!("view{index}"),
                    ViewBinding::Source,
                )])
            })
            .collect::<Vec<_>>();
        let active = ids
            .iter()
            .enumerate()
            .map(|(index, ids)| {
                (
                    NodeIdentity {
                        object_id: 42 + index as u64,
                        ..source()
                    },
                    ObservationKind::NdArray,
                    ids,
                )
            })
            .collect::<Vec<_>>();
        let extra = ObservationId::new("extra", ViewBinding::Applied);
        let next = NodeIdentity {
            object_id: 42 + limit as u64,
            ..source()
        };
        assert!(
            admit(
                &extra,
                next,
                ObservationKind::NdArray,
                &active,
                &BTreeSet::new(),
                limit
            )
            .is_err()
        );
        assert_eq!(
            admit(
                &extra,
                source(),
                ObservationKind::NdArray,
                &active,
                &BTreeSet::new(),
                limit
            )
            .unwrap(),
            Some(0)
        );
        assert_eq!(
            admit(
                &extra,
                next,
                ObservationKind::NdArray,
                &active[..limit - 1],
                &BTreeSet::new(),
                limit
            )
            .unwrap(),
            None
        );
    }
}

#[test]
fn admission_bounds_shared_and_retired_observation_ids() {
    use super::admission::admit;
    use std::collections::BTreeSet;
    let ids = (0..128)
        .map(|index| ObservationId::new(format!("view{index}"), ViewBinding::Source))
        .collect::<BTreeSet<_>>();
    let active = [(source(), ObservationKind::NdArray, &ids)];
    assert!(
        admit(
            &ObservationId::new("extra", ViewBinding::Flux),
            source(),
            ObservationKind::NdArray,
            &active,
            &BTreeSet::new(),
            16
        )
        .is_err()
    );
    assert_eq!(
        admit(
            ids.first().unwrap(),
            source(),
            ObservationKind::NdArray,
            &active,
            &BTreeSet::new(),
            16
        )
        .unwrap(),
        Some(0)
    );
    let retired = (0..256)
        .map(|index| ObservationId::new(format!("retired{index}"), ViewBinding::Source))
        .collect::<BTreeSet<_>>();
    assert!(
        admit(
            &ObservationId::new("new", ViewBinding::Source),
            source(),
            ObservationKind::NdArray,
            &[],
            &retired,
            16
        )
        .is_err()
    );
    assert!(
        admit(
            &ObservationId::new("x".repeat(257), ViewBinding::Source),
            source(),
            ObservationKind::NdArray,
            &[],
            &BTreeSet::new(),
            16
        )
        .is_err()
    );
}

#[test]
fn registry_accepts_legacy_native_direction_debug_and_stable_wire_names() {
    let with_direction = |direction: &str| {
        let Value::Struct(mut fields) = registry_value(vec![node_row(true)]) else {
            unreachable!()
        };
        fields[4] = Value::Struct(vec![Value::Struct(vec![
            Value::Id(11),
            Value::Id(42),
            Value::String("port".into()),
            Value::String(direction.into()),
        ])]);
        // Exercise the real SPA POD projection, including the legacy strings
        // emitted by spa::Direction's Debug implementation in the first bridge.
        let wire = bridge_pod::encode(&Value::Struct(fields)).unwrap();
        bridge_pod::decode(&wire).unwrap()
    };
    for (wire_name, expected) in [
        ("Direction::Input", PortDirection::Input),
        ("Direction::Output", PortDirection::Output),
        ("Input", PortDirection::Input),
        ("Output", PortDirection::Output),
    ] {
        let snapshot = registry(&with_direction(wire_name), ConnectionGeneration(7)).unwrap();
        assert_eq!(snapshot.graph.ports[0].direction, expected);
        assert_eq!(snapshot.graph.ports[0].node_id, 42);
    }
    for invalid in [
        "Unknown",
        "Direction::Unknown",
        "INPUT",
        "Direction::Input(0)",
    ] {
        assert!(registry(&with_direction(invalid), ConnectionGeneration(7)).is_err());
    }
}

#[test]
fn restored_sample_socket_advances_cached_frames_without_changing_native_data() {
    use super::assembly::assign_revision;
    let mut revision = 0;
    for kind in [ObservationKind::Video, ObservationKind::NdArray] {
        let initial_revision = revision;
        let mut model = ClientModel::default();
        model.reduce_event(AdapterEvent::Graph {
            generation: ConnectionGeneration(7),
            revision: 1,
            snapshot: registry(
                &registry_value(vec![node_row(true)]),
                ConnectionGeneration(7),
            )
            .unwrap()
            .graph,
        });
        let observation = ObservationId::new("restored", ViewBinding::Source);
        let request = || ClientIntent::RequestObservation {
            observation: observation.clone(),
            kind,
            source: source(),
        };
        model.reduce_intent(request());
        for (native_revision, marker) in [(100, 1u8), (1, 2)] {
            let (element, layout) = match kind {
                ObservationKind::Video => (27, 0),
                ObservationKind::NdArray => (5, 1),
            };
            // A new assembler models the fresh native worker on each socket.
            let mut sample = Assembler::default()
                .push(
                    1,
                    chunk(
                        0,
                        4,
                        &meta(kind, &[2, 1], element, layout, native_revision),
                        &[marker; 4],
                    ),
                    source(),
                    kind,
                )
                .unwrap()
                .unwrap();
            assign_revision(&mut sample, &mut revision).unwrap();
            model.reduce_event(AdapterEvent::Sample {
                generation: ConnectionGeneration(7),
                sample,
            });
            match kind {
                ObservationKind::Video => {
                    let frame = model.snapshot().video_frame(source()).unwrap();
                    assert_eq!(frame.sample_revision, revision);
                    assert_eq!(&**frame.pixels, &[marker; 4]);
                    assert_eq!(frame.header.unwrap().sequence, u64::MAX - 1);
                }
                ObservationKind::NdArray => {
                    let frame = model.snapshot().ndarray_frame(source()).unwrap();
                    assert_eq!(frame.sample_revision, revision);
                    assert_eq!(&**frame.bytes, &[marker; 4]);
                    assert_eq!(frame.header.unwrap().sequence, u64::MAX - 1);
                }
            }
            if marker == 1 {
                model.reduce_intent(ClientIntent::StopObservation {
                    observation: observation.clone(),
                    kind,
                });
                model.reduce_intent(request());
            }
        }
        assert_eq!(revision, initial_revision + 2);
        let mut sample = match kind {
            ObservationKind::Video => {
                SampleSnapshot::Video(model.snapshot().video_frame(source()).unwrap().clone())
            }
            ObservationKind::NdArray => {
                SampleSnapshot::NdArray(model.snapshot().ndarray_frame(source()).unwrap().clone())
            }
        };
        let mut exhausted = u64::MAX;
        assert!(assign_revision(&mut sample, &mut exhausted).is_err());
        assert_eq!(exhausted, u64::MAX);
    }
}

#[test]
fn full_observation_hello_and_application_stream_admission_are_explicit() {
    let mut hello = Value::Struct(vec![
        Value::String(crate::engineering::FULL_PROTOCOL.into()),
        Value::Bool(true),
        Value::Int(MAX_FULL_SAMPLE as i32),
        Value::Int(CHUNK_BYTES as i32),
        Value::Bool(true),
    ]);
    assert!(hello_for(&hello, true).is_ok());
    assert!(super::projection::hello(&hello).is_err());
    if let Value::Struct(fields) = &mut hello {
        fields[0] = Value::String("pipewireao-bridge.v5".into());
    }
    assert!(hello_for(&hello, true).is_err());
    let source = source();
    let registry = Registry {
        revision: 1,
        graph: GraphSnapshot {
            nodes: vec![NodeSnapshot {
                identity: Some(source),
                media_class: "Stream/Output/Application".into(),
                ..Default::default()
            }],
            ..Default::default()
        },
        revisions: std::collections::BTreeMap::from([(source, (0, 0))]),
    };
    assert!(
        registry
            .verify_source(source, ObservationKind::NdArray)
            .is_err()
    );
    assert!(
        registry
            .verify_source_for(source, ObservationKind::NdArray, true)
            .is_ok()
    );
}

#[test]
fn full_sample_metadata_matches_native_extent_and_rank_without_changing_restricted_bound() {
    let bytes = meta(ObservationKind::NdArray, &[2, 1024, 1024], 19, 1, 1);
    assert!(metadata(&bytes, source(), ObservationKind::NdArray).is_err());
    assert_eq!(
        metadata_for_limit(&bytes, source(), ObservationKind::NdArray, MAX_FULL_SAMPLE)
            .unwrap()
            .byte_len,
        16 * 1024 * 1024
    );
    let bytes = meta(
        ObservationKind::NdArray,
        &[1; MAX_NDARRAY_DIMENSIONS],
        3,
        1,
        1,
    );
    assert!(
        metadata_for_limit(&bytes, source(), ObservationKind::NdArray, MAX_FULL_SAMPLE).is_ok()
    );
}

fn recovering(now: web_time::Instant) -> super::recovery::Recovery {
    super::recovery::Recovery::new(
        source(),
        ObservationKind::NdArray,
        std::collections::BTreeSet::from([ObservationId::new("recovering", ViewBinding::Source)]),
        None,
        now,
        super::recovery::INITIAL_DELAY,
    )
}

#[test]
fn read_only_recovery_waits_500ms_caps_backoff_and_takes_one_due_attempt() {
    use super::recovery::*;
    use std::time::Duration;
    let now = web_time::Instant::now();
    let mut other = recovering(now);
    other.source = NodeIdentity::with_object_serial(ConnectionGeneration(7), 43, Some(2));
    other.observations =
        std::collections::BTreeSet::from([ObservationId::new("other", ViewBinding::Source)]);
    let mut waiting = vec![recovering(now), other];
    assert!(take_due(&mut waiting, now + Duration::from_millis(499)).is_none());
    let mut retry = take_due(&mut waiting, now + INITIAL_DELAY).unwrap();
    assert_eq!(waiting.len(), 1, "one poll reserves only one new socket");
    assert_eq!(retry.next_attempt, now + INITIAL_DELAY);
    for seconds in [1, 2, 4, 5, 5, 5] {
        retry.defer(now);
        assert_eq!(retry.next_attempt, now + Duration::from_secs(seconds));
    }
    assert_eq!(retry.observations.len(), 1);
}

#[test]
fn read_only_recovery_cancels_exact_identity_route_or_generation_loss() {
    let now = web_time::Instant::now();
    let mut retry = recovering(now);
    let current = registry(
        &registry_value(vec![node_row(true)]),
        ConnectionGeneration(7),
    )
    .unwrap();
    assert!(retry.is_current(&current, ConnectionGeneration(7)));
    assert!(!retry.is_current(&current, ConnectionGeneration(8)));
    let mut missing = current.clone();
    missing.graph.nodes.clear();
    assert!(!retry.is_current(&missing, ConnectionGeneration(7)));
    let mut replaced = current.clone();
    replaced.graph.nodes[0].identity = Some(NodeIdentity::with_object_serial(
        ConnectionGeneration(7),
        42,
        Some(10),
    ));
    assert!(!retry.is_current(&replaced, ConnectionGeneration(7)));
    let mut disconnected = current.clone();
    disconnected.graph.connection_status = ConnectionStatus::Disconnected;
    assert!(!retry.is_current(&disconnected, ConnectionGeneration(7)));

    // Missing temporary capability is a wait condition, not identity loss.
    let mut unprepared = current.clone();
    unprepared.graph.nodes[0].media_class.clear();
    assert!(
        unprepared
            .verify_source(source(), ObservationKind::NdArray)
            .is_err()
    );
    assert!(retry.is_current(&unprepared, ConnectionGeneration(7)));

    let mut routed = current.clone();
    routed.graph.nodes[0].info_properties =
        std::sync::Arc::new(std::collections::BTreeMap::from([
            ("queue.storage".into(), "copy".into()),
            ("queue.overflow".into(), "drop-oldest".into()),
            ("queue.max-buffers".into(), "1".into()),
        ]));
    routed.graph.ports.push(PortSnapshot {
        id: 11,
        object_serial: Some(21),
        node_id: 42,
        name: "out".into(),
        direction: PortDirection::Output,
    });
    let snapshot = ClientSnapshot {
        connection_generation: Some(ConnectionGeneration(7)),
        connection_status: ConnectionStatus::Connected,
        nodes: routed.graph.nodes.clone(),
        ports: routed.graph.ports.clone(),
        ..Default::default()
    };
    retry.port = Some(PortObservation::resolve(&snapshot, source(), 11).unwrap());
    assert!(retry.is_current(&routed, ConnectionGeneration(7)));
    routed.graph.ports[0].object_serial = Some(22);
    assert!(!retry.is_current(&routed, ConnectionGeneration(7)));
}

#[test]
fn read_only_recovery_stop_cancels_waiting_work_and_reserves_combined_capacity() {
    use super::{
        admission::{admit, check_budget},
        recovery::*,
    };
    use std::collections::BTreeSet;
    let now = web_time::Instant::now();
    let first = ObservationId::new("recovering", ViewBinding::Source);
    let second = ObservationId::new("shared", ViewBinding::Flux);
    let mut waiting = vec![recovering(now)];
    waiting[0].observations.insert(second.clone());
    let retired = BTreeSet::from([first.clone(), second.clone()]);
    let filtered = retired_without_waiting(&retired, &waiting);
    assert!(
        filtered.is_empty(),
        "pending IDs are counted once as reservations"
    );
    let ids_a = (0..127)
        .map(|index| ObservationId::new(format!("activeA{index}"), ViewBinding::Source))
        .collect();
    let ids_b = (0..127)
        .map(|index| ObservationId::new(format!("activeB{index}"), ViewBinding::Source))
        .collect();
    let active = [
        (
            NodeIdentity::with_object_serial(ConnectionGeneration(7), 100, Some(1)),
            ObservationKind::NdArray,
            &ids_a,
        ),
        (
            NodeIdentity::with_object_serial(ConnectionGeneration(7), 101, Some(1)),
            ObservationKind::NdArray,
            &ids_b,
        ),
        (source(), ObservationKind::NdArray, &waiting[0].observations),
    ];
    assert!(
        admit(
            &first,
            source(),
            ObservationKind::NdArray,
            &active,
            &filtered,
            16
        )
        .is_ok()
    );
    assert!(
        check_budget(
            &ObservationId::new("overflow", ViewBinding::Source),
            &active,
            &filtered
        )
        .is_err()
    );
    assert!(check_budget(&first, &active, &filtered).is_ok());
    stop(&mut waiting, &first, ObservationKind::NdArray);
    assert_eq!(waiting[0].observations, BTreeSet::from([second.clone()]));
    assert!(retired_without_waiting(&retired, &waiting).contains(&first));
    stop(&mut waiting, &second, ObservationKind::NdArray);
    assert!(waiting.is_empty());
    assert!(take_due(&mut waiting, now + std::time::Duration::from_secs(100)).is_none());
    // Cancellation leaves the old tombstone: admission cannot rebind its ID.
    assert!(
        admit(
            &first,
            source(),
            ObservationKind::NdArray,
            &[],
            &retired,
            16
        )
        .is_err()
    );

    let reserved_ids = (0..16)
        .map(|index| {
            BTreeSet::from([ObservationId::new(
                format!("route{index}"),
                ViewBinding::Source,
            )])
        })
        .collect::<Vec<_>>();
    let routes = reserved_ids
        .iter()
        .enumerate()
        .map(|(index, ids)| {
            (
                NodeIdentity::with_object_serial(ConnectionGeneration(7), index as u64, Some(1)),
                ObservationKind::NdArray,
                ids,
            )
        })
        .collect::<Vec<_>>();
    assert!(
        admit(
            &ObservationId::new("extra", ViewBinding::Source),
            source(),
            ObservationKind::NdArray,
            &routes,
            &BTreeSet::new(),
            16
        )
        .is_err()
    );
}

#[test]
fn read_only_recovery_discards_old_sample_and_requires_fresh_verified_assembly() {
    use super::assembly::assign_revision;
    use crate::bridge_protocol::{self, Header, Kind};
    let now = web_time::Instant::now();
    let retry = recovering(now);
    let mut model = ClientModel::default();
    let current = registry(
        &registry_value(vec![node_row(true)]),
        ConnectionGeneration(7),
    )
    .unwrap();
    model.reduce_event(AdapterEvent::Graph {
        generation: ConnectionGeneration(7),
        revision: 1,
        snapshot: current.graph.clone(),
    });
    let id = retry.observations.iter().next().unwrap().clone();
    model.reduce_intent(ClientIntent::RequestObservation {
        observation: id.clone(),
        source: source(),
        kind: ObservationKind::NdArray,
    });
    let mut revision = 0;
    let mut old = Assembler::default();
    let mut sample = old
        .push(
            1,
            chunk(
                0,
                4,
                &meta(ObservationKind::NdArray, &[1], 18, 1, 100),
                &[0; 4],
            ),
            source(),
            ObservationKind::NdArray,
        )
        .unwrap()
        .unwrap();
    assign_revision(&mut sample, &mut revision).unwrap();
    model.reduce_event(AdapterEvent::Sample {
        generation: ConnectionGeneration(7),
        sample,
    });
    model.reduce_event(AdapterEvent::ObservationInvalidated {
        generation: ConnectionGeneration(7),
        source: source(),
        kind: ObservationKind::NdArray,
        diagnostic: Some("old lease retired".into()),
    });
    assert!(model.snapshot().ndarray_frame(source()).is_none());
    assert_eq!(
        model
            .snapshot()
            .observation(&id, ObservationKind::NdArray)
            .unwrap()
            .state,
        ObservationState::Stale
    );

    let envelope = |kind, value: &Value| {
        bridge_protocol::encode(
            Header {
                kind,
                request_id: 0,
                generation: 99,
            },
            &bridge_pod::encode(value).unwrap(),
            MAX_REPLY,
        )
        .unwrap()
    };
    let mut fresh = Session::default();
    let registry_bytes = envelope(Kind::Registry, &registry_value(vec![node_row(true)]));
    assert!(fresh.receive(&registry_bytes).is_err());
    fresh
        .receive(&envelope(
            Kind::Hello,
            &Value::Struct(vec![
                Value::String("pipewireao-bridge.v5".into()),
                Value::Bool(true),
                Value::Int(MAX_SAMPLE as i32),
                Value::Int(CHUNK_BYTES as i32),
                Value::Bool(true),
            ]),
        ))
        .unwrap();
    let message = fresh.receive(&registry_bytes).unwrap();
    let value = bridge_pod::decode(message.payload).unwrap();
    let verified = registry(&value, ConnectionGeneration(7)).unwrap();
    assert!(retry.is_current(&verified, ConnectionGeneration(7)));
    let low_metadata = meta(ObservationKind::NdArray, &[1], 18, 1, 1);
    let low_revision = || chunk(0, 4, &low_metadata, &[1; 4]);
    assert!(
        old.push(1, low_revision(), source(), ObservationKind::NdArray)
            .is_err()
    );
    // A new lease uses a new assembler; old data/revision state cannot leak into it.
    let mut sample = Assembler::default()
        .push(1, low_revision(), source(), ObservationKind::NdArray)
        .unwrap()
        .unwrap();
    assign_revision(&mut sample, &mut revision).unwrap();
    model.reduce_event(AdapterEvent::Sample {
        generation: ConnectionGeneration(7),
        sample,
    });
    assert_eq!(
        model
            .snapshot()
            .ndarray_frame(source())
            .unwrap()
            .sample_revision,
        2
    );
    assert_eq!(
        model
            .snapshot()
            .observation(&id, ObservationKind::NdArray)
            .unwrap()
            .state,
        ObservationState::Established
    );
}
