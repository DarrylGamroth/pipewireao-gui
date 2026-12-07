use crate::{
    bridge_pod::{self, Value},
    bridge_properties::{MAX_PROP_INFO_RECORDS, MAX_PROPS_RECORDS},
    client::*,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

pub(super) const MAX_SAMPLE: usize = 8 * 1024 * 1024;
pub(super) const MAX_FULL_SAMPLE: usize = 128 * 1024 * 1024;
pub(super) const CHUNK_BYTES: usize = 32 * 1024;
pub(super) const MAX_REPLY: usize = 1024 * 1024;

pub(super) fn fields(v: &Value) -> Result<&[Value], String> {
    match v {
        Value::Struct(x) => Ok(x),
        _ => Err("expected SPA Struct".into()),
    }
}
pub(super) fn id(v: &Value) -> Result<u32, String> {
    match v {
        Value::Id(x) => Ok(*x),
        _ => Err("expected SPA Id".into()),
    }
}
pub(super) fn long(v: &Value) -> Result<u64, String> {
    match v {
        Value::Long(x) => Ok(*x as u64),
        _ => Err("expected SPA Long".into()),
    }
}
pub(super) fn text(v: &Value) -> Result<&str, String> {
    match v {
        Value::String(x) => Ok(x),
        _ => Err("expected SPA String".into()),
    }
}
pub(super) fn optional_long(v: &Value) -> Result<Option<u64>, String> {
    match v {
        Value::None => Ok(None),
        _ => long(v).map(Some),
    }
}
pub(super) fn optional_text(v: &Value) -> Result<Option<String>, String> {
    match v {
        Value::None => Ok(None),
        _ => text(v).map(|s| Some(s.into())),
    }
}

#[cfg(test)]
pub(super) fn hello(v: &Value) -> Result<(), String> {
    hello_for(v, false)
}
pub(super) fn hello_for(v: &Value, full: bool) -> Result<(), String> {
    match fields(v)? {
        [
            Value::String(protocol),
            Value::Bool(true),
            Value::Int(sample),
            Value::Int(chunk),
            Value::Bool(true),
        ] if protocol
            == if full {
                crate::engineering::FULL_PROTOCOL
            } else {
                "pipewireao-bridge.v5"
            }
            && *sample
                == if full {
                    MAX_FULL_SAMPLE as i32
                } else {
                    MAX_SAMPLE as i32
                }
            && *chunk == CHUNK_BYTES as i32 =>
        {
            Ok(())
        }
        _ => Err("unsupported bridge Hello or limits".into()),
    }
}

/// Native socket identity is verified before any POD reaches a projection.
#[derive(Default)]
pub(super) struct Session {
    pub generation: Option<u64>,
    pub full_profile: bool,
}
impl Session {
    pub fn receive<'a>(
        &mut self,
        bytes: &'a [u8],
    ) -> Result<crate::bridge_protocol::Message<'a>, String> {
        use crate::bridge_protocol::{self, Kind};
        let message = bridge_protocol::decode(bytes, MAX_REPLY)?;
        match self.generation {
            None => {
                if message.header.kind != Kind::Hello || message.header.request_id != 0 {
                    return Err("bridge message arrived before Hello".into());
                }
                hello_for(&bridge_pod::decode(message.payload)?, self.full_profile)?;
                self.generation = Some(message.header.generation);
            }
            Some(generation) => {
                if generation != message.header.generation {
                    return Err("native socket generation changed".into());
                }
                if message.header.kind == Kind::Hello {
                    return Err("duplicate bridge Hello".into());
                }
            }
        }
        Ok(message)
    }
}

/// The outer sample POD borrows its Bytes fields for the duration of a poll.
pub(super) struct SampleChunk<'a> {
    pub offset: i64,
    pub total: i64,
    pub metadata: &'a [u8],
    pub bytes: &'a [u8],
}

