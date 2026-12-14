use std::{collections::BTreeMap, sync::Arc};

use serde::{Deserialize, Serialize};

use super::{ObservedPropertyValue, SourceControlObservation};

/// Ordered adapter-local generation for one connection attempt.
///
/// This is not an RTC session or deployment generation.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
pub struct ConnectionGeneration(pub u64);

/// Ephemeral identity of one observed PipeWire node object in one connection generation.
///
/// This guards requests and observations against object-ID reuse. It is not a
/// stable RTC, deployment, agent, or sample identity.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
pub struct NodeIdentity {
    pub connection_generation: ConnectionGeneration,
    pub object_id: u64,
    pub object_serial: Option<u64>,
}

impl NodeIdentity {
    pub const fn new(connection_generation: ConnectionGeneration, object_id: u64) -> Self {
        Self {
            connection_generation,
            object_id,
            object_serial: None,
        }
    }

    pub const fn with_object_serial(
        connection_generation: ConnectionGeneration,
        object_id: u64,
        object_serial: Option<u64>,
    ) -> Self {
        Self {
            connection_generation,
            object_id,
            object_serial,
        }
    }
}

/// Status of the adapter transport connection, not RTC lifecycle state.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ConnectionStatus {
    Connecting,
    Connected,
    Disconnected,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum PortDirection {
    Input,
    Output,
}

/// Owned metadata for one PipeWire client in the enclosing connection generation.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ClientInfoSnapshot {
    pub id: u64,
    pub object_serial: Option<u64>,
    /// Owned copy of the published client-info property dictionary.
    pub info_properties: Arc<BTreeMap<String, String>>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct NodeSnapshot {
    pub identity: Option<NodeIdentity>,
    pub client_id: Option<u64>,
    pub name: String,
    pub media_class: String,
    pub device_api: String,
    pub media_name: String,
    pub queue_id: String,
    pub link_group: String,
    pub state: String,
    /// Owned copy of the PipeWire node-info property dictionary.
    ///
    /// These string properties are distinct from advertised SPA `PropInfo`
    /// and observed `Props` controls.
    pub info_properties: Arc<BTreeMap<String, String>>,
    /// Observed named scalar `Props.params`, independent of `PropInfo` and writes.
    /// `None` means unavailable or malformed; unavailable entries retain ambiguous names.
    pub props_params: Option<Arc<BTreeMap<String, ObservedPropertyValue>>>,
    pub has_controls: bool,
}

impl NodeSnapshot {
    pub fn object_id(&self) -> u64 {
        self.identity
            .map_or(u64::MAX, |identity| identity.object_id)
    }

    pub fn is_video_source(&self) -> bool {
        self.media_class == "Video/Source"
    }

    pub fn is_ndarray_source(&self) -> bool {
        ndarray_source_class(&self.media_class)
    }
}

fn ndarray_source_class(media_class: &str) -> bool {
    matches!(media_class, "Data/Source" | "Stream/Output/Application")
}

/// Native-adapter compatibility criteria for resolving a selected source
/// across PipeWire object replacement.
///
/// This is deliberately not an RTC identity. Ambiguous matches remain stale.
#[derive(Clone, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SourceMatchCriteria {
    pub name: String,
    pub media_class: String,
    pub media_name: String,
}

impl SourceMatchCriteria {
    pub(crate) fn is_ndarray_source(&self) -> bool {
        ndarray_source_class(&self.media_class)
    }

    /// Capture the source labels used to resolve a chart binding.
    pub fn from_node(node: &NodeSnapshot) -> Self {
        Self {
            name: node.name.clone(),
            media_class: node.media_class.clone(),
            media_name: node.media_name.clone(),
        }
    }

    /// Compare a live source with the persisted binding, independent of its runtime identity.
    pub fn matches(&self, node: &NodeSnapshot) -> bool {
        node.name == self.name
            && node.media_class == self.media_class
            && node.media_name == self.media_name
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PortSnapshot {
    pub id: u64,
    pub object_serial: Option<u64>,
    pub node_id: u64,
    pub name: String,
    pub direction: PortDirection,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LinkSnapshot {
    pub id: u64,
    pub object_serial: Option<u64>,
    pub output_node_id: u64,
    pub output_port_id: u64,
    pub input_node_id: u64,
    pub input_port_id: u64,
    pub state: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GraphSnapshot {
    pub connection_status: ConnectionStatus,
    pub clients: Vec<ClientInfoSnapshot>,
    pub nodes: Vec<NodeSnapshot>,
    pub ports: Vec<PortSnapshot>,
    pub links: Vec<LinkSnapshot>,
    pub controls: Vec<SourceControlObservation>,
    pub diagnostic: Option<String>,
}

impl Default for GraphSnapshot {
    fn default() -> Self {
        Self {
            connection_status: ConnectionStatus::Connecting,
            clients: Vec::new(),
            nodes: Vec::new(),
            ports: Vec::new(),
            links: Vec::new(),
            controls: Vec::new(),
            diagnostic: None,
        }
    }
}
