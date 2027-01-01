use std::collections::{BTreeMap, BTreeSet};

use super::{
    ClientInfoSnapshot, ConnectionGeneration, ConnectionStatus, LinkSnapshot, NdArrayFrameSnapshot,
    NdArrayObservationGroup, NodeIdentity, NodeSnapshot, ObservationId, ObservationKind,
    ObservationSnapshot, PortSnapshot, PropertyRequestSnapshot, SourceCommandRequestSnapshot,
    SourceControlSnapshot, VideoFrameSnapshot,
};
use crate::operator_view::SourceBinding;

#[derive(Clone, Debug)]
pub struct ClientSnapshot {
    pub profile: Option<std::sync::Arc<crate::profiling::Profile>>,
    pub monitor: std::sync::Arc<crate::profiling::Monitor>,
    pub latency_windows: crate::profiling::LatencyWindows,
    pub connection_generation: Option<ConnectionGeneration>,
    pub revision: u64,
    pub graph_revision: u64,
    pub connection_status: ConnectionStatus,
    pub clients: Vec<ClientInfoSnapshot>,
    pub nodes: Vec<NodeSnapshot>,
    pub ports: Vec<PortSnapshot>,
    pub links: Vec<LinkSnapshot>,
    pub controls: BTreeMap<NodeIdentity, SourceControlSnapshot>,
    pub observations: Vec<ObservationSnapshot>,
    pub source_command_requests: BTreeMap<NodeIdentity, SourceCommandRequestSnapshot>,
    pub retired_requests: Vec<PropertyRequestSnapshot>,
    pub retired_source_commands: Vec<SourceCommandRequestSnapshot>,
    pub diagnostic: Option<String>,
    pub(crate) video_frames: BTreeMap<NodeIdentity, VideoFrameSnapshot>,
    pub(crate) ndarray_pair_frames: BTreeMap<
        (
            NodeIdentity,
            Option<crate::operator_view::OpticalClassification>,
            Option<crate::operator_view::TriggerState>,
        ),
        NdArrayFrameSnapshot,
    >,
    pub(crate) ndarray_optical_frames:
        BTreeMap<(NodeIdentity, crate::operator_view::OpticalClassification), NdArrayFrameSnapshot>,
    pub(crate) ndarray_trigger_frames:
        BTreeMap<(NodeIdentity, crate::operator_view::TriggerState), NdArrayFrameSnapshot>,
    pub(crate) history: BTreeMap<NodeIdentity, std::sync::Arc<super::ObservationHistory>>,
    pub(crate) ndarray_frames: BTreeMap<NodeIdentity, NdArrayFrameSnapshot>,
    pub(crate) ndarray_observation_groups: BTreeMap<String, NdArrayObservationGroup>,
    pub(crate) ndarray_observation_group_views: BTreeSet<String>,
}

impl Default for ClientSnapshot {
    fn default() -> Self {
        Self {
            profile: None,
            monitor: Default::default(),
            latency_windows: Default::default(),
            connection_generation: None,
            revision: 0,
            graph_revision: 0,
            connection_status: ConnectionStatus::Disconnected,
            clients: Vec::new(),
            nodes: Vec::new(),
            ports: Vec::new(),
            links: Vec::new(),
            controls: BTreeMap::new(),
            observations: Vec::new(),
            source_command_requests: BTreeMap::new(),
            retired_requests: Vec::new(),
            retired_source_commands: Vec::new(),
            diagnostic: None,
            video_frames: BTreeMap::new(),
            history: BTreeMap::new(),
            ndarray_frames: BTreeMap::new(),
            ndarray_pair_frames: BTreeMap::new(),
            ndarray_optical_frames: BTreeMap::new(),
            ndarray_trigger_frames: BTreeMap::new(),
            ndarray_observation_groups: BTreeMap::new(),
            ndarray_observation_group_views: BTreeSet::new(),
        }
    }
}

impl ClientSnapshot {
    pub fn resolve_video_source(&self, binding: &SourceBinding) -> Option<&NodeSnapshot> {
        unique_node(self.nodes.iter().filter(|node| {
            node.is_video_source()
                && node.name == binding.node_name
                && node.media_name == binding.media_name
        }))
    }

    pub fn resolve_ndarray_source(&self, binding: &SourceBinding) -> Option<&NodeSnapshot> {
        unique_node(self.nodes.iter().filter(|node| {
            node.is_ndarray_source()
                && node.name == binding.node_name
                && node.media_name == binding.media_name
        }))
    }

    /// Raw ADC codes are inclusive from zero. A queue's output is a different
    /// node, so only inherit metadata across one unambiguous queue input link.
    pub fn detector_max_adu(&self, source: NodeIdentity) -> Option<std::num::NonZeroU16> {
        const MAX_ADU: &str = "pipewireao.detector.max-adu";
        if self.connection_status != ConnectionStatus::Connected
            || self.connection_generation != Some(source.connection_generation)
        {
            return None;
        }
        let node = unique_node(
            self.nodes
                .iter()
                .filter(|node| node.identity == Some(source)),
        )?;
        let producer = if node.device_api == "pipewireao.queue" {
            node.client_id?;
            let inputs = transport_input_nodes(self.nodes.iter(), node);
            if inputs.len() != 1 {
                return None;
            }
            let mut links = self
                .links
                .iter()
                .filter(|link| inputs.contains(&link.input_node_id));
            let link = links.next()?;
            if links.next().is_some() || link.state == "unlinked" || link.state.starts_with("error")
            {
                return None;
            }
            unique_node(self.nodes.iter().filter(|candidate| {
                candidate.identity.is_some_and(|id| {
                    id.object_id == link.output_node_id
                        && id.connection_generation == source.connection_generation
                })
            }))?
        } else {
            node
        };
        let value = producer.info_properties.get(MAX_ADU)?;
        value
            .bytes()
            .all(|b| b.is_ascii_digit())
            .then(|| value.parse().ok())
            .flatten()
    }

