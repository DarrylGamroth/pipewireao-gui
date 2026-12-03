//! Native POD payloads for the deliberately read-only prototype interface.

use std::io::{self, Cursor};

use pipewire::spa::{
    self,
    pod::{
        Value,
        deserialize::PodDeserializer,
        serialize::{GenError, PodSerialize, PodSerializer, SerializeSuccess},
    },
    utils::Id,
};
use pipewireao_gui::{
    bridge_properties::{MAX_PROP_INFO_RECORDS, MAX_PROPS_RECORDS},
    bridge_protocol::{self, Header, Kind},
    client::SampleHeader,
};

use crate::pipewire_worker::{ConnectionStatus, GraphSnapshot, NodeSnapshot};

pub(super) const MAX_REQUEST: usize = 16 * 1024;
pub(super) const MAX_REPLY: usize = 1024 * 1024;
#[cfg(test)]
pub(super) const MAX_SAMPLE: usize = crate::backend::observation::MAX_SAMPLE_BYTES;
pub(super) const CHUNK_BYTES: usize = 32 * 1024;

pub(super) fn long(value: u64) -> Value {
    Value::Long(value as i64)
}
pub(super) fn id(value: u32) -> Value {
    Value::Id(Id(value))
}

struct SampleChunk<'a> {
    offset: i64,
    total: i64,
    metadata: &'a [u8],
    bytes: &'a [u8],
}

impl PodSerialize for SampleChunk<'_> {
    fn serialize<O: io::Write + io::Seek>(
        &self,
        serializer: PodSerializer<O>,
    ) -> Result<SerializeSuccess<O>, GenError> {
        let mut fields = serializer.serialize_struct()?;
        fields.serialize_field(&self.offset)?;
        fields.serialize_field(&self.total)?;
        fields.serialize_field(self.metadata)?;
        fields.serialize_field(self.bytes)?;
        fields.end()
    }
}

pub(super) fn sample_message(
    request_id: u64,
    generation: u64,
    offset: usize,
    total: usize,
    metadata: &[u8],
    bytes: &[u8],
) -> Result<Vec<u8>, String> {
    if metadata.len() > MAX_REPLY || bytes.len() > CHUNK_BYTES {
        return Err("sample chunk exceeds byte budget".into());
    }
    // Struct header, two Long pods, two Bytes headers and aligned bodies.
    let payload_len =
        8 + 2 * 16 + 2 * 8 + metadata.len().next_multiple_of(8) + bytes.len().next_multiple_of(8);
    let header = bridge_protocol::encode_header(
        Header {
            kind: Kind::Sample,
            request_id,
            generation,
        },
        payload_len,
        MAX_REPLY,
    )?;
    let mut message = Vec::with_capacity(header.len() + payload_len);
    message.extend_from_slice(&header);
    let mut cursor = Cursor::new(message);
    cursor.set_position(header.len() as u64);
    let chunk = SampleChunk {
        offset: offset as i64,
        total: total as i64,
        metadata,
        bytes,
    };
    let (cursor, written) = PodSerializer::serialize(cursor, &chunk)
        .map_err(|e| format!("POD serialization failed: {e:?}"))?;
    if written != payload_len as u64 {
        return Err("sample POD length disagrees with its envelope".into());
    }
    let message = cursor.into_inner();
    bridge_protocol::validate_pod(&message[header.len()..])?;
    Ok(message)
}

pub(super) fn pod(value: &Value) -> Result<Vec<u8>, String> {
    let bytes = PodSerializer::serialize(Cursor::new(Vec::new()), value)
        .map_err(|e| format!("POD serialization failed: {e:?}"))?
        .0
        .into_inner();
    if bytes.len() > MAX_REPLY {
        return Err("POD reply exceeds prototype byte budget".into());
    }
    bridge_protocol::validate_pod(&bytes)?;
    Ok(bytes)
}

pub(super) fn fields(bytes: &[u8]) -> Result<Vec<Value>, String> {
    bridge_protocol::validate_pod(bytes)?;
    let (_, value) =
        PodDeserializer::deserialize_any_from(bytes).map_err(|e| format!("invalid POD: {e:?}"))?;
    match value {
        Value::Struct(fields) => Ok(fields),
        _ => Err("request payload must be a SPA Struct".into()),
    }
}

pub(super) fn message(
    kind: Kind,
    request_id: u64,
    generation: u64,
    value: Value,
) -> Result<Vec<u8>, String> {
    bridge_protocol::encode(
        Header {
            kind,
            request_id,
            generation,
        },
        &pod(&value)?,
        MAX_REPLY,
    )
}

/// Only the events socket publishes cold node metadata. Both projections retain
/// the same row layouts and current identity/topology used for source admission.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RegistryProjection {
    Full,
    Samples,
}

