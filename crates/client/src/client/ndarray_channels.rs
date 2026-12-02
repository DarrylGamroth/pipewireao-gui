//! Source-owned scalar channels and image planes bound to current graph identities.

use std::collections::BTreeSet;

use serde::{Deserialize, Deserializer};

use super::{
    ClientSnapshot, ConnectionStatus, LinkSnapshot, NdArrayElementType, NdArrayFrameSnapshot,
    NdArrayLayout, NodeIdentity, NodeSnapshot, ObservedPropertyValue, PortDirection, PortSnapshot,
    PropertyValue,
};

/// Immutable native Props or Node information String containing source channels.
pub const NDARRAY_CHANNELS_PROPERTY: &str = "pipewireao.ndarray.channels";
/// Maximum UTF-8 size of one source channel catalog.
pub const MAX_NDARRAY_CHANNELS_BYTES: usize = 16_384;
const MAX_ENTRIES: usize = 64;
const MAX_TEXT_BYTES: usize = 255;
const MAX_QUEUE_HOPS: usize = 16;

/// A source-declared scalar channel or image plane; no meaning is inferred from the schema.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ChannelDescription {
    /// Stable source-owned channel identifier.
    pub name: String,
    /// Zero-based scalar position, or leading-axis plane position, independent of storage order.
    pub index: usize,
    /// Source-owned display title.
    pub title: String,
    /// Declared source units; `None` means unknown.
    #[serde(deserialize_with = "required_units")]
    pub units: Option<String>,
}

fn required_units<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    Option::<String>::deserialize(deserializer)
}

/// Validated descriptions and the exact graph/catalog binding that admitted them.
///
/// Equality includes identities, topology, representation and catalog bytes, so
/// consumers can invalidate resolved selections and history after replacement.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NdArrayChannels {
    /// Scalar descriptions published by the original producer.
    pub channels: Vec<ChannelDescription>,
    source: NodeIdentity,
    /// Original source Node identity, including its object serial.
    pub producer: NodeIdentity,
    /// Exact producer output Port identity and source-owned name.
    pub output: PortSnapshot,
    queues: Vec<QueueBinding>,
    catalog: String,
}