impl<'a> SampleChunk<'a> {
    pub fn decode(payload: &'a [u8]) -> Result<Self, String> {
        crate::bridge_protocol::validate_pod(payload)?;
        if payload[4..8] != 14u32.to_le_bytes() {
            return Err("invalid sample chunk".into());
        }

        let mut fields = &payload[8..];
        let offset = Self::field(&mut fields, 5)?;
        let total = Self::field(&mut fields, 5)?;
        let metadata = Self::field(&mut fields, 9)?;
        let bytes = Self::field(&mut fields, 9)?;
        if !fields.is_empty() {
            return Err("invalid sample chunk".into());
        }
        // Structural validation requires each Long body to be exactly 8 bytes.
        Ok(Self {
            offset: i64::from_le_bytes(offset.try_into().unwrap()),
            total: i64::from_le_bytes(total.try_into().unwrap()),
            metadata,
            bytes,
        })
    }

    fn field(fields: &mut &'a [u8], kind: u32) -> Result<&'a [u8], String> {
        let Some((header, body)) = fields.split_at_checked(8) else {
            return Err("invalid sample chunk".into());
        };
        if header[4..] != kind.to_le_bytes() {
            return Err("invalid sample chunk".into());
        }
        // The validated root is a Struct, so each child and its padding fit.
        let size = u32::from_le_bytes(header[..4].try_into().unwrap()) as usize;
        *fields = &body[size.next_multiple_of(8)..];
        Ok(&body[..size])
    }
}

#[derive(Clone, Debug)]
pub(super) struct Registry {
    pub revision: u64,
    pub graph: GraphSnapshot,
    pub revisions: BTreeMap<NodeIdentity, (u64, u64)>,
}
impl Registry {
    pub fn contains(&self, source: NodeIdentity) -> bool {
        self.revisions.contains_key(&source)
    }
    #[cfg(test)]
    pub fn verify_source(&self, source: NodeIdentity, kind: ObservationKind) -> Result<(), String> {
        self.verify_source_for(source, kind, false)
    }
    pub fn verify_source_for(
        &self,
        source: NodeIdentity,
        kind: ObservationKind,
        full: bool,
    ) -> Result<(), String> {
        let node = self
            .graph
            .nodes
            .iter()
            .find(|n| n.identity == Some(source))
            .ok_or("source identity is absent or stale")?;
        if source.object_serial.is_none()
            || (!full && (node.device_api != "pipewireao.queue" || node.queue_id.is_empty()))
        {
            return Err(
                "browser observations require a declared PipeWireAO queue with an object serial"
                    .into(),
            );
        }
        if !matches!(
            (kind, node.media_class.as_str()),
            (ObservationKind::Video, "Video/Source") | (ObservationKind::NdArray, "Data/Source")
        ) && !(full && kind == ObservationKind::NdArray && node.is_ndarray_source())
        {
            return Err("source media class does not match observation kind".into());
        }
        Ok(())
    }
}

pub(super) fn registry(
    value: &Value,
    generation: ConnectionGeneration,
) -> Result<Registry, String> {
    let [revision, status, diagnostic, nodes, ports, links] = fields(value)? else {
        return Err("invalid Registry shape".into());
    };
    let mut graph = GraphSnapshot {
        connection_status: match text(status)? {
            "Connecting" => ConnectionStatus::Connecting,
            "Connected" => ConnectionStatus::Connected,
            "Disconnected" => ConnectionStatus::Disconnected,
            _ => return Err("unknown connection status".into()),
        },
        diagnostic: optional_text(diagnostic)?,
        ..Default::default()
    };
    let rows = fields(nodes)?;
    if rows.len() > 128 || fields(ports)?.len() > 256 || fields(links)?.len() > 256 {
        return Err("Registry object limit exceeded".into());
    }
    let mut revisions = BTreeMap::new();
    for row in rows {
        let f = fields(row)?;
        if !matches!(f.len(), 8 | 10 | 11 | 13) {
            return Err("invalid Registry node shape".into());
        }
        let source =
            NodeIdentity::with_object_serial(generation, id(&f[0])? as u64, optional_long(&f[1])?);
        if revisions
            .insert(source, (long(&f[6])?, long(&f[7])?))
            .is_some()
            || graph
                .nodes
                .iter()
                .any(|n| n.object_id() == source.object_id)
        {
            return Err("duplicate Registry node".into());
        }
        let mut node = NodeSnapshot {
            identity: Some(source),
            name: text(&f[2])?.into(),
            media_class: text(&f[3])?.into(),
            state: text(&f[4])?.into(),
            queue_id: text(&f[5])?.into(),
            ..Default::default()
        };
        if f.len() >= 10 {
            node.device_api = text(&f[8])?.into();
            node.media_name = text(&f[9])?.into();
        }
        if f.len() >= 11 {
            let mut properties = BTreeMap::new();
            for entry in fields(&f[10])? {
                let [key, value] = fields(entry)? else {
                    return Err("invalid node-info dictionary".into());
                };
                if properties
                    .insert(text(key)?.to_owned(), text(value)?.to_owned())
                    .is_some()
                {
                    return Err("duplicate node-info key".into());
                }
            }
            node.info_properties = Arc::new(properties);
        }
        if f.len() == 13 {
            node.client_id = optional_long(&f[11])?;
            if let Some(catalog) = optional_text(&f[12])? {
                if catalog.len() > MAX_NDARRAY_CHANNELS_BYTES {
                    return Err("Registry channel description exceeds its byte limit".into());
                }
                node.props_params = Some(Arc::new(BTreeMap::from([(
                    NDARRAY_CHANNELS_PROPERTY.to_owned(),
                    ObservedPropertyValue::Value(PropertyValue::String(catalog)),
                )])));
            }
        }
        graph.nodes.push(node);
    }
    let mut seen = BTreeSet::new();
    for row in fields(ports)? {
        let f = fields(row)?;
        let [port, node, name, direction, ..] = f else {
            return Err("invalid Registry port shape".into());
        };
        if !matches!(f.len(), 4 | 5) {
            return Err("invalid Registry port shape".into());
        }
        let port = id(port)? as u64;
        if !seen.insert(port) {
            return Err("duplicate Registry port".into());
        }
        graph.ports.push(PortSnapshot {
            id: port,
            object_serial: if f.len() == 5 {
                optional_long(&f[4])?
            } else {
                None
            },
            node_id: id(node)? as u64,
            name: text(name)?.into(),
            direction: match text(direction)? {
                "Input" | "Direction::Input" => PortDirection::Input,
                "Output" | "Direction::Output" => PortDirection::Output,
                _ => return Err("invalid port direction".into()),
            },
        });
    }
    seen.clear();
    for row in fields(links)? {
        let f = fields(row)?;
        let [link, on, op, inn, ip, ..] = f else {
            return Err("invalid Registry link shape".into());
        };
        if !matches!(f.len(), 5 | 6) {
            return Err("invalid Registry link shape".into());
        }
        let link = id(link)? as u64;
        if !seen.insert(link) {
            return Err("duplicate Registry link".into());
        }
        graph.links.push(LinkSnapshot {
            id: link,
            object_serial: if f.len() == 6 {
                optional_long(&f[5])?
            } else {
                None
            },
            output_node_id: id(on)? as u64,
            output_port_id: id(op)? as u64,
            input_node_id: id(inn)? as u64,
            input_port_id: id(ip)? as u64,
            state: String::new(),
        });
    }
    Ok(Registry {
        revision: long(revision)?,
        graph,
        revisions,
    })
}

#[derive(Clone, Debug)]
pub(super) struct Parameters {
    pub source: NodeIdentity,
    pub prop_info_revision: u64,
    pub props_revision: u64,
    pub parameter: u32,
    pub records: Vec<(u32, Vec<u8>)>,
}
pub(super) fn parameters(
    value: &Value,
    generation: ConnectionGeneration,
) -> Result<Parameters, String> {
    let [node, serial, info_rev, props_rev, param, records] = fields(value)? else {
        return Err("invalid Parameters shape".into());
    };
    let parameter = id(param)?;
    let max_records = match parameter {
        1 => MAX_PROP_INFO_RECORDS,
        2 => MAX_PROPS_RECORDS,
        _ => return Err("unsupported parameter".into()),
    };
    let rows = fields(records)?;
    if rows.len() > max_records {
        return Err("parameter record limit exceeded".into());
    }
    let mut seen = BTreeSet::new();
    let mut result = Vec::new();
    let mut bytes = 0usize;
    for row in rows {
        let [index, Value::Bytes(pod)] = fields(row)? else {
            return Err("invalid parameter record".into());
        };
        let index = id(index)?;
        if !seen.insert(index) {
            return Err("duplicate parameter record".into());
        }
        bytes = bytes
            .checked_add(pod.len())
            .ok_or("parameter size overflow")?;
        if bytes > MAX_REPLY {
            return Err("parameter byte limit exceeded".into());
        }
        bridge_pod::decode(pod)?;
        result.push((index, pod.clone()));
    }
    Ok(Parameters {
        source: NodeIdentity::with_object_serial(
            generation,
            id(node)? as u64,
            optional_long(serial)?,
        ),
        prop_info_revision: long(info_rev)?,
        props_revision: long(props_rev)?,
        parameter,
        records: result,
    })
}

#[derive(Clone, Debug)]
pub(super) struct Metadata {
    pub metadata_records: Vec<SampleMetadataRecord>,
    pub source: NodeIdentity,
    pub revision: u64,
    pub kind: ObservationKind,
    pub shape: Vec<u32>,
    pub element: u32,
    pub layout: u32,
    pub schema: String,
    pub header: Option<SampleHeader>,
    pub acquisition: Option<SampleAcquisition>,
    pub optical_classification: Option<OpticalClassification>,
    pub trigger_classification: Option<TriggerClassification>,
    pub byte_len: usize,
}
#[cfg(test)]
pub(super) fn metadata(
    bytes: &[u8],
    source: NodeIdentity,
    kind: ObservationKind,
) -> Result<Metadata, String> {
    metadata_for_limit(bytes, source, kind, MAX_SAMPLE)
}
fn sample_timing(value: &Value) -> Result<Option<SampleTiming>, String> {
    if matches!(value, Value::None) {
        return Ok(None);
    }
    let [kind, clock, start, duration] = fields(value)? else {
        return Err("invalid sample timing".into());
    };
    let clock = match id(clock)? {
        0 => SampleClock::Unavailable,
        1 => SampleClock::Monotonic,
        2 => SampleClock::Realtime,
        3 => SampleClock::Tai,
        4 => SampleClock::Model,
        _ => return Err("invalid sample clock".into()),
    };
    let duration_nanoseconds = optional_text(duration)?;
    Ok(Some(match id(kind)? {
        0 => SampleTiming::Exposure {
            clock,
            start_nanoseconds: optional_text(start)?,
            duration_nanoseconds,
        },
        1 => SampleTiming::Reference {
            clock,
            timestamp_nanoseconds: text(start)?.to_owned(),
            duration_nanoseconds,
        },
        _ => return Err("invalid sample timing kind".into()),
    }))
}

pub(super) fn metadata_for_limit(
    bytes: &[u8],
    source: NodeIdentity,
    kind: ObservationKind,
    max_sample: usize,
) -> Result<Metadata, String> {
    if bytes.len() > 64 * 1024 {
        return Err("sample metadata limit exceeded".into());
    }
    let v = bridge_pod::decode(bytes)?;
    let values = fields(&v)?;
    if values.len() != 14 {
        return Err("invalid sample metadata".into());
    }
    let metadata_records = fields(&values[13])?
        .iter()
        .map(|value| {
            let [
                type_id,
                Value::String(name),
                validity,
                decoded,
                Value::Bytes(bytes),
                timing,
            ] = fields(value)?
            else {
                return Err("invalid metadata record inspection".to_owned());
            };
            let validity = match validity {
                Value::None => None,
                Value::Bool(value) => Some(*value),
                _ => return Err("invalid metadata record validity".into()),
            };
            let decoded = fields(decoded)?
                .iter()
                .map(|field| {
                    let [Value::String(name), Value::String(value)] = fields(field)? else {
                        return Err("invalid decoded metadata field".into());
                    };
                    Ok((name.clone(), value.clone()))
                })
                .collect::<Result<Vec<_>, String>>()?;
            Ok(SampleMetadataRecord {
                type_id: id(type_id)?,
                name: name.clone(),
                validity,
                fields: decoded,
                bytes: bytes.clone(),
                timing: sample_timing(timing)?,
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    validate_sample_metadata_records(&metadata_records).map_err(str::to_owned)?;
    let trigger_classification = match values.get(12) {
        None | Some(Value::None) => None,
        Some(Value::Id(0)) => Some(TriggerClassification::Absent),
        Some(Value::Id(1)) => Some(TriggerClassification::Low),
        Some(Value::Id(2)) => Some(TriggerClassification::High),
        Some(Value::Id(3)) => Some(TriggerClassification::Mixed),
        _ => return Err("invalid sample trigger_classification".into()),
    };
    use OpticalClassification as O;
    let optical_classification = match values.get(11) {
        None | Some(Value::None) => None,
        Some(Value::Id(0)) => Some(O::Absent),
        Some(Value::Id(1)) => Some(O::Unfringed),
        Some(Value::Id(2)) => Some(O::Fringed),
        Some(Value::Id(3)) => Some(O::Mixed),
        _ => return Err("invalid sample optical_classification".into()),
    };
    let acquisition = match values.get(10) {
        None | Some(Value::None) => None,
        Some(value) => {
            let [Value::Bytes(domain), generation, sequence] = fields(value)? else {
                return Err("invalid sample acquisition".into());
            };
            let domain: [u8; 16] = domain
                .as_slice()
                .try_into()
                .map_err(|_| "invalid acquisition domain")?;
            if domain.iter().all(|byte| *byte == 0) {
                return Err("invalid acquisition domain".into());
            }
            Some(SampleAcquisition {
                domain,
                generation: long(generation)?,
                sequence: long(sequence)?,
            })
        }
    };
    let [
        node,
        serial,
        revision,
        sample_kind,
        shape,
        element,
        layout,
        schema,
        header,
        Value::Bool(identity_present),
    ] = &values[..10]
    else {
        return Err("invalid sample metadata".into());
    };
    if *identity_present != acquisition.is_some() {
        return Err("sample acquisition presence flag disagrees with its tuple".into());
    }
    if id(node)? as u64 != source.object_id
        || Some(long(serial)?) != source.object_serial
        || id(sample_kind)?
            != match kind {
                ObservationKind::Video => 0,
                ObservationKind::NdArray => 1,
            }
    {
        return Err("sample source or kind mismatch".into());
    }
    let shape = fields(shape)?
        .iter()
        .map(id)
        .collect::<Result<Vec<_>, _>>()?;
    if shape.is_empty() || shape.len() > MAX_NDARRAY_DIMENSIONS || shape.contains(&0) {
        return Err("sample rank/dimensions are unsupported".into());
    }
    let element = id(element)?;
    let layout = id(layout)?;
    let schema = text(schema)?.to_owned();
    if schema.len() > 4096 {
        return Err("sample schema exceeds limit".into());
    }
    let size: usize = match kind {
        ObservationKind::Video => {
            if shape.len() != 2 || layout != 0 || !schema.is_empty() {
                return Err("invalid video metadata".into());
            }
            match element {
                25 => 1,
                27 => 2,
                _ => return Err("unsupported video format".into()),
            }
        }
        ObservationKind::NdArray => {
            if !matches!(layout, 1 | 2) {
                return Err("unsupported ndarray layout".into());
            }
            match element {
                1..=3 => 1,
                4..=5 => 2,
                6..=7 | 18 => 4,
                8..=9 | 19 => 8,
                10..=11 => 16,
                _ => return Err("unsupported ndarray element type".into()),
            }
        }
    };
    let byte_len = shape
        .iter()
        .try_fold(size, |n, d| n.checked_mul(*d as usize))
        .ok_or("sample size overflow")?;
    if byte_len > max_sample {
        return Err("sample byte limit exceeded".into());
    }
    let header = match header {
        Value::None => None,
        _ => {
            let [
                seq,
                flags,
                offset,
                timestamp,
                Value::Bool(discontinuity),
                Value::Bool(corrupted),
            ] = fields(header)?
            else {
                return Err("invalid SPA sample header".into());
            };
            Some(SampleHeader {
                sequence: long(seq)?,
                flags: id(flags)?,
                offset: id(offset)?,
                timestamp_nanoseconds: match timestamp {
                    Value::None => None,
                    Value::Long(x) => Some(*x),
                    _ => return Err("invalid sample timestamp".into()),
                },
                discontinuity: *discontinuity,
                corrupted: *corrupted,
            })
        }
    };
    Ok(Metadata {
        metadata_records,
        source,
        revision: long(revision)?,
        kind,
        shape,
        element,
        layout,
        schema,
        header,
        acquisition,
        optical_classification,
        trigger_classification,
        byte_len,
    })
}
impl Metadata {
    pub fn sample(self, bytes: Vec<u8>) -> Result<SampleSnapshot, String> {
        if bytes.len() != self.byte_len {
            return Err("sample byte size differs from metadata".into());
        }
        if self.kind == ObservationKind::NdArray
            && self.element == 1
            && bytes.iter().any(|b| *b > 1)
        {
            return Err("invalid Bool8 value".into());
        }
        let rows = if self.shape.len() == 1 {
            1
        } else {
            self.shape[self.shape.len() - 2]
        };
        let columns = *self.shape.last().ok_or("empty shape")?;
        let native_rank = self.shape.len() as u32;
        let bytes = Arc::new(SampleBytes::new(bytes));
        Ok(match self.kind {
            ObservationKind::Video => SampleSnapshot::Video(VideoFrameSnapshot {
                metadata_records: self.metadata_records,
                trigger_classification: self.trigger_classification,
                optical_classification: self.optical_classification,
                acquisition: self.acquisition,
                source: self.source,
                sample_revision: self.revision,
                header: self.header,
                width: columns,
                height: rows,
                format: if self.element == 25 {
                    VideoPixelFormat::Gray8
                } else {
                    VideoPixelFormat::Gray16Le
                },
                pixels: bytes,
            }),
            ObservationKind::NdArray => SampleSnapshot::NdArray(NdArrayFrameSnapshot {
                metadata_records: self.metadata_records,
                trigger_classification: self.trigger_classification,
                optical_classification: self.optical_classification,
                acquisition: self.acquisition,
                source: self.source,
                sample_revision: self.revision,
                header: self.header,
                native_shape: self.shape,
                native_rank,
                rows,
                columns,
                element_type: match self.element {
                    1 => NdArrayElementType::Bool8,
                    2 => NdArrayElementType::I8,
                    3 => NdArrayElementType::U8,
                    4 => NdArrayElementType::I16Le,
                    5 => NdArrayElementType::U16Le,
                    6 => NdArrayElementType::I32Le,
                    7 => NdArrayElementType::U32Le,
                    8 => NdArrayElementType::I64Le,
                    9 => NdArrayElementType::U64Le,
                    10 => NdArrayElementType::I128Le,
                    11 => NdArrayElementType::U128Le,
                    18 => NdArrayElementType::F32Le,
                    19 => NdArrayElementType::F64Le,
                    _ => return Err("unsupported ndarray element".into()),
                },
                layout: if self.layout == 1 {
                    NdArrayLayout::RowMajor
                } else {
                    NdArrayLayout::ColumnMajor
                },
                schema: self.schema,
                bytes,
            }),
        })
    }
}