pub(super) fn registry(
    snapshot: &GraphSnapshot,
    status: ConnectionStatus,
    projection: RegistryProjection,
) -> Result<Value, String> {
    let metadata = projection == RegistryProjection::Full;
    // Bound projection work before constructing a second representation.
    if snapshot.nodes.len() > 128 || snapshot.ports.len() > 256 || snapshot.links.len() > 256 {
        return Err("registry exceeds prototype object budget".into());
    }
    // Source-owned channel descriptions are cold Props metadata, copied without
    // interpreting scientific field names or deriving units in the bridge.
    let catalogs = snapshot
        .nodes
        .iter()
        .map(|node| {
            if !metadata {
                return None;
            }
            match crate::native_property::parse_props_params(&node.props) {
                Err(_) => Some(String::new()), // Unproven absence must block Node info fallback.
                Ok(values) => {
                    use pipewireao_gui::client::{
                        NDARRAY_CHANNELS_PROPERTY, ObservedPropertyValue, PropertyValue,
                    };
                    match values.get(NDARRAY_CHANNELS_PROPERTY) {
                        None => None,
                        Some(ObservedPropertyValue::Value(PropertyValue::String(value))) => {
                            Some(value.clone())
                        }
                        Some(_) => Some(String::new()), // Advertised but unusable; consumer rejects it.
                    }
                }
            }
        })
        .collect::<Vec<_>>();
    let status = format!("{status:?}");
    let catalog_bytes: usize = catalogs.iter().flatten().map(String::len).sum();
    let strings: usize = snapshot
        .nodes
        .iter()
        .map(|n| {
            n.name.len()
                + n.media_class.len()
                + n.state.len()
                + n.queue_id.len()
                + n.device_api.len()
                + n.media_name.len()
                + if metadata {
                    n.info_properties
                        .iter()
                        .map(|(k, v)| k.len() + v.len())
                        .sum::<usize>()
                } else {
                    0
                }
        })
        .sum::<usize>()
        // Direction labels are at most seven bytes.
        + snapshot.ports.iter().map(|p| p.name.len() + 7).sum::<usize>()
        + status.len()
        + snapshot.diagnostic.as_ref().map_or(0, String::len)
        + catalog_bytes;
    let properties: usize = if metadata {
        snapshot.nodes.iter().map(|n| n.info_properties.len()).sum()
    } else {
        0
    };
    let records = 7
        + 14 * snapshot.nodes.len()
        + 3 * properties
        + 6 * snapshot.ports.len()
        + 7 * snapshot.links.len();
    if records > bridge_protocol::MAX_POD_RECORDS {
        return Err(format!(
            "registry needs {records} POD records ({properties} node-info properties); profile limit is {}",
            bridge_protocol::MAX_POD_RECORDS
        ));
    }
    // Each record adds an eight-byte header and at most eight bytes for a
    // primitive body or the string terminator and alignment. Child records
    // already account for the body of each struct.
    if strings + 16 * records > MAX_REPLY {
        return Err("registry exceeds reply byte budget".into());
    }
    let nodes = snapshot
        .nodes
        .iter()
        .zip(catalogs)
        .map(|(n, catalog)| {
            Value::Struct(vec![
                id(n.id),
                n.object_serial.map(long).unwrap_or(Value::None),
                Value::String(n.name.clone()),
                Value::String(n.media_class.clone()),
                Value::String(n.state.clone()),
                Value::String(n.queue_id.clone()),
                long(n.prop_info_revision),
                long(n.props_revision),
                Value::String(n.device_api.clone()),
                Value::String(n.media_name.clone()),
                Value::Struct(if metadata {
                    n.info_properties
                        .iter()
                        .map(|(key, value)| {
                            Value::Struct(vec![
                                Value::String(key.clone()),
                                Value::String(value.clone()),
                            ])
                        })
                        .collect()
                } else {
                    Vec::new()
                }),
                n.client_id
                    .map(|client| long(u64::from(client)))
                    .unwrap_or(Value::None),
                catalog.map(Value::String).unwrap_or(Value::None),
            ])
        })
        .collect();
    let ports = snapshot
        .ports
        .iter()
        .map(|p| {
            Value::Struct(vec![
                id(p.id),
                id(p.node_id),
                Value::String(p.name.clone()),
                Value::String(
                    match p.direction {
                        spa::utils::Direction::Input => "Input",
                        spa::utils::Direction::Output => "Output",
                        _ => "Unknown",
                    }
                    .into(),
                ),
                p.object_serial.map(long).unwrap_or(Value::None),
            ])
        })
        .collect();
    let links = snapshot
        .links
        .iter()
        .map(|l| {
            Value::Struct(vec![
                id(l.id),
                id(l.output_node_id),
                id(l.output_port_id),
                id(l.input_node_id),
                id(l.input_port_id),
                l.object_serial.map(long).unwrap_or(Value::None),
            ])
        })
        .collect();
    Ok(Value::Struct(vec![
        long(snapshot.revision),
        Value::String(status),
        snapshot
            .diagnostic
            .clone()
            .map(Value::String)
            .unwrap_or(Value::None),
        Value::Struct(nodes),
        Value::Struct(ports),
        Value::Struct(links),
    ]))
}

pub(super) fn source<'a>(
    snapshot: &'a GraphSnapshot,
    generation: u64,
    fields: &[Value],
) -> Result<&'a NodeSnapshot, String> {
    if snapshot.generation != generation {
        return Err("stale native connection generation".into());
    }
    let [Value::Id(node), Value::Long(serial), ..] = fields else {
        return Err("expected source Id and object serial Long".into());
    };
    snapshot
        .nodes
        .iter()
        .find(|n| n.id == node.0 && n.object_serial == Some(*serial as u64))
        .ok_or_else(|| "source identity is absent or stale".into())
}

pub(super) fn parameters(node: &NodeSnapshot, fields: &[Value]) -> Result<Value, String> {
    let [_, _, Value::Id(param)] = fields else {
        return Err("Parameters requires source Id, serial Long and parameter Id".into());
    };
    let (records, max_records) = if param.0 == spa::sys::SPA_PARAM_PropInfo {
        (&node.prop_info, MAX_PROP_INFO_RECORDS)
    } else if param.0 == spa::sys::SPA_PARAM_Props {
        (&node.props, MAX_PROPS_RECORDS)
    } else {
        return Err("only observed PropInfo and Props are available".into());
    };
    if records.len() > max_records {
        return Err("parameter snapshot exceeds record budget".into());
    }
    if records.iter().map(|(_, b)| b.len()).sum::<usize>() > MAX_REPLY / 2 {
        return Err("parameter snapshot exceeds prototype byte budget".into());
    }
    let records = records
        .iter()
        .map(|(index, raw)| {
            // Pod::as_bytes omits outer padding. Preserve the header/body exactly,
            // adding only nonsemantic alignment bytes needed by the wire codec.
            let mut bytes = raw.clone();
            bytes.resize((bytes.len() + 7) & !7, 0);
            bridge_protocol::validate_pod(&bytes)?;
            Ok(Value::Struct(vec![id(*index), Value::Bytes(bytes)]))
        })
        .collect::<Result<Vec<_>, String>>()?;
    Ok(Value::Struct(vec![
        id(node.id),
        node.object_serial.map(long).unwrap_or(Value::None),
        long(node.prop_info_revision),
        long(node.props_revision),
        id(param.0),
        Value::Struct(records),
    ]))
}

