use std::collections::{BTreeMap, BTreeSet, VecDeque};

use super::*;

mod observation;
mod observation_group;

const RETIRED_REQUEST_CAPACITY: usize = 32;
const RETAINED_DRAFT_CAPACITY: usize = 128;

type RetainedDraftKey = (SourceMatchCriteria, PropertyKey);

#[derive(Default)]
struct RetainedDrafts {
    values: BTreeMap<RetainedDraftKey, PropertyDraft>,
    insertion_order: VecDeque<RetainedDraftKey>,
}

impl RetainedDrafts {
    fn insert(&mut self, key: RetainedDraftKey, draft: PropertyDraft) {
        if let Some(position) = self
            .insertion_order
            .iter()
            .position(|existing| existing == &key)
        {
            self.insertion_order.remove(position);
        }
        self.values.insert(key.clone(), draft);
        self.insertion_order.push_back(key);
        while self.values.len() > RETAINED_DRAFT_CAPACITY {
            let oldest = self
                .insertion_order
                .pop_front()
                .expect("each retained property draft has one insertion-order entry");
            self.values.remove(&oldest);
        }
    }

    fn remove(&mut self, key: &RetainedDraftKey) -> Option<PropertyDraft> {
        let draft = self.values.remove(key)?;
        if let Some(position) = self
            .insertion_order
            .iter()
            .position(|existing| existing == key)
        {
            self.insertion_order.remove(position);
        }
        Some(draft)
    }
}

#[derive(Clone, Debug)]
struct DesiredObservation {
    id: ObservationId,
    kind: ObservationKind,
    source: NodeIdentity,
    match_criteria: SourceMatchCriteria,
    submitted: Option<NodeIdentity>,
    state: ObservationState,
    port: Option<PortObservation>,
    selection: NdArraySelection,
}

#[derive(Clone, Debug)]
enum RequestOwner {
    Property {
        source: NodeIdentity,
        key: PropertyKey,
        momentary: bool,
    },
    Command {
        source: NodeIdentity,
    },
}

/// Authoritative target-neutral model of the GUI client's observations and requests.
///
/// It owns the current [`ClientSnapshot`] plus the desired observations,
/// property drafts, and in-flight requests needed for reconciliation. Adapter
/// events and panel intents update the model through deterministic transitions.
/// The model emits adapter requests but owns no PipeWire object, listener,
/// stream, POD, file descriptor, or buffer lease.
#[derive(Default)]
pub struct ClientModel {
    snapshot: ClientSnapshot,
    desired: BTreeMap<(ObservationKind, ObservationId), DesiredObservation>,
    pending_observation_stops: BTreeSet<(ObservationKind, ObservationId)>,
    request_owners: BTreeMap<LocalRequestId, RequestOwner>,
    // A bridge receipt can precede the corresponding local Props readback.
    // Track only keys we wrote, since sparse updates advance the source revision too.
    pending_readbacks: BTreeMap<NodeIdentity, BTreeSet<PropertyKey>>,
    retained_drafts: RetainedDrafts,
    next_request: u64,
    sample_revisions: BTreeMap<(ObservationKind, NodeIdentity), u64>,
    ndarray_raw_epochs: BTreeMap<NodeIdentity, Option<SampleAcquisition>>,
}

#[cfg(test)]
mod tests;

impl ClientModel {
    pub fn snapshot(&self) -> &ClientSnapshot {
        &self.snapshot
    }