    pub fn control_source_for(&self, video_source: NodeIdentity) -> Option<&NodeSnapshot> {
        let video = self
            .nodes
            .iter()
            .find(|node| node.identity == Some(video_source))?;
        if video.has_controls {
            return Some(video);
        }
        let queue_inputs = transport_input_nodes(self.nodes.iter(), video);
        let mut controls = self.links.iter().filter_map(|link| {
            queue_inputs.contains(&link.input_node_id).then(|| {
                self.nodes
                    .iter()
                    .find(|node| node.object_id() == link.output_node_id && node.has_controls)
            })?
        });
        let first = controls.next()?;
        controls.next().is_none().then_some(first)
    }

    pub fn controls_for(&self, source: NodeIdentity) -> Option<&SourceControlSnapshot> {
        self.controls.get(&source)
    }

    /// Keep advertised keys intact for RTC writes. Display groups can span stages.
    pub fn graph_controls_for(
        &self,
        source: NodeIdentity,
        stage: Option<&str>,
    ) -> Option<std::borrow::Cow<'_, SourceControlSnapshot>> {
        use std::borrow::Cow;
        let controls = self.controls_for(source)?;
        let Some(stage) = stage else {
            return Some(Cow::Borrowed(controls));
        };
        let properties = controls
            .properties
            .iter()
            .filter(|property| {
                property
                    .info
                    .name
                    .split_once(':')
                    .is_some_and(|(owner, _)| owner == stage)
            })
            .cloned()
            .collect();
        Some(Cow::Owned(SourceControlSnapshot {
            properties,
            diagnostic: controls.diagnostic.clone(),
            ..*controls
        }))
    }

    pub fn video_frame(&self, source: NodeIdentity) -> Option<&VideoFrameSnapshot> {
        self.video_frames.get(&source)
    }

    /// Select the latest owned exposure of an explicitly requested electrical state.
    pub fn ndarray_frame_for(
        &self,
        source: NodeIdentity,
        trigger_state: Option<crate::operator_view::TriggerState>,
    ) -> Option<&NdArrayFrameSnapshot> {
        match trigger_state {
            None => self.ndarray_frame(source),
            Some(state) => self.ndarray_trigger_frames.get(&(source, state)),
        }
    }

    /// Require the selected optical fact and any independent electrical selector.
    pub fn ndarray_frame_for_binding(
        &self,
        source: NodeIdentity,
        binding: &SourceBinding,
    ) -> Option<&NdArrayFrameSnapshot> {
        self.ndarray_frame_selected(source, super::NdArraySelection::from_binding(binding))
    }

    pub fn ndarray_frame_selected(
        &self,
        source: NodeIdentity,
        selection: super::NdArraySelection,
    ) -> Option<&NdArrayFrameSnapshot> {
        if selection.mask_bit() == 0 {
            return None;
        }
        match (selection.optical_classification, selection.trigger_state) {
            (None, None) => self.ndarray_frame(source),
            (None, Some(trigger)) => self.ndarray_trigger_frames.get(&(source, trigger)),
            (Some(optical), None) => self.ndarray_optical_frames.get(&(source, optical)),
            (Some(optical), Some(trigger)) => {
                self.ndarray_pair_frames
                    .get(&(source, Some(optical), Some(trigger)))
            }
        }
    }

    pub fn ndarray_frame(&self, source: NodeIdentity) -> Option<&NdArrayFrameSnapshot> {
        self.ndarray_frames.get(&source)
    }

    /// Latest complete tuple for this view; independent individual samples cannot replace it.
    pub fn ndarray_observation_group(&self, view_id: &str) -> Option<&NdArrayObservationGroup> {
        self.ndarray_observation_groups.get(view_id)
    }

    /// Whether this view awaits or consumes explicit groups in the current connection.
    pub fn uses_ndarray_observation_group(&self, view_id: &str) -> bool {
        self.ndarray_observation_group_views.contains(view_id)
    }

    pub fn observation(
        &self,
        observation: &ObservationId,
        kind: ObservationKind,
    ) -> Option<&ObservationSnapshot> {
        self.observations
            .iter()
            .find(|current| &current.id == observation && current.kind == kind)
    }
}

fn unique_node<'a>(mut nodes: impl Iterator<Item = &'a NodeSnapshot>) -> Option<&'a NodeSnapshot> {
    let node = nodes.next()?;
    nodes.next().is_none().then_some(node)
}

fn transport_input_nodes<'a>(
    nodes: impl Iterator<Item = &'a NodeSnapshot>,
    output: &NodeSnapshot,
) -> BTreeSet<u64> {
    if output.queue_id.is_empty() {
        return BTreeSet::new();
    }
    nodes
        .filter(|node| {
            node.queue_id == output.queue_id
                && node.client_id == output.client_id
                && node.media_class.ends_with("/Sink")
        })
        .map(NodeSnapshot::object_id)
        .collect()
}