pub(super) fn sample_header(header: Option<SampleHeader>) -> Value {
    header
        .map(|h| {
            Value::Struct(vec![
                long(h.sequence),
                id(h.flags),
                id(h.offset),
                h.timestamp_nanoseconds
                    .map(Value::Long)
                    .unwrap_or(Value::None),
                Value::Bool(h.discontinuity),
                Value::Bool(h.corrupted),
            ])
        })
        .unwrap_or(Value::None)
}

/// Parse subscription using only the negotiated profile and exact current native
/// identities. Full exact-port proofs are revalidated again by the sample worker.
pub(super) fn subscription(
    snapshot: &GraphSnapshot,
    generation: u64,
    fields: &[Value],
    full: bool,
) -> Result<crate::backend::SubscriptionRequest, String> {
    use pipewireao_gui::client::{
        ConnectionGeneration, NodeIdentity, ObservationKind, PortObservation,
    };
    let raw_fields = if full { 5 } else { 4 };
    let (fields, selection) = if fields.len() == raw_fields + 1 {
        let Value::String(json) = &fields[raw_fields] else {
            return Err("Invalid ndarray selection".into());
        };
        if json.len() > 256 {
            return Err("Ndarray selection exceeds request limit".into());
        }
        let selection: pipewireao_gui::client::NdArraySelection = serde_json::from_str(json)
            .map_err(|error| format!("Invalid ndarray selection: {error}"))?;
        selection.validate().map_err(|error| error.to_string())?;
        (&fields[..raw_fields], selection)
    } else {
        (fields, pipewireao_gui::client::NdArraySelection::default())
    };
    let node = source(snapshot, generation, fields)?;
    let (kind, period, port) = match fields {
        [_, _, Value::Id(kind), Value::Int(period)] if !full => (kind.0, *period, None),
        [_, _, Value::Id(kind), Value::Int(period), Value::None] if full => (kind.0, *period, None),
        [
            _,
            _,
            Value::Id(kind),
            Value::Int(period),
            Value::String(proof),
        ] if full => {
            if proof.len() > MAX_REQUEST {
                return Err("Exact port proof exceeds request limit".into());
            }
            let port: PortObservation =
                serde_json::from_str(proof).map_err(|e| format!("Invalid port proof: {e}"))?;
            (
                kind.0,
                *period,
                Some(port.for_connection(ConnectionGeneration(generation))),
            )
        }
        _ => return Err("Invalid Subscribe fields for negotiated profile".into()),
    };
    let period: u64 = period
        .try_into()
        .map_err(|_| "Sample period must be 20..10000 ms")?;
    let kind = match kind {
        0 => ObservationKind::Video,
        1 => ObservationKind::NdArray,
        _ => return Err("Unsupported observation kind".into()),
    };
    let identity = NodeIdentity::with_object_serial(
        ConnectionGeneration(generation),
        u64::from(node.id),
        node.object_serial,
    );
    let request = crate::backend::SubscriptionRequest {
        source: identity,
        kind,
        period: std::time::Duration::from_millis(period),
        port,
        selection,
    };
    crate::backend::observation::admit_subscription(
        snapshot,
        if full {
            crate::backend::Profile::Full
        } else {
            crate::backend::Profile::Restricted
        },
        &request,
    )?;
    Ok(request)
}
/// Encode engineering events without native POD reinterpretation.
pub(super) fn engineering_message(
    request_id: u64,
    generation: u64,
    event: &pipewireao_gui::engineering::Event,
) -> Result<Vec<u8>, String> {
    bridge_protocol::encode(
        Header {
            kind: Kind::Engineering,
            request_id,
            generation,
        },
        &pipewireao_gui::engineering::encode_event(event)?,
        MAX_REPLY,
    )
}