    /// Retries observation requests that a bounded adapter could not accept.
    ///
    /// The application calls this once per adapter poll. A successful
    /// submission is then acknowledged through [`Self::adapter_submission_succeeded`],
    /// so established requests are not resubmitted on every poll.
    pub fn reconcile_observations(&mut self) -> Vec<AdapterRequest> {
        let mut requests = if self.snapshot.connection_status == ConnectionStatus::Connected {
            self.pending_observation_stops
                .iter()
                .map(|(kind, observation)| AdapterRequest::StopObservation {
                    observation: observation.clone(),
                    kind: *kind,
                })
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        requests.extend(self.collect_desired_observation_requests());
        if !requests.is_empty() {
            self.bump_revision();
        }
        self.refresh_observation_snapshots();
        requests
    }

    pub fn reduce_event(&mut self, event: AdapterEvent) -> Vec<AdapterRequest> {
        let requests = match event {
            AdapterEvent::Profile {
                generation,
                mut data,
            } => {
                if self.snapshot.connection_generation == Some(generation)
                    && self
                        .snapshot
                        .profile
                        .as_ref()
                        .is_some_and(|p| p.mode == data.mode)
                {
                    for row in &mut std::sync::Arc::make_mut(&mut data).rows {
                        if matches!(
                            row.role,
                            crate::profiling::Role::Driver
                                | crate::profiling::Role::Follower
                                | crate::profiling::Role::Async
                        ) && let Some(id) = row.node_id
                            && let Some(node) = self
                                .snapshot
                                .nodes
                                .iter()
                                .find(|node| node.object_id() == u64::from(id))
                            && let Some(label) = node.info_properties.get("node.description")
                            && !label.trim().is_empty()
                            && !label.chars().any(char::is_control)
                        {
                            row.display_name = Some(label.clone());
                        }
                    }
                    std::sync::Arc::make_mut(&mut self.snapshot.monitor)
                        .update(&data, &self.snapshot.nodes);
                    self.snapshot.latency_windows =
                        crate::profiling::LatencyWindows::from_profile(&data);
                    self.snapshot.profile = Some(data);
                    self.bump_revision();
                }
                Vec::new()
            }
            AdapterEvent::Graph {
                generation,
                revision,
                snapshot,
            } => self.reduce_graph(generation, revision, snapshot),
            AdapterEvent::Sample { generation, sample } => {
                self.reduce_sample(generation, sample, None);
                Vec::new()
            }
            AdapterEvent::SelectedSample {
                generation,
                selection,
                frame,
            } => {
                self.reduce_sample(generation, SampleSnapshot::NdArray(frame), Some(selection));
                Vec::new()
            }
            AdapterEvent::NdArrayObservationGroup {
                generation,
                view_id,
                frames,
            } => {
                self.reduce_ndarray_observation_group(generation, view_id, frames);
                Vec::new()
            }
            AdapterEvent::NdArrayObservationGroupInvalidated {
                generation,
                view_id,
            } => {
                self.invalidate_ndarray_observation_group(generation, view_id);
                Vec::new()
            }
            AdapterEvent::ObservationSelectionInvalidated {
                generation,
                source,
                kind,
                selection,
                diagnostic,
            } => {
                self.reduce_observation_selection_invalidation(
                    generation, source, kind, selection, diagnostic,
                );
                Vec::new()
            }
            AdapterEvent::ObservationInvalidated {
                generation,
                source,
                kind,
                diagnostic,
            } => {
                self.reduce_observation_invalidation(generation, source, kind, diagnostic);
                Vec::new()
            }
            AdapterEvent::RequestStage {
                generation,
                request,
                stage,
            } => self.reduce_request_stage(generation, request, stage),
            AdapterEvent::EngineeringAccessRevoked { generation } => {
                if self.snapshot.connection_generation == Some(generation) {
                    for control in self.snapshot.controls.values_mut() {
                        for property in &mut control.properties {
                            if let Some(draft) = &mut property.draft {
                                draft.submission_state = DraftSubmissionState::NeedsValidation;
                            }
                        }
                    }
                    self.bump_revision();
                }
                Vec::new()
            }
            AdapterEvent::PropertyRequestsIndeterminate {
                generation,
                source,
                reason,
            } => self.reduce_property_requests_indeterminate(generation, source, reason),
            AdapterEvent::Disconnected {
                generation,
                diagnostic,
            } => {
                self.reduce_disconnected(generation, diagnostic);
                Vec::new()
            }
        };
        self.refresh_observation_snapshots();
        requests
    }

    pub fn reduce_intent(&mut self, intent: ClientIntent) -> Vec<AdapterRequest> {
        let requests = match intent {
            ClientIntent::Profile(mode) => {
                self.snapshot.latency_windows = Default::default();
                if mode.is_none() {
                    self.snapshot.monitor = Default::default();
                } else {
                    std::sync::Arc::make_mut(&mut self.snapshot.monitor).reset_detail();
                }
                self.snapshot.profile = mode.map(|mode| {
                    crate::profiling::Profile {
                        mode,
                        ..Default::default()
                    }
                    .into()
                });
                self.bump_revision();
                vec![AdapterRequest::Profile(mode)]
            }
            ClientIntent::RequestSelectedObservation {
                observation,
                source,
                selection,
                port,
            } => {
                if selection.validate().is_err() {
                    self.snapshot.diagnostic =
                        Some("invalid ndarray classification selector".into());
                    Vec::new()
                } else if port
                    .as_ref()
                    .is_some_and(|port| port.source != source || !port.is_current(&self.snapshot))
                {
                    self.snapshot.diagnostic =
                        Some("selected port observation is stale or unavailable".into());
                    Vec::new()
                } else {
                    self.reduce_observation_request(
                        observation,
                        ObservationKind::NdArray,
                        source,
                        port.map(|port| *port),
                        selection,
                    )
                }
            }
            ClientIntent::RequestPortObservation { observation, port } => {
                if !port.is_current(&self.snapshot) {
                    self.snapshot.diagnostic =
                        Some("selected port observation is stale or unavailable".into());
                    Vec::new()
                } else {
                    self.reduce_observation_request(
                        observation,
                        ObservationKind::NdArray,
                        port.source,
                        Some(*port),
                        NdArraySelection::default(),
                    )
                }
            }
            ClientIntent::RequestObservation {
                observation,
                kind,
                source,
            } => self.reduce_observation_request(
                observation,
                kind,
                source,
                None,
                NdArraySelection::default(),
            ),
            ClientIntent::StopObservation { observation, kind } => {
                self.reduce_observation_stop(observation, kind)
            }
            ClientIntent::UpdatePropertyDraft {
                source,
                prop_info_revision,
                base_props_revision,
                key,
                value,
            } => self.reduce_property_draft(
                source,
                prop_info_revision,
                base_props_revision,
                key,
                value,
            ),
            ClientIntent::InvokeSourceCommand { source, command } => {
                self.reduce_source_command(source, command)
            }
            ClientIntent::ClearObservations => self.clear_observations(|_| true),
        };
        self.refresh_observation_snapshots();
        requests
    }

    pub fn adapter_submission_failed(
        &mut self,
        request: &AdapterRequest,
        reason: impl Into<String>,
    ) -> Vec<AdapterRequest> {
        let reason = reason.into();
        match request {
            AdapterRequest::Profile(_) => {
                self.snapshot.monitor = Default::default();
                self.snapshot.profile = None;
                self.snapshot.latency_windows = Default::default();
                self.snapshot.diagnostic = Some(reason);
                self.bump_revision();
                return Vec::new();
            }
            AdapterRequest::RequestSelectedObservation { observation, .. }
            | AdapterRequest::RequestPortObservation { observation, .. } => {
                if let Some(desired) = self
                    .desired
                    .get_mut(&(ObservationKind::NdArray, observation.clone()))
                {
                    desired.submitted = None;
                    desired.state = ObservationState::Stale;
                }
                self.snapshot.diagnostic = Some(reason);
                self.bump_revision();
                self.refresh_observation_snapshots();
                return Vec::new();
            }
            AdapterRequest::StopObservation { observation, kind } => {
                let key = (*kind, observation.clone());
                self.pending_observation_stops.insert(key);
                self.snapshot.diagnostic = Some(reason);
                self.bump_revision();
                return Vec::new();
            }
            AdapterRequest::RequestObservation {
                observation, kind, ..
            } => {
                let key = (*kind, observation.clone());
                if let Some(desired) = self.desired.get_mut(&key) {
                    desired.submitted = None;
                    desired.state = ObservationState::Stale;
                }
                self.snapshot.diagnostic = Some(reason);
                self.bump_revision();
                self.refresh_observation_snapshots();
                return Vec::new();
            }
            AdapterRequest::SetProperty { .. } | AdapterRequest::InvokeSourceCommand { .. } => {}
        }
        let Some(request_id) = request.request_id() else {
            return Vec::new();
        };
        let Some(generation) = self.snapshot.connection_generation else {
            return Vec::new();
        };
        self.reduce_event(AdapterEvent::RequestStage {
            generation,
            request: request_id,
            stage: RequestStage::Rejected { reason },
        })
    }

    pub fn adapter_submission_succeeded(&mut self, request: &AdapterRequest) {
        if let AdapterRequest::StopObservation { observation, kind } = request {
            self.pending_observation_stops
                .remove(&(*kind, observation.clone()));
        }
    }

    fn reduce_graph(
        &mut self,
        generation: ConnectionGeneration,
        revision: u64,
        graph: GraphSnapshot,
    ) -> Vec<AdapterRequest> {
        if self
            .snapshot
            .connection_generation
            .is_some_and(|current| generation < current)
        {
            return Vec::new();
        }
        if self.snapshot.connection_generation != Some(generation) {
            self.invalidate_connection("connection generation was replaced");
            self.snapshot.connection_generation = Some(generation);
            self.snapshot.graph_revision = 0;
        } else if revision <= self.snapshot.graph_revision {
            return Vec::new();
        }

        let previous_nodes = self.snapshot.nodes.clone();
        let current_sources = graph
            .nodes
            .iter()
            .filter_map(|node| node.identity)
            .collect::<BTreeSet<_>>();
        let removed_commands = self
            .snapshot
            .source_command_requests
            .keys()
            .copied()
            .filter(|source| !current_sources.contains(source))
            .collect::<Vec<_>>();
        for source in removed_commands {
            self.retire_source_command(source, "source was replaced");
        }
        let removed_controls = self
            .snapshot
            .controls
            .keys()
            .copied()
            .filter(|source| !current_sources.contains(source))
            .collect::<Vec<_>>();
        for source in removed_controls {
            self.retain_source_state(source, &previous_nodes, "source was replaced");
            self.snapshot.controls.remove(&source);
        }
        self.sample_revisions
            .retain(|(_, source), _| current_sources.contains(source));
        self.ndarray_raw_epochs
            .retain(|source, _| current_sources.contains(source));
        self.snapshot
            .video_frames
            .retain(|source, _| current_sources.contains(source));
        self.snapshot
            .history
            .retain(|source, _| current_sources.contains(source));
        self.snapshot
            .ndarray_frames
            .retain(|source, _| current_sources.contains(source));
        self.snapshot
            .ndarray_pair_frames
            .retain(|(source, _, _), _| current_sources.contains(source));
        self.snapshot
            .ndarray_optical_frames
            .retain(|(source, _), _| current_sources.contains(source));
        self.snapshot
            .ndarray_trigger_frames
            .retain(|(source, _), _| current_sources.contains(source));

        self.snapshot.connection_status = graph.connection_status;
        self.snapshot.graph_revision = revision;
        self.snapshot.clients = graph.clients;
        self.snapshot.nodes = graph.nodes;
        self.snapshot.ports = graph.ports;
        self.snapshot.links = graph.links;
        self.snapshot.diagnostic = graph.diagnostic;

        let mut requests = Vec::new();
        for control in graph.controls {
            requests.extend(self.reduce_control_observation(control));
        }

        let available_controls = self
            .snapshot
            .nodes
            .iter()
            .filter(|node| node.has_controls)
            .filter_map(|node| node.identity)
            .collect::<BTreeSet<_>>();
        let stale = self
            .snapshot
            .controls
            .keys()
            .copied()
            .filter(|source| !available_controls.contains(source))
            .collect::<Vec<_>>();
        for source in stale {
            self.retain_source_state(source, &previous_nodes, "control surface disappeared");
            self.snapshot.controls.remove(&source);
        }

        requests.extend(self.collect_desired_observation_requests());
        self.bump_revision();
        requests
    }

    fn reduce_control_observation(
        &mut self,
        observation: SourceControlObservation,
    ) -> Vec<AdapterRequest> {
        if observation.source.connection_generation != self.snapshot.connection_generation.unwrap()
        {
            return Vec::new();
        }
        let replace = self
            .snapshot
            .controls
            .get(&observation.source)
            .is_none_or(|control| control.prop_info_revision != observation.prop_info_revision);
        if replace {
            if self.snapshot.controls.contains_key(&observation.source) {
                let nodes = self.snapshot.nodes.clone();
                self.retain_source_state(observation.source, &nodes, "PropInfo revision changed");
            }
            let match_criteria = self.source_match_criteria(observation.source);
            let mut properties = observation
                .properties
                .into_iter()
                .map(|info| {
                    let draft = match_criteria.as_ref().and_then(|match_criteria| {
                        self.retained_drafts
                            .remove(&(match_criteria.clone(), info.key.clone()))
                    });
                    PropertySnapshot {
                        info,
                        observed: ObservedPropertyValue::Unknown,
                        draft,
                        in_flight: None,
                        last_result: None,
                    }
                })
                .collect::<Vec<_>>();
            properties.sort_by(|left, right| left.info.name.cmp(&right.info.name));
            self.snapshot.controls.insert(
                observation.source,
                SourceControlSnapshot {
                    source: observation.source,
                    prop_info_revision: observation.prop_info_revision,
                    props_revision: 0,
                    properties,
                    diagnostic: observation.diagnostic.clone(),
                },
            );
        }
        let Some(control) = self.snapshot.controls.get_mut(&observation.source) else {
            return Vec::new();
        };
        control.diagnostic = observation.diagnostic;
        let Some(props) = observation.props else {
            return Vec::new();
        };
        if props.revision <= control.props_revision {
            return Vec::new();
        }
        control.props_revision = props.revision;
        let mut ready = Vec::new();
        for property in &mut control.properties {
            if let Some(value) = props.values.get(&property.info.key) {
                property.observed = ObservedPropertyValue::Value(value.clone());
            } else if props.kind == PropsObservationKind::CompleteSnapshot {
                property.observed = ObservedPropertyValue::Unavailable;
            } else {
                continue;
            }
            if let Some(keys) = self.pending_readbacks.get_mut(&observation.source) {
                keys.remove(&property.info.key);
            }
            if let Some(mut result) = property.in_flight.take_if(|request| {
                matches!(request.stage, RequestStage::Submitted)
                    && props.revision > request.base_props_revision
                    && request.prop_info_revision == control.prop_info_revision
            }) {
                result.stage = RequestStage::ObservedAfterSubmission {
                    matches_requested: matches!(&property.observed,
                        ObservedPropertyValue::Value(value) if *value == result.value),
                };
                self.request_owners.remove(&result.request_id);
                property.last_result = Some(result);
            }
            if property.in_flight.is_none()
                && property.draft.as_ref().is_some_and(|draft| {
                    draft.submission_state == DraftSubmissionState::ReadyToSubmit
                })
            {
                ready.push(property.info.key.clone());
            }
        }
        ready
            .into_iter()
            .filter_map(|key| self.submit_property(observation.source, &key))
            .collect()
    }

    fn reduce_sample(
        &mut self,
        generation: ConnectionGeneration,
        sample: SampleSnapshot,
        selected: Option<NdArraySelection>,
    ) {
        if self.snapshot.connection_generation != Some(generation)
            || sample.source().connection_generation != generation
            || !self
                .snapshot
                .nodes
                .iter()
                .any(|node| node.identity == Some(sample.source()))
        {
            return;
        }
        let source = sample.source();
        let kind = sample.kind();
        let revision = match &sample {
            SampleSnapshot::Video(frame) => frame.sample_revision,
            SampleSnapshot::NdArray(frame) => frame.sample_revision,
        };
        if let Some(selection) = selected {
            let SampleSnapshot::NdArray(frame) = &sample else {
                return;
            };
            let raw_requested = self.desired.values().any(|desired| {
                desired.kind == kind
                    && desired.source == source
                    && desired.selection.is_raw()
                    && desired
                        .port
                        .as_ref()
                        .is_none_or(|port| port.is_current(&self.snapshot))
            });
            let current_raw_epoch = self.ndarray_raw_epochs.get(&source);
            let same_raw_epoch =
                current_raw_epoch.is_some_and(|epoch| match (*epoch, frame.acquisition) {
                    (None, None) => true,
                    (Some(previous), Some(current)) => previous.same_epoch(current),
                    _ => false,
                });
            if selection.is_raw()
                || (raw_requested && current_raw_epoch.is_some() && !same_raw_epoch)
                || !selection.matches_frame(frame)
                || !self.desired.values().any(|desired| {
                    desired.kind == kind
                        && desired.source == source
                        && desired.selection == selection
                        && desired
                            .port
                            .as_ref()
                            .is_none_or(|port| port.is_current(&self.snapshot))
                })
                || self
                    .snapshot
                    .ndarray_frame_selected(source, selection)
                    .is_some_and(|current| revision <= current.sample_revision)
            {
                return;
            }
        } else {
            if self
                .sample_revisions
                .get(&(kind, source))
                .is_some_and(|current| revision <= *current)
            {
                return;
            }
            self.sample_revisions.insert((kind, source), revision);
        }
        let matching = self
            .desired
            .values()
            .filter(|desired| {
                desired.source == source
                    && desired.kind == kind
                    && selected.map_or_else(
                        || desired.selection.is_raw(),
                        |selection| selection == desired.selection,
                    )
                    && desired
                        .port
                        .as_ref()
                        .is_none_or(|port| port.is_current(&self.snapshot))
            })
            .map(|desired| desired.selection)
            .collect::<BTreeSet<_>>();
        let matched = match &sample {
            SampleSnapshot::NdArray(frame) => matching
                .iter()
                .copied()
                .filter(|selection| {
                    selection.matches(frame.optical_classification, frame.trigger_state())
                })
                .collect::<BTreeSet<_>>(),
            SampleSnapshot::Video(_) => matching.clone(),
        };
        match sample {
            SampleSnapshot::Video(frame) => {
                if !matched.is_empty() {
                    self.snapshot.video_frames.insert(source, frame);
                }
            }
            SampleSnapshot::NdArray(frame) => {
                if selected.is_none() && !matched.is_empty() {
                    self.ndarray_raw_epochs.insert(source, frame.acquisition);
                }
                if selected.is_none() {
                    self.observe_ndarray_group_boundary(&frame);
                }
                let epoch = frame.acquisition;
                self.snapshot
                    .ndarray_pair_frames
                    .retain(|(node, _, _), previous| {
                        *node != source
                            || (epoch.is_none() && previous.acquisition.is_none())
                            || epoch
                                .zip(previous.acquisition)
                                .is_some_and(|(current, previous)| current.same_epoch(previous))
                    });
                self.snapshot
                    .ndarray_optical_frames
                    .retain(|(node, _), previous| {
                        *node != source
                            || (epoch.is_none() && previous.acquisition.is_none())
                            || epoch
                                .zip(previous.acquisition)
                                .is_some_and(|(current, previous)| current.same_epoch(previous))
                    });
                self.snapshot
                    .ndarray_trigger_frames
                    .retain(|(node, _), previous| {
                        *node != source
                            || (epoch.is_none() && previous.acquisition.is_none())
                            || epoch
                                .zip(previous.acquisition)
                                .is_some_and(|(current, previous)| current.same_epoch(previous))
                    });
                for selection in &matched {
                    match (selection.optical_classification, selection.trigger_state) {
                        (None, None) => {
                            let rings = &mut self.snapshot.history;
                            if super::ObservationHistory::eligible(&frame) {
                                if rings.len() < 16 || rings.contains_key(&source) {
                                    std::sync::Arc::make_mut(rings.entry(source).or_default())
                                        .push(&frame);
                                }
                            } else {
                                rings.remove(&source);
                            }
                            let mut live = frame.clone();
                            if !live.bytes.backfill.is_empty() {
                                live.bytes = std::sync::Arc::new(super::SampleBytes::new(
                                    frame.bytes.to_vec(),
                                ));
                            }
                            self.snapshot.ndarray_frames.insert(source, live);
                        }
                        (None, Some(trigger)) => {
                            self.snapshot
                                .ndarray_trigger_frames
                                .insert((source, trigger), frame.clone());
                        }
                        (Some(optical), None) => {
                            self.snapshot
                                .ndarray_optical_frames
                                .insert((source, optical), frame.clone());
                        }
                        (Some(optical), Some(trigger)) => {
                            self.snapshot
                                .ndarray_pair_frames
                                .insert((source, Some(optical), Some(trigger)), frame.clone());
                        }
                    }
                }
            }
        }
        for desired in self.desired.values_mut() {
            if desired.source == source
                && desired.kind == kind
                && matched.contains(&desired.selection)
                && desired
                    .port
                    .as_ref()
                    .is_none_or(|port| port.is_current(&self.snapshot))
            {
                desired.state = ObservationState::Established;
            }
        }
        self.bump_revision();
    }

    fn reduce_observation_selection_invalidation(
        &mut self,
        generation: ConnectionGeneration,
        source: NodeIdentity,
        kind: ObservationKind,
        selection: NdArraySelection,
        diagnostic: Option<String>,
    ) {
        if self.snapshot.connection_generation != Some(generation)
            || source.connection_generation != generation
            || selection.validate().is_err()
            || (kind == ObservationKind::Video && !selection.is_raw())
        {
            return;
        }
        match kind {
            ObservationKind::Video => {
                self.snapshot.video_frames.remove(&source);
            }
            ObservationKind::NdArray => {
                match (selection.optical_classification, selection.trigger_state) {
                    (None, None) => {
                        self.ndarray_raw_epochs.remove(&source);
                        self.snapshot.history.remove(&source);
                        self.snapshot.ndarray_frames.remove(&source);
                        self.snapshot.ndarray_observation_groups.retain(|_, group| {
                            !group.frames.iter().any(|frame| frame.source == source)
                        });
                    }
                    (None, Some(trigger)) => {
                        self.snapshot
                            .ndarray_trigger_frames
                            .remove(&(source, trigger));
                    }
                    (Some(optical), None) => {
                        self.snapshot
                            .ndarray_optical_frames
                            .remove(&(source, optical));
                    }
                    (Some(optical), Some(trigger)) => {
                        self.snapshot.ndarray_pair_frames.remove(&(
                            source,
                            Some(optical),
                            Some(trigger),
                        ));
                    }
                }
            }
        }
        for desired in self.desired.values_mut() {
            if desired.kind == kind && desired.source == source && desired.selection == selection {
                desired.state = ObservationState::Stale;
            }
        }
        if diagnostic.is_some() {
            self.snapshot.diagnostic = diagnostic;
        }
        self.bump_revision();
    }

    fn reduce_observation_invalidation(
        &mut self,
        generation: ConnectionGeneration,
        source: NodeIdentity,
        kind: ObservationKind,
        diagnostic: Option<String>,
    ) {
        if self.snapshot.connection_generation != Some(generation)
            || source.connection_generation != generation
        {
            return;
        }
        match kind {
            ObservationKind::Video => {
                self.snapshot.video_frames.remove(&source);
            }
            ObservationKind::NdArray => {
                self.ndarray_raw_epochs.remove(&source);
                self.snapshot.history.remove(&source);
                self.snapshot.ndarray_frames.remove(&source);
                self.snapshot
                    .ndarray_pair_frames
                    .retain(|(node, _, _), _| *node != source);
                self.snapshot
                    .ndarray_optical_frames
                    .retain(|(node, _), _| *node != source);
                self.snapshot
                    .ndarray_trigger_frames
                    .retain(|(node, _), _| *node != source);
                self.snapshot
                    .ndarray_observation_groups
                    .retain(|_, group| !group.frames.iter().any(|frame| frame.source == source));
            }
        }
        for desired in self.desired.values_mut() {
            if desired.source == source && desired.kind == kind {
                desired.state = ObservationState::Stale;
            }
        }
        if diagnostic.is_some() {
            self.snapshot.diagnostic = diagnostic;
        }
        self.bump_revision();
    }

    fn reduce_request_stage(
        &mut self,
        generation: ConnectionGeneration,
        request: LocalRequestId,
        stage: RequestStage,
    ) -> Vec<AdapterRequest> {
        if self.snapshot.connection_generation != Some(generation) {
            return Vec::new();
        }
        let Some(owner) = self.request_owners.get(&request).cloned() else {
            return Vec::new();
        };
        let mut follow_up = None;
        match owner {
            RequestOwner::Property {
                source,
                key,
                momentary,
            } => {
                let mut remove_owner = false;
                let Some(property) = self.property_mut(source, &key) else {
                    self.request_owners.remove(&request);
                    return Vec::new();
                };
                let Some(mut current) = property.in_flight.take() else {
                    self.request_owners.remove(&request);
                    return Vec::new();
                };
                if current.request_id != request {
                    property.in_flight = Some(current);
                    return Vec::new();
                }
                current.stage = stage.clone();
                match stage {
                    RequestStage::Requested | RequestStage::AwaitingReceipt => {
                        property.in_flight = Some(current)
                    }
                    RequestStage::Submitted if !momentary => property.in_flight = Some(current),
                    RequestStage::Submitted
                    | RequestStage::ObservedAfterSubmission { .. }
                    | RequestStage::Rejected { .. } => {
                        property.last_result = Some(current);
                        remove_owner = true;
                        if property.draft.as_ref().is_some_and(|draft| {
                            draft.submission_state == DraftSubmissionState::ReadyToSubmit
                        }) {
                            follow_up = Some((source, key.clone()));
                        }
                    }
                    RequestStage::Indeterminate { .. } => {
                        if let Some(draft) = &mut property.draft {
                            draft.submission_state = DraftSubmissionState::NeedsValidation;
                        }
                        property.last_result = Some(current);
                        remove_owner = true;
                    }
                }
                if remove_owner {
                    self.request_owners.remove(&request);
                    if !matches!(stage, RequestStage::ObservedAfterSubmission { .. })
                        && let Some(keys) = self.pending_readbacks.get_mut(&source)
                    {
                        keys.remove(&key);
                    }
                }
            }
            RequestOwner::Command { source } => {
                if let Some(command) = self.snapshot.source_command_requests.get_mut(&source)
                    && command.request_id == request
                {
                    command.stage = stage.clone();
                }
                if !matches!(stage, RequestStage::Requested) {
                    self.request_owners.remove(&request);
                }
            }
        }
        self.bump_revision();
        follow_up
            .and_then(|(source, key)| self.submit_property(source, &key))
            .into_iter()
            .collect()
    }

    fn reduce_property_requests_indeterminate(
        &mut self,
        generation: ConnectionGeneration,
        source: NodeIdentity,
        reason: String,
    ) -> Vec<AdapterRequest> {
        if self.snapshot.connection_generation != Some(generation) {
            return Vec::new();
        }
        self.indeterminate_source(source, &reason);
        self.bump_revision();
        Vec::new()
    }

    fn reduce_disconnected(
        &mut self,
        generation: ConnectionGeneration,
        diagnostic: Option<String>,
    ) {
        if self.snapshot.connection_generation != Some(generation) {
            return;
        }
        self.invalidate_connection("adapter disconnected before an observed result");
        self.snapshot.connection_status = ConnectionStatus::Disconnected;
        self.snapshot.diagnostic = diagnostic;
        self.bump_revision();
    }

    fn reduce_property_draft(
        &mut self,
        source: NodeIdentity,
        prop_info_revision: u64,
        base_props_revision: u64,
        key: PropertyKey,
        value: PropertyValue,
    ) -> Vec<AdapterRequest> {
        let Some(control) = self.snapshot.controls.get_mut(&source) else {
            self.snapshot.diagnostic = Some("control source is no longer available".into());
            self.bump_revision();
            return Vec::new();
        };
        if control.prop_info_revision != prop_info_revision
            || control.props_revision != base_props_revision
        {
            control.diagnostic = Some("property draft was based on stale observed state".into());
            self.bump_revision();
            return Vec::new();
        }
        let Some(property) = control
            .properties
            .iter_mut()
            .find(|property| property.info.key == key)
        else {
            control.diagnostic = Some("property is no longer advertised".into());
            self.bump_revision();
            return Vec::new();
        };
        if !property.info.writable || !value.matches_shape(&property.info.shape) {
            control.diagnostic = Some("property draft is not writable with that value type".into());
            self.bump_revision();
            return Vec::new();
        }
        property.draft = Some(PropertyDraft {
            value,
            submission_state: DraftSubmissionState::ReadyToSubmit,
        });
        let should_submit = property.in_flight.is_none();
        self.bump_revision();
        if should_submit {
            self.submit_property(source, &key).into_iter().collect()
        } else {
            Vec::new()
        }
    }

    fn submit_property(
        &mut self,
        source: NodeIdentity,
        key: &PropertyKey,
    ) -> Option<AdapterRequest> {
        if self
            .pending_readbacks
            .get(&source)
            .is_some_and(|keys| keys.contains(key))
        {
            return None;
        }
        let (draft, info, prop_info_revision, base_props_revision, momentary) = {
            let control = self.snapshot.controls.get_mut(&source)?;
            let property = control
                .properties
                .iter_mut()
                .find(|property| &property.info.key == key)?;
            if property.in_flight.is_some() {
                return None;
            }
            let draft = property.draft.take()?;
            if draft.submission_state != DraftSubmissionState::ReadyToSubmit {
                property.draft = Some(draft);
                return None;
            }
            (
                draft,
                property.info.clone(),
                control.prop_info_revision,
                control.props_revision,
                property.info.role == PropertyRole::MomentaryCommand,
            )
        };
        let request_id = self.allocate_request();
        let request = PropertyRequestSnapshot {
            request_id,
            source,
            key: key.clone(),
            value: draft.value.clone(),
            prop_info_revision,
            base_props_revision,
            stage: RequestStage::Requested,
        };
        let property = self
            .property_mut(source, key)
            .expect("property cannot disappear while preparing one deterministic model transition");
        property.in_flight = Some(request.clone());
        self.pending_readbacks
            .entry(source)
            .or_default()
            .insert(key.clone());
        self.request_owners.insert(
            request_id,
            RequestOwner::Property {
                source,
                key: key.clone(),
                momentary,
            },
        );
        Some(AdapterRequest::SetProperty {
            request: request_id,
            source,
            prop_info_revision,
            base_props_revision,
            info: Box::new(info),
            value: request.value,
        })
    }

    fn reduce_source_command(
        &mut self,
        source: NodeIdentity,
        command: SourceCommand,
    ) -> Vec<AdapterRequest> {
        if !self
            .snapshot
            .nodes
            .iter()
            .any(|node| node.identity == Some(source))
        {
            self.snapshot.diagnostic = Some("command source is no longer available".into());
            self.bump_revision();
            return Vec::new();
        }
        if self
            .snapshot
            .source_command_requests
            .get(&source)
            .is_some_and(|request| matches!(request.stage, RequestStage::Requested))
        {
            return Vec::new();
        }
        let request_id = self.allocate_request();
        self.snapshot.source_command_requests.insert(
            source,
            SourceCommandRequestSnapshot {
                request_id,
                source,
                command,
                stage: RequestStage::Requested,
            },
        );
        self.request_owners
            .insert(request_id, RequestOwner::Command { source });
        self.bump_revision();
        vec![AdapterRequest::InvokeSourceCommand {
            request: request_id,
            source,
            command,
        }]
    }

    fn invalidate_connection(&mut self, reason: &str) {
        self.snapshot.monitor = Default::default();
        self.snapshot.profile = None;
        self.snapshot.latency_windows = Default::default();
        let sources = self.snapshot.controls.keys().copied().collect::<Vec<_>>();
        let nodes = self.snapshot.nodes.clone();
        for source in sources {
            self.retain_source_state(source, &nodes, reason);
        }
        self.snapshot.controls.clear();
        self.snapshot.video_frames.clear();
        self.sample_revisions.clear();
        self.ndarray_raw_epochs.clear();
        self.snapshot.history.clear();
        self.snapshot.ndarray_frames.clear();
        self.snapshot.ndarray_pair_frames.clear();
        self.snapshot.ndarray_optical_frames.clear();
        self.snapshot.ndarray_trigger_frames.clear();
        self.snapshot.ndarray_observation_groups.clear();
        self.snapshot.ndarray_observation_group_views.clear();
        self.snapshot.clients.clear();
        self.snapshot.nodes.clear();
        self.snapshot.ports.clear();
        self.snapshot.links.clear();
        let commands = self
            .snapshot
            .source_command_requests
            .keys()
            .copied()
            .collect::<Vec<_>>();
        for source in commands {
            self.retire_source_command(source, reason);
        }
        self.request_owners.clear();
        for desired in self.desired.values_mut() {
            desired.submitted = None;
            desired.state = ObservationState::Stale;
        }
    }

    fn retire_source_command(&mut self, source: NodeIdentity, reason: &str) {
        if let Some(mut command) = self.snapshot.source_command_requests.remove(&source) {
            if self.request_owners.remove(&command.request_id).is_some() {
                command.stage = RequestStage::Indeterminate {
                    reason: reason.to_owned(),
                };
            }
            let history = &mut self.snapshot.retired_source_commands;
            if history.len() == RETIRED_REQUEST_CAPACITY {
                history.remove(0);
            }
            history.push(command);
        }
    }

    fn retain_source_state(&mut self, source: NodeIdentity, nodes: &[NodeSnapshot], reason: &str) {
        self.pending_readbacks.remove(&source);
        let match_criteria = nodes
            .iter()
            .find(|node| node.identity == Some(source))
            .map(SourceMatchCriteria::from_node);
        let Some(control) = self.snapshot.controls.get_mut(&source) else {
            return;
        };
        let mut retired = Vec::new();
        for property in &mut control.properties {
            if let (Some(match_criteria), Some(mut draft)) =
                (&match_criteria, property.draft.take())
            {
                draft.submission_state = DraftSubmissionState::NeedsValidation;
                self.retained_drafts
                    .insert((match_criteria.clone(), property.info.key.clone()), draft);
            }
            if let Some(result) = property.last_result.take() {
                retired.push(result);
            }
            if let Some(mut request) = property.in_flight.take() {
                request.stage = RequestStage::Indeterminate {
                    reason: reason.to_owned(),
                };
                self.request_owners.remove(&request.request_id);
                retired.push(request);
            }
        }
        for request in retired {
            self.push_retired_request(request);
        }
    }

    fn indeterminate_source(&mut self, source: NodeIdentity, reason: &str) {
        self.pending_readbacks.remove(&source);
        let mut retired = Vec::new();
        if let Some(control) = self.snapshot.controls.get_mut(&source) {
            for property in &mut control.properties {
                if let Some(mut request) = property.in_flight.take() {
                    request.stage = RequestStage::Indeterminate {
                        reason: reason.to_owned(),
                    };
                    self.request_owners.remove(&request.request_id);
                    property.last_result = Some(request.clone());
                    retired.push(request);
                }
                if let Some(draft) = &mut property.draft {
                    draft.submission_state = DraftSubmissionState::NeedsValidation;
                }
            }
        }
        for request in retired {
            self.push_retired_request(request);
        }
    }

    fn push_retired_request(&mut self, request: PropertyRequestSnapshot) {
        // A source-level failure may already have recorded this result.
        if self
            .snapshot
            .retired_requests
            .iter()
            .any(|result| result.request_id == request.request_id)
        {
            return;
        }
        if self.snapshot.retired_requests.len() == RETIRED_REQUEST_CAPACITY {
            self.snapshot.retired_requests.remove(0);
        }
        self.snapshot.retired_requests.push(request);
    }

    fn property_mut(
        &mut self,
        source: NodeIdentity,
        key: &PropertyKey,
    ) -> Option<&mut PropertySnapshot> {
        self.snapshot
            .controls
            .get_mut(&source)?
            .properties
            .iter_mut()
            .find(|property| &property.info.key == key)
    }

    fn source_match_criteria(&self, source: NodeIdentity) -> Option<SourceMatchCriteria> {
        self.snapshot
            .nodes
            .iter()
            .find(|node| node.identity == Some(source))
            .map(SourceMatchCriteria::from_node)
    }

    fn allocate_request(&mut self) -> LocalRequestId {
        self.next_request = self
            .next_request
            .checked_add(1)
            .expect("local request ID space exhausted");
        LocalRequestId(self.next_request)
    }

    fn bump_revision(&mut self) {
        self.snapshot.revision = self.snapshot.revision.wrapping_add(1);
    }
}