/// Source-declared image planes of a rank-three ndarray. The private binding
/// retains exact source, Port, queue route, format and catalog identity.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NdArrayPlanes {
    /// Named positions on the leading native axis, independent of storage order.
    pub planes: Vec<ChannelDescription>,
    binding: NdArrayChannels,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct QueueBinding {
    output_node: NodeIdentity,
    output_port: PortSnapshot,
    input_node: NodeIdentity,
    input_port: PortSnapshot,
    client_id: u64,
    queue_id: String,
    link: LinkSnapshot,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Catalog {
    version: u32,
    outputs: Vec<Output>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Output {
    port: String,
    schema: String,
    element_type: u32,
    layout: u32,
    shape: Vec<u32>,
    #[serde(default, deserialize_with = "present_descriptions")]
    channels: Option<Vec<ChannelDescription>>,
    #[serde(default, deserialize_with = "present_descriptions")]
    planes: Option<Vec<ChannelDescription>>,
}

fn present_descriptions<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Vec<ChannelDescription>>, D::Error> {
    Vec::<ChannelDescription>::deserialize(deserializer).map(Some)
}

impl ClientSnapshot {
    /// Resolve an optional source catalog against a current owned ndarray frame.
    ///
    /// Existing queues are traced through exact current links to their original
    /// producer. Missing catalogs return `None`; published invalid declarations,
    /// stale identities and ambiguous graph mappings return an error.
    pub fn ndarray_channels(
        &self,
        source: NodeIdentity,
    ) -> Result<Option<NdArrayChannels>, String> {
        Ok(self
            .ndarray_catalog_output(source)?
            .and_then(|(binding, planes)| planes.is_empty().then_some(binding)))
    }

    /// Resolve named leading-axis image planes against the exact current source.
    pub fn ndarray_planes(&self, source: NodeIdentity) -> Result<Option<NdArrayPlanes>, String> {
        Ok(self
            .ndarray_catalog_output(source)?
            .and_then(|(binding, planes)| {
                (!planes.is_empty()).then_some(NdArrayPlanes { planes, binding })
            }))
    }

    fn ndarray_catalog_output(
        &self,
        source: NodeIdentity,
    ) -> Result<Option<(NdArrayChannels, Vec<ChannelDescription>)>, String> {
        if self.connection_status != ConnectionStatus::Connected
            || self.connection_generation != Some(source.connection_generation)
        {
            return Err("channel source connection is not current".into());
        }
        let frame = self
            .ndarray_frame(source)
            .filter(|frame| frame.source == source)
            .ok_or("channel source has no current owned ndarray frame")?;
        let mut producer = self.channel_node(source.object_id)?;
        if producer.identity != Some(source) {
            return Err("channel source identity was replaced".into());
        }
        let mut output = None;
        let mut queues = Vec::new();
        let mut visited = BTreeSet::new();
        while producer.device_api == "pipewireao.queue" {
            let identity = self.channel_identity(producer)?;
            if queues.len() == MAX_QUEUE_HOPS || !visited.insert(identity) {
                return Err("channel queue traversal is cyclic or exceeds its bound".into());
            }
            let client_id = producer
                .client_id
                .ok_or("queue client identity is unavailable")?;
            if producer.queue_id.is_empty() || !producer.is_ndarray_source() {
                return Err("channel queue output identity is unavailable".into());
            }
            // Both endpoints must belong to the same queue module client.
            let paired_output = unique(
                self.nodes.iter().filter(|node| {
                    node.device_api == "pipewireao.queue"
                        && node.is_ndarray_source()
                        && node.queue_id == producer.queue_id
                        && node.client_id == Some(client_id)
                }),
                "queue output",
            )?;
            if paired_output.identity != Some(identity) {
                return Err("queue output identity is ambiguous".into());
            }
            let output_port = match output.take() {
                Some(port) => port,
                None => self.channel_output_port(identity.object_id)?,
            };
            let input = unique(
                self.nodes.iter().filter(|node| {
                    node.media_class == "Data/Sink"
                        && node.queue_id == producer.queue_id
                        && node.client_id == Some(client_id)
                }),
                "queue input",
            )?;
            let input_identity = self.channel_identity(input)?;
            let input_port = unique(
                self.ports.iter().filter(|port| {
                    port.node_id == input_identity.object_id
                        && port.direction == PortDirection::Input
                }),
                "queue input port",
            )?;
            self.channel_port(
                input_port.id,
                input_identity.object_id,
                PortDirection::Input,
            )?;
            // Any second incoming link makes the producer association ambiguous.
            let link = unique(
                self.links
                    .iter()
                    .filter(|link| link.input_node_id == input_identity.object_id),
                "queue upstream link",
            )?;
            if link.input_port_id != input_port.id
                || link.object_serial.is_none()
                || self
                    .links
                    .iter()
                    .filter(|candidate| candidate.id == link.id)
                    .count()
                    != 1
            {
                return Err("queue upstream link identity is unavailable".into());
            }
            queues.push(QueueBinding {
                output_node: identity,
                output_port,
                input_node: input_identity,
                input_port: input_port.clone(),
                client_id,
                queue_id: producer.queue_id.clone(),
                link: link.clone(),
            });
            producer = self.channel_node(link.output_node_id)?;
            output = Some(
                self.channel_port(
                    link.output_port_id,
                    link.output_node_id,
                    PortDirection::Output,
                )?
                .clone(),
            );
        }
        let producer_identity = self.channel_identity(producer)?;
        let property = producer
            .props_params
            .as_ref()
            .and_then(|params| params.get(NDARRAY_CHANNELS_PROPERTY));
        let info = producer.info_properties.get(NDARRAY_CHANNELS_PROPERTY);
        let catalog_text = match (property, info) {
            (Some(ObservedPropertyValue::Value(PropertyValue::String(value))), info) => {
                if info.is_some_and(|info| info != value) {
                    return Err(
                        "source channel descriptions disagree between Props and Node information"
                            .into(),
                    );
                }
                value.as_str()
            }
            (Some(_), _) => return Err("source channel catalog is not an available String".into()),
            (None, Some(value)) => value.as_str(),
            (None, None) => return Ok(None),
        };
        let catalog = parse_catalog(catalog_text)?;
        let (entry, output) = if let Some(output) = output {
            let entry = unique(
                catalog
                    .outputs
                    .iter()
                    .filter(|entry| entry.port == output.name),
                "producer catalog output",
            )?;
            (entry, output)
        } else {
            // A source-only frame cannot disambiguate equal-format producer Ports.
            let mut matches = Vec::new();
            for entry in &catalog.outputs {
                if entry.matches(frame) {
                    for port in self.ports.iter().filter(|port| {
                        port.node_id == producer_identity.object_id
                            && port.direction == PortDirection::Output
                            && port.name == entry.port
                    }) {
                        matches.push((entry, port));
                    }
                }
            }
            let (entry, port) = unique(matches.into_iter(), "observed producer output")?;
            let port =
                self.channel_port(port.id, producer_identity.object_id, PortDirection::Output)?;
            (entry, port.clone())
        };
        unique(
            self.ports.iter().filter(|port| {
                port.node_id == producer_identity.object_id
                    && port.direction == PortDirection::Output
                    && port.name == output.name
            }),
            "producer output name",
        )?;
        if !entry.matches(frame) {
            return Err("source channel catalog does not match the observed ndarray format".into());
        }
        Ok(Some((
            NdArrayChannels {
                channels: entry.channels.clone().unwrap_or_default(),
                source,
                producer: producer_identity,
                output,
                queues,
                catalog: catalog_text.to_owned(),
            },
            entry.planes.clone().unwrap_or_default(),
        )))
    }

    fn channel_node(&self, object_id: u64) -> Result<&NodeSnapshot, String> {
        let node = unique(
            self.nodes
                .iter()
                .filter(|node| node.object_id() == object_id),
            "channel node",
        )?;
        self.channel_identity(node)?;
        Ok(node)
    }

    fn channel_identity(&self, node: &NodeSnapshot) -> Result<NodeIdentity, String> {
        node.identity
            .filter(|identity| {
                identity.object_serial.is_some()
                    && self.connection_generation == Some(identity.connection_generation)
            })
            .ok_or_else(|| "channel node identity is not current".into())
    }

    fn channel_output_port(&self, node_id: u64) -> Result<PortSnapshot, String> {
        let port = unique(
            self.ports
                .iter()
                .filter(|port| port.node_id == node_id && port.direction == PortDirection::Output),
            "queue output port",
        )?;
        self.channel_port(port.id, node_id, PortDirection::Output)
            .cloned()
    }

    fn channel_port(
        &self,
        id: u64,
        node_id: u64,
        direction: PortDirection,
    ) -> Result<&PortSnapshot, String> {
        let port = unique(
            self.ports.iter().filter(|port| port.id == id),
            "channel port identity",
        )?;
        if port.node_id != node_id || port.direction != direction || port.object_serial.is_none() {
            return Err("channel port identity is not current".into());
        }
        Ok(port)
    }
}

impl Output {
    fn matches(&self, frame: &NdArrayFrameSnapshot) -> bool {
        let display_shape = match frame.native_shape.as_slice() {
            [columns] => Some((1, *columns)),
            [.., rows, columns] => Some((*rows, *columns)),
            [] => None,
        };
        frame.native_shape == self.shape
            && frame.native_rank as usize == frame.native_shape.len()
            && display_shape == Some((frame.rows, frame.columns))
            && self.schema == frame.schema
            && native_element_id(frame.element_type) == Some(self.element_type)
            && match frame.layout {
                NdArrayLayout::RowMajor => self.layout == 1,
                NdArrayLayout::ColumnMajor => self.layout == 2,
                NdArrayLayout::Unsupported(_) => false,
            }
    }
}

fn parse_catalog(text: &str) -> Result<Catalog, String> {
    if text.len() > MAX_NDARRAY_CHANNELS_BYTES {
        return Err("source channel catalog exceeds its byte limit".into());
    }
    let catalog: Catalog = serde_json::from_str(text)
        .map_err(|error| format!("invalid source channel catalog: {error}"))?;
    if !matches!(catalog.version, 1 | 2)
        || catalog.outputs.is_empty()
        || catalog.outputs.len() > MAX_ENTRIES
    {
        return Err("unsupported source channel catalog version or output count".into());
    }
    let mut ports = BTreeSet::new();
    for output in &catalog.outputs {
        if !valid_text(&output.port)
            || !valid_text(&output.schema)
            || !ports.insert(&output.port)
            || !(1..=3).contains(&output.shape.len())
            || output.shape.contains(&0)
            || !matches!(output.element_type, 1..=11 | 18 | 19)
            || !matches!(output.layout, 1 | 2)
        {
            return Err("invalid or unsupported source channel output declaration".into());
        }
        let (descriptions, bound) = match (&output.channels, &output.planes) {
            (Some(channels), None) if output.shape.len() <= 2 => {
                let count = output
                    .shape
                    .iter()
                    .try_fold(1usize, |count, &extent| count.checked_mul(extent as usize))
                    .ok_or("source channel shape overflows")?;
                (channels, count)
            }
            (None, Some(planes)) if catalog.version == 2 && output.shape.len() == 3 => {
                (planes, output.shape[0] as usize)
            }
            _ => return Err("source output must declare scalar channels or image planes".into()),
        };
        if descriptions.is_empty() || descriptions.len() > MAX_ENTRIES {
            return Err("invalid source description count".into());
        }
        // Reject unrepresentable full payload extents before format admission.
        output
            .shape
            .iter()
            .try_fold(1usize, |count, &extent| count.checked_mul(extent as usize))
            .ok_or("source description shape overflows")?;
        let mut names = BTreeSet::new();
        let mut indices = BTreeSet::new();
        for channel in descriptions {
            if !valid_text(&channel.name)
                || !channel.name.as_bytes()[0].is_ascii_lowercase()
                || !channel
                    .name
                    .bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
                || !valid_text(&channel.title)
                || channel
                    .units
                    .as_ref()
                    .is_some_and(|units| !valid_text(units))
                || channel.index >= bound
                || !names.insert(&channel.name)
                || !indices.insert(channel.index)
            {
                return Err("invalid or duplicate source channel description".into());
            }
        }
    }
    Ok(catalog)
}

fn valid_text(value: &str) -> bool {
    !value.is_empty() && value.len() <= MAX_TEXT_BYTES && !value.chars().any(char::is_control)
}

// PipeWireAO spa/param/format.h enum spa_element_type ABI. Keep this
// target-neutral projection independent of native-only SPA dependencies.
fn native_element_id(element: NdArrayElementType) -> Option<u32> {
    Some(match element {
        NdArrayElementType::Bool8 => 1,
        NdArrayElementType::I8 => 2,
        NdArrayElementType::U8 => 3,
        NdArrayElementType::I16Le => 4,
        NdArrayElementType::U16Le => 5,
        NdArrayElementType::I32Le => 6,
        NdArrayElementType::U32Le => 7,
        NdArrayElementType::I64Le => 8,
        NdArrayElementType::U64Le => 9,
        NdArrayElementType::I128Le => 10,
        NdArrayElementType::U128Le => 11,
        NdArrayElementType::F32Le => 18,
        NdArrayElementType::F64Le => 19,
        NdArrayElementType::Unsupported(_) => return None,
    })
}

fn unique<T>(mut matches: impl Iterator<Item = T>, kind: &str) -> Result<T, String> {
    let first = matches.next().ok_or_else(|| format!("missing {kind}"))?;
    if matches.next().is_some() {
        return Err(format!("ambiguous {kind}"));
    }
    Ok(first)
}

#[cfg(test)]
#[path = "ndarray_channels/tests.rs"]
mod tests;