#[cfg(test)]
#[allow(dead_code)]
#[path = "../../client/src/browser_adapter/projection.rs"]
mod browser_projection;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direct_sample_encoding_matches_generic_pod_bytes() {
        let request_id = u64::MAX - 1;
        let generation = 1 << 63;
        let total = 460_800;
        let offset = CHUNK_BYTES * 14;
        for metadata_len in 0..=16 {
            let metadata: Vec<_> = (0..metadata_len).map(|index| index as u8).collect();
            for size in (0..=16).chain([total - offset, CHUNK_BYTES]) {
                let bytes: Vec<_> = (0..size).map(|index| (index % 251) as u8).collect();
                let expected = message(
                    Kind::Sample,
                    request_id,
                    generation,
                    Value::Struct(vec![
                        long(offset as u64),
                        long(total as u64),
                        Value::Bytes(metadata.clone()),
                        Value::Bytes(bytes.clone()),
                    ]),
                )
                .unwrap();
                assert_eq!(
                    sample_message(request_id, generation, offset, total, &metadata, &bytes)
                        .unwrap(),
                    expected,
                    "metadata length {metadata_len}, chunk length {size}"
                );
            }
        }
        assert!(sample_message(1, 2, 0, 1, &[], &vec![0; CHUNK_BYTES + 1]).is_err());
        assert!(sample_message(1, 2, 0, 1, &vec![0; MAX_REPLY], &[1]).is_err());
    }

    fn metadata_fixture() -> GraphSnapshot {
        use crate::pipewire_worker::{LinkSnapshot, PortSnapshot};
        use spa::pod::{Object, Property};
        use std::{collections::BTreeMap, sync::Arc};
        // Model one instrument definition repeated on four native nodes. This
        // stays below the existing full-registry aggregate string budget.
        let properties = Arc::new(BTreeMap::from([(
            "pipewireao.instrument.definition".into(),
            "x".repeat(33_000),
        )]));
        let catalog = pod(&Value::Object(Object {
            type_: spa::sys::SPA_TYPE_OBJECT_Props,
            id: spa::sys::SPA_PARAM_Props,
            properties: vec![Property::new(
                spa::sys::SPA_PROP_params,
                Value::Struct(vec![
                    Value::String(pipewireao_gui::client::NDARRAY_CHANNELS_PROPERTY.into()),
                    Value::String("source-owned catalog".into()),
                ]),
            )],
        }))
        .unwrap();
        GraphSnapshot {
            generation: 7,
            revision: 11,
            connection_status: crate::pipewire_worker::ConnectionStatus::Connected,
            nodes: (3..7)
                .map(|id| NodeSnapshot {
                    id,
                    object_serial: Some(u64::from(id) + 6),
                    client_id: Some(20),
                    name: format!("source-{id}"),
                    media_class: "Data/Source".into(),
                    state: "Running".into(),
                    queue_id: format!("queue-{id}"),
                    device_api: "pipewireao.queue".into(),
                    media_name: "ndarray".into(),
                    prop_info_revision: 5,
                    props_revision: 6,
                    info_properties: Arc::clone(&properties),
                    props: Arc::new(vec![(0, catalog.clone())]),
                    ..Default::default()
                })
                .collect(),
            ports: vec![PortSnapshot {
                id: 13,
                object_serial: Some(103),
                node_id: 3,
                name: "out".into(),
                direction: spa::utils::Direction::Output,
            }],
            links: vec![LinkSnapshot {
                id: 14,
                object_serial: Some(104),
                output_node_id: 3,
                output_port_id: 13,
                input_node_id: 4,
                input_port_id: 15,
                state: "active".into(),
            }],
            ..Default::default()
        }
    }

    fn record_count(value: &Value) -> usize {
        1 + match value {
            Value::Struct(fields) => fields.iter().map(record_count).sum(),
            _ => 0,
        }
    }

    #[test]
    fn malformed_props_cannot_hide_an_invalid_catalog_with_node_information() {
        use pipewireao_gui::client::{
            ConnectionGeneration, NDARRAY_CHANNELS_PROPERTY, ObservedPropertyValue, PropertyValue,
        };
        use spa::pod::{Object, Property};
        use std::{collections::BTreeMap, sync::Arc};
        let mut snapshot = metadata_fixture();
        snapshot.nodes.truncate(1);
        let node = &mut snapshot.nodes[0];
        node.device_api.clear();
        let description = serde_json::json!({"version":1,"outputs":[{
            "port":"out","schema":"owner/scalars/1","element_type":18,"layout":1,
            "shape":[1],"channels":[{"name":"value","index":0,"title":"Value","units":null}]
        }]})
        .to_string();
        node.info_properties = Arc::new(BTreeMap::from([(
            NDARRAY_CHANNELS_PROPERTY.into(),
            description.clone(),
        )]));
        node.props = Arc::new(vec![(
            0,
            pod(&Value::Object(Object {
                type_: spa::sys::SPA_TYPE_OBJECT_Props,
                id: spa::sys::SPA_PARAM_Props,
                properties: vec![Property::new(
                    spa::sys::SPA_PROP_params,
                    Value::Struct(vec![
                        Value::String(NDARRAY_CHANNELS_PROPERTY.into()),
                        Value::Int(1),
                        Value::String("dangling".into()),
                    ]),
                )],
            }))
            .unwrap(),
        )]);
        let bytes = pod(&registry(
            &snapshot,
            snapshot.connection_status,
            RegistryProjection::Full,
        )
        .unwrap())
        .unwrap();
        let portable = crate::bridge_pod::decode(&bytes).unwrap();
        let projected = browser_projection::registry(&portable, ConnectionGeneration(1)).unwrap();
        let node = &projected.graph.nodes[0];
        assert_eq!(node.info_properties[NDARRAY_CHANNELS_PROPERTY], description);
        assert_eq!(
            node.props_params
                .as_ref()
                .and_then(|values| values.get(NDARRAY_CHANNELS_PROPERTY)),
            Some(&ObservedPropertyValue::Value(PropertyValue::String(
                String::new()
            )))
        );
        use pipewireao_gui::client::{
            AdapterEvent, ClientModel, NdArrayElementType, NdArrayFrameSnapshot, NdArrayLayout,
            SampleBytes, SampleSnapshot,
        };
        let source = node.identity.unwrap();
        let mut model = ClientModel::default();
        model.reduce_event(AdapterEvent::Graph {
            generation: ConnectionGeneration(1),
            revision: 1,
            snapshot: projected.graph.clone(),
        });
        model.reduce_intent(pipewireao_gui::client::ClientIntent::RequestObservation {
            observation: pipewireao_gui::client::ObservationId::new(
                "catalog",
                pipewireao_gui::client::ViewBinding::Source,
            ),
            kind: pipewireao_gui::client::ObservationKind::NdArray,
            source,
        });
        model.reduce_event(AdapterEvent::Sample {
            generation: ConnectionGeneration(1),
            sample: SampleSnapshot::NdArray(NdArrayFrameSnapshot {
                metadata_records: Vec::new(),
                trigger_classification: None,
                optical_classification: None,
                acquisition: None,
                source,
                sample_revision: 1,
                header: None,
                native_shape: vec![1],
                native_rank: 1,
                rows: 1,
                columns: 1,
                element_type: NdArrayElementType::F32Le,
                layout: NdArrayLayout::RowMajor,
                schema: "owner/scalars/1".into(),
                bytes: Arc::new(SampleBytes::new(vec![0; 4])),
            }),
        });
        assert!(model.snapshot().ndarray_channels(source).is_err());
        let mut without_props = projected.graph;
        without_props.nodes[0].props_params = None;
        model.reduce_event(AdapterEvent::Graph {
            generation: ConnectionGeneration(1),
            revision: 2,
            snapshot: without_props,
        });
        assert!(model.snapshot().ndarray_channels(source).unwrap().is_some());
    }

    #[test]
    fn sample_registry_omits_cold_metadata_without_identity_or_topology_loss() {
        let snapshot = metadata_fixture();
        let full = registry(
            &snapshot,
            snapshot.connection_status,
            RegistryProjection::Full,
        )
        .unwrap();
        let compact = registry(
            &snapshot,
            snapshot.connection_status,
            RegistryProjection::Samples,
        )
        .unwrap();
        let full_bytes = pod(&full).unwrap();
        let compact_bytes = pod(&compact).unwrap();
        println!(
            "Registry fixture: full={} bytes/{} records, samples={} bytes/{} records, repeated instrument definitions=4 x 33000 bytes",
            full_bytes.len(),
            record_count(&full),
            compact_bytes.len(),
            record_count(&compact)
        );
        assert!(compact_bytes.len() * 20 < full_bytes.len());
        assert_eq!(record_count(&full) - record_count(&compact), 12);
        let Value::Struct(full_fields) = full else {
            panic!("registry")
        };
        let Value::Struct(compact_fields) = compact else {
            panic!("registry")
        };
        for index in [0, 1, 2, 4, 5] {
            assert_eq!(full_fields[index], compact_fields[index]);
        }
        let Value::Struct(full_nodes) = &full_fields[3] else {
            panic!("nodes")
        };
        let Value::Struct(compact_nodes) = &compact_fields[3] else {
            panic!("nodes")
        };
        assert_eq!(full_nodes.len(), compact_nodes.len());
        for (full, compact) in full_nodes.iter().zip(compact_nodes) {
            let Value::Struct(full) = full else {
                panic!("node")
            };
            let Value::Struct(compact) = compact else {
                panic!("node")
            };
            assert_eq!(full.len(), 13);
            assert_eq!(compact.len(), 13);
            for index in [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 11] {
                assert_eq!(full[index], compact[index]);
            }
            assert!(matches!(&full[10], Value::Struct(rows) if rows.len() == 1));
            assert_eq!(full[12], Value::String("source-owned catalog".into()));
            assert_eq!(compact[10], Value::Struct(vec![]));
            assert_eq!(compact[12], Value::None);
        }
        let mut changed_metadata = snapshot;
        for node in &mut changed_metadata.nodes {
            node.info_properties = Default::default();
            node.props = Default::default();
        }
        assert_eq!(
            compact_bytes,
            pod(&registry(
                &changed_metadata,
                changed_metadata.connection_status,
                RegistryProjection::Samples
            )
            .unwrap())
            .unwrap()
        );
    }

    #[test]
    fn sample_registry_native_to_browser_projection_preserves_socket_lifecycle() {
        use super::browser_projection::{self, Session};
        use pipewireao_gui::client::{ConnectionGeneration, NodeIdentity, ObservationKind};
        let mut snapshot = metadata_fixture();
        let hello = |generation| {
            message(
                Kind::Hello,
                0,
                generation,
                Value::Struct(vec![
                    Value::String("pipewireao-bridge.v5".into()),
                    Value::Bool(true),
                    Value::Int(MAX_SAMPLE as i32),
                    Value::Int(CHUNK_BYTES as i32),
                    Value::Bool(true),
                ]),
            )
            .unwrap()
        };
        let frame = |snapshot: &GraphSnapshot| {
            message(
                Kind::Registry,
                0,
                snapshot.generation,
                registry(
                    snapshot,
                    snapshot.connection_status,
                    RegistryProjection::Samples,
                )
                .unwrap(),
            )
            .unwrap()
        };
        let project = |session: &mut Session, snapshot: &GraphSnapshot, generation| {
            let bytes = frame(snapshot);
            let message = session.receive(&bytes).unwrap();
            let value = crate::bridge_pod::decode(message.payload).unwrap();
            browser_projection::registry(&value, generation).unwrap()
        };
        let source = NodeIdentity::with_object_serial(ConnectionGeneration(1), 3, Some(9));
        let mut session = Session::default();
        assert!(session.receive(&frame(&snapshot)).is_err());
        session.receive(&hello(7)).unwrap();
        let graph = project(&mut session, &snapshot, ConnectionGeneration(1));
        assert!(graph.contains(source));
        assert!(
            graph
                .verify_source(source, ObservationKind::NdArray)
                .is_ok()
        );
        assert!(graph.verify_source(source, ObservationKind::Video).is_err());
        assert!(graph.graph.nodes[0].info_properties.is_empty());
        assert!(graph.graph.nodes[0].props_params.is_none());
        assert_eq!(graph.graph.ports[0].object_serial, Some(103));
        assert_eq!(graph.graph.links[0].object_serial, Some(104));
        snapshot.revision += 1;
        snapshot.nodes[0].object_serial = Some(10);
        let graph = project(&mut session, &snapshot, ConnectionGeneration(1));
        assert!(
            graph
                .verify_source(source, ObservationKind::NdArray)
                .is_err()
        );
        assert!(self::source(&snapshot, 7, &[id(3), long(9)]).is_err());
        snapshot.generation = 8;
        assert!(session.receive(&frame(&snapshot)).is_err());
        let mut reconnected = Session::default();
        reconnected.receive(&hello(8)).unwrap();
        let graph = project(&mut reconnected, &snapshot, ConnectionGeneration(2));
        assert!(
            graph
                .verify_source(source, ObservationKind::NdArray)
                .is_err()
        );
        let current = NodeIdentity::with_object_serial(ConnectionGeneration(2), 3, Some(10));
        assert!(
            graph
                .verify_source(current, ObservationKind::NdArray)
                .is_ok()
        );
        snapshot.nodes.clear();
        let graph = project(&mut reconnected, &snapshot, ConnectionGeneration(2));
        assert!(
            graph
                .verify_source(current, ObservationKind::NdArray)
                .is_err()
        );
    }

    #[test]
    fn large_instrument_metadata_fits_the_registry_reply() {
        use pipewireao_gui::operator_view::instrument::INSTRUMENT_PROPERTY;
        let mut snapshot = metadata_fixture();
        let instrument = "x".repeat(305_000);
        snapshot.nodes[0].info_properties =
            std::sync::Arc::new([(INSTRUMENT_PROPERTY.into(), instrument.clone())].into());
        let bytes = pod(&registry(
            &snapshot,
            snapshot.connection_status,
            RegistryProjection::Full,
        )
        .unwrap())
        .unwrap();
        assert!(bytes.len() <= MAX_REPLY);
        let portable = crate::bridge_pod::decode(&bytes).unwrap();
        let projected = browser_projection::registry(
            &portable,
            pipewireao_gui::client::ConnectionGeneration(1),
        )
        .unwrap();
        assert_eq!(
            projected.graph.nodes[0].info_properties[INSTRUMENT_PROPERTY],
            instrument
        );
    }

    #[test]
    fn registry_projection_keeps_object_and_transmitted_string_limits() {
        let mut snapshot = metadata_fixture();
        snapshot.nodes = vec![NodeSnapshot::default(); 129];
        for projection in [RegistryProjection::Full, RegistryProjection::Samples] {
            assert!(registry(&snapshot, snapshot.connection_status, projection).is_err());
        }
        snapshot.nodes = vec![NodeSnapshot {
            name: "x".repeat(MAX_REPLY - 8),
            ..Default::default()
        }];
        for projection in [RegistryProjection::Full, RegistryProjection::Samples] {
            assert!(registry(&snapshot, snapshot.connection_status, projection).is_err());
        }
    }

    #[test]
    fn channel_transport_native_registry_serializes_extended_rows_without_identity_loss() {
        use crate::pipewire_worker::{LinkSnapshot, PortSnapshot};
        use pipewireao_gui::{bridge_pod::Value as Portable, client::MAX_NDARRAY_CHANNELS_BYTES};
        use spa::pod::{Object, Property};
        let text = "x".repeat(MAX_NDARRAY_CHANNELS_BYTES);
        let props = pod(&Value::Object(Object {
            type_: spa::sys::SPA_TYPE_OBJECT_Props,
            id: spa::sys::SPA_PARAM_Props,
            properties: vec![Property::new(
                spa::sys::SPA_PROP_params,
                Value::Struct(vec![
                    Value::String(pipewireao_gui::client::NDARRAY_CHANNELS_PROPERTY.into()),
                    Value::String(text.clone()),
                ]),
            )],
        }))
        .unwrap();
        let snapshot = GraphSnapshot {
            revision: u64::MAX,
            nodes: vec![NodeSnapshot {
                id: 42,
                object_serial: Some(u64::MAX),
                client_id: Some(u32::MAX),
                props: std::sync::Arc::new(vec![(0, props)]),
                ..Default::default()
            }],
            ports: vec![PortSnapshot {
                id: 11,
                object_serial: Some(u64::MAX - 1),
                node_id: 42,
                name: "out".into(),
                direction: spa::utils::Direction::Output,
            }],
            links: vec![LinkSnapshot {
                id: 12,
                object_serial: Some(i64::MIN as u64),
                output_node_id: 42,
                output_port_id: 11,
                input_node_id: 43,
                input_port_id: 13,
                state: "active".into(),
            }],
            ..Default::default()
        };
        let native = registry(
            &snapshot,
            snapshot.connection_status,
            RegistryProjection::Full,
        )
        .unwrap();
        let encoded = pod(&native).unwrap();
        assert_eq!(
            fields(&encoded).unwrap(),
            match native {
                Value::Struct(fields) => fields,
                _ => unreachable!(),
            }
        );
        let Portable::Struct(fields) = pipewireao_gui::bridge_pod::decode(&encoded).unwrap() else {
            panic!("registry")
        };
        assert_eq!(fields[0], Portable::Long(-1));
        for (field, width, serial_index, serial) in
            [(3, 13, 1, -1), (4, 5, 4, -2), (5, 6, 5, i64::MIN)]
        {
            let Portable::Struct(rows) = &fields[field] else {
                panic!("rows")
            };
            let Portable::Struct(row) = &rows[0] else {
                panic!("row")
            };
            assert_eq!(row.len(), width);
            assert_eq!(row[serial_index], Portable::Long(serial));
            if field == 3 {
                assert_eq!(row[11], Portable::Long(i64::from(u32::MAX)));
                assert_eq!(row[12], Portable::String(text.clone()));
            }
        }
    }

    #[test]
    fn channel_transport_oversized_catalog_stays_advertised_as_unusable() {
        use pipewireao_gui::{
            bridge_pod::Value as Portable,
            client::{MAX_NDARRAY_CHANNELS_BYTES, NDARRAY_CHANNELS_PROPERTY},
        };
        use spa::pod::{Object, Property};
        let props = pod(&Value::Object(Object {
            type_: spa::sys::SPA_TYPE_OBJECT_Props,
            id: spa::sys::SPA_PARAM_Props,
            properties: vec![Property::new(
                spa::sys::SPA_PROP_params,
                Value::Struct(vec![
                    Value::String(NDARRAY_CHANNELS_PROPERTY.into()),
                    Value::String("x".repeat(MAX_NDARRAY_CHANNELS_BYTES + 1)),
                ]),
            )],
        }))
        .unwrap();
        let snapshot = GraphSnapshot {
            nodes: vec![NodeSnapshot {
                id: 42,
                props: std::sync::Arc::new(vec![(0, props)]),
                ..Default::default()
            }],
            ..Default::default()
        };
        let Portable::Struct(fields) = pipewireao_gui::bridge_pod::decode(
            &pod(&registry(
                &snapshot,
                snapshot.connection_status,
                RegistryProjection::Full,
            )
            .unwrap())
            .unwrap(),
        )
        .unwrap() else {
            panic!("registry")
        };
        let Portable::Struct(rows) = &fields[3] else {
            panic!("nodes")
        };
        let Portable::Struct(node) = &rows[0] else {
            panic!("node")
        };
        assert_eq!(node[12], Portable::String(String::new()));
        let without = GraphSnapshot {
            nodes: vec![NodeSnapshot {
                id: 42,
                ..Default::default()
            }],
            ..Default::default()
        };
        let Value::Struct(fields) = registry(
            &without,
            without.connection_status,
            RegistryProjection::Full,
        )
        .unwrap() else {
            panic!("registry")
        };
        let Value::Struct(rows) = &fields[3] else {
            panic!("nodes")
        };
        let Value::Struct(node) = &rows[0] else {
            panic!("node")
        };
        assert_eq!(node[12], Value::None);
    }

    #[test]
    fn native_pod_codec_preserves_full_width_values_and_float_bits() {
        let value = Value::Struct(vec![
            long(u64::MAX),
            Value::Double(-0.0),
            Value::Bytes(f32::from_bits(0x7fc0_1234).to_le_bytes().to_vec()),
        ]);
        let decoded = fields(&pod(&value).unwrap()).unwrap();
        assert!(matches!(decoded[0], Value::Long(-1)));
        assert!(matches!(decoded[1], Value::Double(x) if x.to_bits() == (-0.0f64).to_bits()));
        assert!(matches!(&decoded[2], Value::Bytes(x) if x == &0x7fc0_1234u32.to_le_bytes()));
    }
    #[test]
    fn missing_native_identity_cannot_bind_a_request() {
        assert!(source(&GraphSnapshot::default(), 1, &[id(2), long(3)]).is_err());
        assert!(source(&GraphSnapshot::default(), 0, &[id(2), long(3)]).is_err());
    }

    #[test]
    fn observed_parameter_pod_is_forwarded_without_json_or_body_changes() {
        use spa::pod::{Object, Property};
        let original = pod(&Value::Object(Object {
            type_: spa::sys::SPA_TYPE_OBJECT_Props,
            id: spa::sys::SPA_PARAM_Props,
            properties: vec![Property::new(
                spa::sys::SPA_PROP_params,
                Value::Struct(vec![Value::String("counter".into()), long(u64::MAX)]),
            )],
        }))
        .unwrap();
        let mut native = original.clone();
        let unpadded = 8 + u32::from_le_bytes(native[..4].try_into().unwrap()) as usize;
        native.truncate(unpadded);
        let node = NodeSnapshot {
            id: 3,
            object_serial: Some(9),
            props: std::sync::Arc::new(vec![(7, native.clone())]),
            ..Default::default()
        };
        let Value::Struct(reply) =
            parameters(&node, &[id(3), long(9), id(spa::sys::SPA_PARAM_Props)]).unwrap()
        else {
            panic!("expected struct")
        };
        let Value::Struct(records) = &reply[5] else {
            panic!("missing parameter records")
        };
        let Value::Struct(record) = &records[0] else {
            panic!("missing parameter record")
        };
        assert_eq!(record[0], id(7));
        let Value::Bytes(forwarded) = &record[1] else {
            panic!("missing POD bytes")
        };
        assert_eq!(&forwarded[..native.len()], native);
        assert_eq!(forwarded, &original);
    }
    #[test]
    fn registry_port_direction_is_a_stable_wire_value() {
        let snapshot = GraphSnapshot {
            ports: [spa::utils::Direction::Input, spa::utils::Direction::Output]
                .into_iter()
                .enumerate()
                .map(|(index, direction)| crate::pipewire_worker::PortSnapshot {
                    id: index as u32,
                    object_serial: Some(9 + index as u64),
                    node_id: 3,
                    name: "port".into(),
                    direction,
                })
                .collect(),
            ..Default::default()
        };
        let Value::Struct(reply) = registry(
            &snapshot,
            snapshot.connection_status,
            RegistryProjection::Full,
        )
        .unwrap() else {
            panic!("registry struct")
        };
        let Value::Struct(ports) = &reply[4] else {
            panic!("ports struct")
        };
        for (row, expected) in ports.iter().zip(["Input", "Output"]) {
            let Value::Struct(row) = row else {
                panic!("port row")
            };
            assert_eq!(row[3], Value::String(expected.into()));
        }
    }

    #[test]
    fn large_registry_fits_the_wire_profile() {
        use crate::pipewire_worker::{LinkSnapshot, PortSnapshot};
        use std::{collections::BTreeMap, sync::Arc};
        let properties = Arc::new(
            (0..64)
                .map(|index| (format!("key{index}"), "value".into()))
                .collect::<BTreeMap<_, _>>(),
        );
        let mut snapshot = GraphSnapshot {
            nodes: (0..128)
                .map(|id| NodeSnapshot {
                    id,
                    info_properties: Arc::clone(&properties),
                    ..Default::default()
                })
                .collect(),
            ports: (0..256)
                .map(|id| PortSnapshot {
                    id,
                    object_serial: None,
                    node_id: 0,
                    name: "port".into(),
                    direction: spa::utils::Direction::Output,
                })
                .collect(),
            links: (0..256)
                .map(|id| LinkSnapshot {
                    id,
                    object_serial: None,
                    output_node_id: 0,
                    output_port_id: 0,
                    input_node_id: 1,
                    input_port_id: 1,
                    state: "active".into(),
                })
                .collect(),
            ..Default::default()
        };
        let bytes = pod(&registry(
            &snapshot,
            snapshot.connection_status,
            RegistryProjection::Full,
        )
        .unwrap())
        .unwrap();
        assert!(bytes.len() <= MAX_REPLY);
        let native = fields(&bytes).unwrap();
        assert_eq!(native.len(), 6);
        let pipewireao_gui::bridge_pod::Value::Struct(portable) =
            pipewireao_gui::bridge_pod::decode(&bytes).unwrap()
        else {
            panic!("registry struct")
        };
        for (index, expected) in [(3, 128), (4, 256), (5, 256)] {
            let pipewireao_gui::bridge_pod::Value::Struct(rows) = &portable[index] else {
                panic!("registry rows")
            };
            assert_eq!(rows.len(), expected);
        }

        let excessive_properties = Arc::new(
            (0..80)
                .map(|index| (format!("key{index}"), "value".into()))
                .collect::<BTreeMap<_, _>>(),
        );
        for node in &mut snapshot.nodes {
            node.info_properties = Arc::clone(&excessive_properties);
        }
        let error = registry(
            &snapshot,
            snapshot.connection_status,
            RegistryProjection::Full,
        )
        .unwrap_err();
        assert!(error.contains("POD records"), "{error}");
    }
}

#[cfg(test)]
mod full_observation_tests {
    use super::*;
    use std::{collections::BTreeMap, sync::Arc};
    #[test]
    fn native_application_streams_require_full_profile() {
        let snapshot = GraphSnapshot {
            generation: 7,
            connection_status: crate::pipewire_worker::ConnectionStatus::Connected,
            nodes: vec![NodeSnapshot {
                id: 3,
                object_serial: Some(9),
                media_class: "Stream/Output/Application".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let mut fields = vec![id(3), long(9), id(1), Value::Int(20)];
        assert!(subscription(&snapshot, 7, &fields, false).is_err());
        fields.push(Value::None);
        assert!(subscription(&snapshot, 7, &fields, true).is_ok());
        assert!(subscription(&snapshot, 8, &fields, true).is_err());
    }
    #[test]
    fn selected_subscriptions_validate_demand_in_both_profiles() {
        use pipewireao_gui::{client::NdArraySelection, operator_view::OpticalClassification};
        let snapshot = GraphSnapshot {
            generation: 7,
            connection_status: crate::pipewire_worker::ConnectionStatus::Connected,
            nodes: vec![NodeSnapshot {
                id: 3,
                object_serial: Some(9),
                media_class: "Data/Source".into(),
                device_api: "pipewireao.queue".into(),
                queue_id: "q".into(),
                info_properties: Arc::new(BTreeMap::from([
                    ("queue.storage".into(), "copy".into()),
                    ("queue.overflow".into(), "drop-oldest".into()),
                    ("queue.max-buffers".into(), "1".into()),
                ])),
                ..Default::default()
            }],
            ..Default::default()
        };
        let selection = NdArraySelection {
            optical_classification: Some(OpticalClassification::Fringed),
            trigger_state: None,
        };
        for full in [false, true] {
            let mut fields = vec![id(3), long(9), id(1), Value::Int(20)];
            if full {
                fields.push(Value::None);
            }
            assert!(
                subscription(&snapshot, 7, &fields, full)
                    .unwrap()
                    .selection
                    .is_raw()
            );
            fields.push(Value::String(serde_json::to_string(&selection).unwrap()));
            assert_eq!(
                subscription(&snapshot, 7, &fields, full).unwrap().selection,
                selection
            );
            *fields.last_mut().unwrap() =
                Value::String(r#"{"optical_classification":"mixed"}"#.into());
            assert!(subscription(&snapshot, 7, &fields, full).is_err());
            *fields.last_mut().unwrap() = Value::String(r#"{"invented":true}"#.into());
            assert!(subscription(&snapshot, 7, &fields, full).is_err());
            *fields.last_mut().unwrap() = Value::String("x".repeat(257));
            assert!(subscription(&snapshot, 7, &fields, full).is_err());
            *fields.last_mut().unwrap() = Value::String(serde_json::to_string(&selection).unwrap());
            fields[2] = id(0);
            assert!(subscription(&snapshot, 7, &fields, full).is_err());
        }
    }
    #[test]
    fn exact_port_proof_survives_observer_generation_projection_but_not_serial_replacement() {
        use pipewireao_gui::client::{ConnectionGeneration, NodeIdentity, PortObservation};
        let mut snapshot = GraphSnapshot {
            generation: 7,
            connection_status: crate::pipewire_worker::ConnectionStatus::Connected,
            nodes: vec![NodeSnapshot {
                id: 3,
                object_serial: Some(9),
                media_class: "Data/Source".into(),
                device_api: "pipewireao.queue".into(),
                queue_id: "q".into(),
                info_properties: Arc::new(BTreeMap::from([
                    ("queue.storage".into(), "copy".into()),
                    ("queue.overflow".into(), "drop-oldest".into()),
                    ("queue.max-buffers".into(), "1".into()),
                ])),
                ..Default::default()
            }],
            ports: vec![crate::pipewire_worker::PortSnapshot {
                id: 4,
                object_serial: Some(10),
                node_id: 3,
                name: "out".into(),
                direction: spa::utils::Direction::Output,
            }],
            ..Default::default()
        };
        let proof = PortObservation::resolve(
            &snapshot.observation_snapshot(),
            NodeIdentity::with_object_serial(ConnectionGeneration(7), 3, Some(9)),
            4,
        )
        .unwrap()
        .for_connection(ConnectionGeneration(999));
        let fields = vec![
            id(3),
            long(9),
            id(1),
            Value::Int(20),
            Value::String(serde_json::to_string(&proof).unwrap()),
        ];
        assert!(subscription(&snapshot, 7, &fields, true).is_ok());
        assert!(subscription(&snapshot, 7, &fields, false).is_err());
        snapshot.ports[0].object_serial = Some(11);
        assert!(subscription(&snapshot, 7, &fields, true).is_err());
    }
}

#[cfg(test)]
pub(super) fn project_sample(
    metadata: &[u8],
    source: pipewireao_gui::client::NodeIdentity,
    bytes: Vec<u8>,
) -> Result<pipewireao_gui::client::SampleSnapshot, String> {
    project_sample_kind(
        metadata,
        source,
        pipewireao_gui::client::ObservationKind::NdArray,
        bytes,
    )
}

#[cfg(test)]
pub(super) fn project_sample_kind(
    metadata: &[u8],
    source: pipewireao_gui::client::NodeIdentity,
    kind: pipewireao_gui::client::ObservationKind,
    bytes: Vec<u8>,
) -> Result<pipewireao_gui::client::SampleSnapshot, String> {
    browser_projection::metadata(metadata, source, kind)?.sample(bytes)
}
