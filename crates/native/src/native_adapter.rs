//! Direct-engineering native PipeWire/SPA adapter.
//!
//! This adapter is not an RTC control gateway. It translates native discovery,
//! bounded observations, and generic advertised controls into the shared client
//! model while the worker remains the sole owner of native objects and leases.

use std::{collections::BTreeMap, sync::Arc, time::Duration};

use pipewire::spa;
use pipewireao_gui::client::{
    AdapterCapabilities, AdapterConfiguration, AdapterEvent, AdapterRequest, ClientAdapter,
    ClientInfoSnapshot, ConnectionGeneration, ConnectionStatus, GraphSnapshot, LinkSnapshot,
    NdArrayElementType, NdArrayFrameSnapshot, NdArrayLayout, NdArraySelection, NodeIdentity,
    NodeSnapshot, ObservationId, ObservationKind, PortDirection, PortSnapshot, PropsObservation,
    PropsObservationKind, RequestStage, SampleBytes, SampleSnapshot, SourceControlObservation,
    VideoFrameSnapshot, VideoPixelFormat,
};

use crate::{
    native_property::{parse_prop_info, parse_props, parse_props_params, serialize_property},
    pipewire_worker::{self, NativeNotifier, PipeWireWorker},
};

pub struct NativeAdapter {
    worker: PipeWireWorker,
    last_graph: Option<(u64, u64)>,
    last_video_revision: BTreeMap<NodeIdentity, u64>,
    last_ndarray_revision: BTreeMap<NodeIdentity, u64>,
    last_selected_revision: BTreeMap<(NodeIdentity, NdArraySelection), u64>,
    last_group_revision: BTreeMap<String, Vec<u64>>,
    property_error_revisions: BTreeMap<NodeIdentity, u64>,
    disconnected_emitted: bool,
    profile: Option<pipewire_worker::profiling::Subscription>,
}

impl NativeAdapter {
    pub fn start(notifier: NativeNotifier, remote: String) -> Result<Self, String> {
        Ok(Self {
            worker: PipeWireWorker::start(notifier, remote)?,
            last_graph: None,
            last_video_revision: BTreeMap::new(),
            last_ndarray_revision: BTreeMap::new(),
            last_selected_revision: BTreeMap::new(),
            last_group_revision: BTreeMap::new(),
            property_error_revisions: BTreeMap::new(),
            disconnected_emitted: false,
            profile: None,
        })
    }

    fn current(&self) -> pipewire_worker::GraphSnapshot {
        self.worker.snapshot()
    }

    fn node_identity(generation: u64, node: &pipewire_worker::NodeSnapshot) -> NodeIdentity {
        NodeIdentity::with_object_serial(
            ConnectionGeneration(generation),
            u64::from(node.id),
            node.object_serial,
        )
    }

    fn project_node(
        generation: u64,
        native: &pipewire_worker::NodeSnapshot,
        controls: &mut Vec<SourceControlObservation>,
        diagnostic: &mut Option<String>,
    ) -> NodeSnapshot {
        let identity = Self::node_identity(generation, native);
        let mut control_properties = Vec::new();
        for (_, bytes) in native.prop_info.iter() {
            match parse_prop_info(bytes) {
                Ok(info) => control_properties.push(info),
                Err(error) => {
                    *diagnostic = Some(format!("{}: {error}", native.name));
                }
            }
        }
        control_properties.sort_by(|left, right| left.name.cmp(&right.name));
        let props_params = match parse_props_params(&native.props) {
            Ok(params) if native.props_revision > 0 => Some(Arc::new(params)),
            Ok(_) => None,
            Err(error) => {
                *diagnostic = Some(format!("{}: {error}", native.name));
                // A failed Props snapshot cannot prove the descriptor absent.
                // Preserve that uncertainty so Node information cannot hide it.
                Some(Arc::new(BTreeMap::from([(
                    pipewireao_gui::client::NDARRAY_CHANNELS_PROPERTY.into(),
                    pipewireao_gui::client::ObservedPropertyValue::Unavailable,
                )])))
            }
        };
        let has_controls = !control_properties.is_empty();
        if has_controls {
            let props = {
                let mut values = BTreeMap::new();
                let result = native.props.iter().try_for_each(|(_, bytes)| {
                    for (key, value) in parse_props(bytes, &control_properties)? {
                        if values.insert(key, value).is_some() {
                            return Err("Props has duplicate advertised property keys".to_owned());
                        }
                    }
                    Ok(())
                });
                match result {
                    Ok(()) => Some(PropsObservation {
                        revision: native.props_revision,
                        kind: PropsObservationKind::CompleteSnapshot,
                        values,
                    }),
                    Err(error) => {
                        *diagnostic = Some(format!("{}: {error}", native.name));
                        None
                    }
                }
            };
            controls.push(SourceControlObservation {
                source: identity,
                prop_info_revision: native.prop_info_revision,
                properties: control_properties,
                props,
                diagnostic: native.property_error.clone(),
            });
        }
        NodeSnapshot {
            identity: Some(identity),
            client_id: native.client_id.map(u64::from),
            name: native.name.clone(),
            media_class: native.media_class.clone(),
            device_api: native.device_api.clone(),
            media_name: native.media_name.clone(),
            queue_id: native.queue_id.clone(),
            link_group: native.link_group.clone(),
            state: native.state.clone(),
            info_properties: Arc::clone(&native.info_properties),
            props_params,
            has_controls,
        }
    }

    fn graph_event(&mut self, native: &pipewire_worker::GraphSnapshot) -> Option<AdapterEvent> {
        let identity = (native.generation, native.revision);
        if self.last_graph == Some(identity) {
            return None;
        }
        self.last_graph = Some(identity);
        let snapshot = Self::project_graph(native);
        let current_sources = snapshot
            .nodes
            .iter()
            .filter_map(|node| node.identity)
            .collect::<Vec<_>>();
        self.last_video_revision
            .retain(|source, _| current_sources.contains(source));
        self.last_ndarray_revision
            .retain(|source, _| current_sources.contains(source));
        self.last_selected_revision
            .retain(|(source, _), _| current_sources.contains(source));
        self.property_error_revisions
            .retain(|source, _| current_sources.contains(source));
        Some(AdapterEvent::Graph {
            generation: ConnectionGeneration(native.generation),
            revision: native.revision,
            snapshot,
        })
    }

    pub fn project_graph(native: &pipewire_worker::GraphSnapshot) -> GraphSnapshot {
        let mut diagnostic = native.diagnostic.clone();
        let mut controls = Vec::new();
        let nodes: Vec<NodeSnapshot> = native
            .nodes
            .iter()
            .map(|node| Self::project_node(native.generation, node, &mut controls, &mut diagnostic))
            .collect();
        let ports = native
            .ports
            .iter()
            .map(|port| PortSnapshot {
                id: u64::from(port.id),
                object_serial: port.object_serial,
                node_id: u64::from(port.node_id),
                name: port.name.clone(),
                direction: if port.direction == spa::utils::Direction::Input {
                    PortDirection::Input
                } else {
                    PortDirection::Output
                },
            })
            .collect();
        let links = native
            .links
            .iter()
            .map(|link| LinkSnapshot {
                id: u64::from(link.id),
                object_serial: link.object_serial,
                output_node_id: u64::from(link.output_node_id),
                output_port_id: u64::from(link.output_port_id),
                input_node_id: u64::from(link.input_node_id),
                input_port_id: u64::from(link.input_port_id),
                state: link.state.clone(),
            })
            .collect();
        GraphSnapshot {
            connection_status: match native.connection_status {
                pipewire_worker::ConnectionStatus::Connecting => ConnectionStatus::Connecting,
                pipewire_worker::ConnectionStatus::Connected => ConnectionStatus::Connected,
                pipewire_worker::ConnectionStatus::Disconnected => ConnectionStatus::Disconnected,
            },
            clients: native
                .clients
                .iter()
                .map(|client| ClientInfoSnapshot {
                    id: u64::from(client.id),
                    object_serial: client.object_serial,
                    info_properties: Arc::clone(&client.info_properties),
                })
                .collect(),
            nodes,
            ports,
            links,
            controls,
            diagnostic,
        }
    }

    fn sample_events(
        &mut self,
        native: &pipewire_worker::GraphSnapshot,
        samples: &mut pipewire_worker::SamplePollSnapshot,
    ) -> Vec<AdapterEvent> {
        let generation = ConnectionGeneration(native.generation);
        let mut events = Vec::new();
        for node in &native.nodes {
            let event_start = events.len();
            let source = Self::node_identity(native.generation, node);
            if let Some(frame) = samples.video_frames.remove(&node.id)
                && self
                    .last_video_revision
                    .get(&source)
                    .is_none_or(|revision| frame.sample_revision > *revision)
            {
                self.last_video_revision
                    .insert(source, frame.sample_revision);
                events.push(AdapterEvent::Sample {
                    generation,
                    sample: SampleSnapshot::Video(VideoFrameSnapshot {
                        metadata_records: frame.metadata_records,
                        trigger_classification: frame.trigger_classification,
                        optical_classification: frame.optical_classification,
                        acquisition: frame.acquisition,
                        source,
                        sample_revision: frame.sample_revision,
                        header: frame.header,
                        width: frame.width,
                        height: frame.height,
                        format: match frame.format {
                            pipewire_worker::VideoPixelFormat::Gray8 => VideoPixelFormat::Gray8,
                            pipewire_worker::VideoPixelFormat::Gray16Le => {
                                VideoPixelFormat::Gray16Le
                            }
                        },
                        pixels: Arc::new(SampleBytes::new(frame.pixels.to_vec())),
                    }),
                });
            }
            let mut projected = BTreeMap::new();
            if let Some(frame) = samples.ndarray_frames.remove(&node.id)
                && self
                    .last_ndarray_revision
                    .get(&source)
                    .is_none_or(|revision| frame.sample_revision > *revision)
            {
                self.last_ndarray_revision
                    .insert(source, frame.sample_revision);
                let prefix = samples.ndarray_history.remove(&node.id);
                let share = prefix.is_none();
                let frame = raw_snapshot(source, frame, prefix);
                if share {
                    projected.insert(frame.sample_revision, frame.clone());
                }
                events.push(AdapterEvent::Sample {
                    generation,
                    sample: SampleSnapshot::NdArray(frame),
                });
            }
            let mut selected = samples
                .ndarray_trigger_frames
                .iter()
                .filter(|((id, _), _)| *id == node.id)
                .map(|((_, trigger), frame)| {
                    (
                        NdArraySelection {
                            optical_classification: None,
                            trigger_state: Some(*trigger),
                        },
                        frame.clone(),
                    )
                })
                .collect::<Vec<_>>();
            selected.extend(
                samples
                    .ndarray_optical_frames
                    .iter()
                    .filter(|((id, _), _)| *id == node.id)
                    .map(|((_, optical), frame)| {
                        (
                            NdArraySelection {
                                optical_classification: Some(*optical),
                                trigger_state: None,
                            },
                            frame.clone(),
                        )
                    }),
            );
            selected.extend(
                samples
                    .ndarray_pair_frames
                    .iter()
                    .filter(|((id, _, _), _)| *id == node.id)
                    .map(|((_, optical, trigger), frame)| {
                        (
                            NdArraySelection {
                                optical_classification: *optical,
                                trigger_state: *trigger,
                            },
                            frame.clone(),
                        )
                    }),
            );
            self.last_selected_revision
                .retain(|(previous_source, selection), _| {
                    *previous_source != source
                        || selected.iter().any(|(current, _)| current == selection)
                });
            selected.sort_by_key(|(selection, frame)| (frame.sample_revision, *selection));
            for (selection, frame) in selected {
                if self
                    .last_selected_revision
                    .get(&(source, selection))
                    .is_some_and(|revision| frame.sample_revision <= *revision)
                {
                    continue;
                }
                self.last_selected_revision
                    .insert((source, selection), frame.sample_revision);
                let frame = projected
                    .entry(frame.sample_revision)
                    .or_insert_with(|| ndarray_snapshot(source, frame))
                    .clone();
                events.push(AdapterEvent::SelectedSample {
                    generation,
                    selection,
                    frame,
                });
            }
            events[event_start..].sort_by_key(|event| match event {
                AdapterEvent::Sample { sample, .. } => sample.sample_revision(),
                AdapterEvent::SelectedSample { frame, .. } => frame.sample_revision,
                _ => unreachable!("sample_events produces only sample events"),
            });
        }
        events
    }

    fn group_events(
        &mut self,
        native: &pipewire_worker::GraphSnapshot,
        samples: &mut pipewire_worker::SamplePollSnapshot,
    ) -> Vec<AdapterEvent> {
        let generation = ConnectionGeneration(native.generation);
        let mut events = Vec::new();
        for view_id in samples.invalidated_groups.drain(..) {
            self.last_group_revision.remove(&view_id);
            events.push(AdapterEvent::NdArrayObservationGroupInvalidated {
                generation,
                view_id,
            });
        }
        self.last_group_revision
            .retain(|view, _| samples.ndarray_groups.contains_key(view));
        for (view_id, group) in &samples.ndarray_groups {
            if !(2..=5).contains(&group.frames.len()) || group.sources.len() != group.frames.len() {
                continue;
            }
            let revisions = group
                .frames
                .iter()
                .map(|frame| frame.sample_revision)
                .collect::<Vec<_>>();
            if self.last_group_revision.get(view_id) == Some(&revisions) {
                continue;
            }
            let Some(sources) = group
                .sources
                .iter()
                .map(|id| {
                    native
                        .nodes
                        .iter()
                        .find(|node| node.id == *id)
                        .map(|node| Self::node_identity(native.generation, node))
                })
                .collect::<Option<Vec<_>>>()
            else {
                continue;
            };
            let frames = sources
                .into_iter()
                .zip(&group.frames)
                .map(|(source, frame)| ndarray_snapshot(source, frame.clone()))
                .collect();
            self.last_group_revision.insert(view_id.clone(), revisions);
            events.push(AdapterEvent::NdArrayObservationGroup {
                generation,
                view_id: view_id.clone(),
                frames,
            });
        }
        events
    }

    fn observation_invalidations(
        &self,
        native: &pipewire_worker::GraphSnapshot,
        samples: &pipewire_worker::SamplePollSnapshot,
    ) -> Vec<AdapterEvent> {
        samples
            .invalidations
            .iter()
            .filter_map(|((kind, node_id), invalidation)| {
                let node = native.nodes.iter().find(|node| node.id == *node_id)?;
                Some(AdapterEvent::ObservationInvalidated {
                    generation: ConnectionGeneration(native.generation),
                    source: Self::node_identity(native.generation, node),
                    kind: *kind,
                    diagnostic: match invalidation {
                        pipewire_worker::SampleInvalidation::AcquisitionBoundary => None,
                        pipewire_worker::SampleInvalidation::Retired(diagnostic) => {
                            diagnostic.clone()
                        }
                    },
                })
            })
            .collect()
    }

    fn property_error_events(
        &mut self,
        native: &pipewire_worker::GraphSnapshot,
    ) -> Vec<AdapterEvent> {
        let generation = ConnectionGeneration(native.generation);
        native
            .nodes
            .iter()
            .filter_map(|node| {
                let source = Self::node_identity(native.generation, node);
                let previous = self
                    .property_error_revisions
                    .insert(source, node.property_error_revision)
                    .unwrap_or(0);
                (node.property_error_revision > previous).then(|| {
                    AdapterEvent::PropertyRequestsIndeterminate {
                        generation,
                        source,
                        reason: node
                            .property_error
                            .clone()
                            .unwrap_or_else(|| "PipeWire reported an asynchronous error".into()),
                    }
                })
            })
            .collect()
    }
}

impl ClientAdapter for NativeAdapter {
    fn capabilities(&self) -> AdapterCapabilities {
        AdapterCapabilities {
            exact_port_observations: true,
            generic_property_writes: true,
            source_commands: true,
            live_update_rate: true,
        }
    }

    fn configure(&mut self, configuration: AdapterConfiguration) -> Result<(), String> {
        // Native metadata is already eagerly observed. Still reject stale exact
        // identities instead of accepting a replacement with the same node ID.
        if let Some(source) = configuration.selected_inspector {
            native_node_id(&self.current(), source)?;
        }
        Ok(())
    }

    fn set_update_rate(&mut self, update_rate: Duration) -> Result<(), String> {
        self.worker.set_update_rate(update_rate)
    }

    fn poll(&mut self) -> Vec<AdapterEvent> {
        let native = self.current();
        let mut samples = self.worker.sample_poll_snapshot();
        let generation = ConnectionGeneration(native.generation);
        let mut events = self
            .worker
            .request_results()
            .into_iter()
            .map(|result| AdapterEvent::RequestStage {
                generation,
                request: result.request,
                stage: match result.result {
                    Ok(()) => RequestStage::Submitted,
                    Err(reason) => RequestStage::Rejected { reason },
                },
            })
            .collect::<Vec<_>>();
        events.extend(self.property_error_events(&native));
        if let Some(event) = self.graph_event(&native) {
            events.push(event);
        }
        if let Some(data) = self.profile.as_mut().and_then(|s| s.poll()) {
            events.push(AdapterEvent::Profile { generation, data });
        }
        events.extend(self.observation_invalidations(&native, &samples));
        events.extend(self.sample_events(&native, &mut samples));
        events.extend(self.group_events(&native, &mut samples));
        if native.connection_status == pipewire_worker::ConnectionStatus::Disconnected {
            self.profile = None;
            if !self.disconnected_emitted {
                events.push(AdapterEvent::Disconnected {
                    generation,
                    diagnostic: native.diagnostic.clone(),
                });
                self.disconnected_emitted = true;
            }
        } else {
            self.disconnected_emitted = false;
        }
        events
    }

    fn submit(&mut self, request: AdapterRequest) -> Result<(), String> {
        let native = self.current();
        match request {
            AdapterRequest::Profile(mode) => {
                self.profile = None;
                self.profile = mode
                    .map(|mode| self.worker.subscribe_profile_mode(mode))
                    .transpose()?;
                Ok(())
            }
            AdapterRequest::RequestSelectedObservation {
                observation,
                source,
                selection,
                port,
            } => {
                native_node_id(&native, source)?;
                selection.validate().map_err(str::to_owned)?;
                if port.as_ref().is_some_and(|port| port.source != source) {
                    return Err("Selected port source differs from observation source".into());
                }
                match port {
                    Some(port) => self
                        .worker
                        .observe_port_selected(observation, port, selection),
                    None => self.worker.observe_ndarray_selected(
                        native.generation,
                        observation,
                        Some(source),
                        selection,
                    ),
                }
            }
            AdapterRequest::RequestPortObservation { observation, port } => {
                native_node_id(&native, port.source)?;
                self.worker.observe_port(observation, port)
            }
            AdapterRequest::RequestObservation {
                observation,
                kind,
                source,
            } => {
                native_node_id(&native, source)?;
                self.set_observation(native.generation, observation, kind, Some(source))
            }
            AdapterRequest::StopObservation { observation, kind } => {
                self.set_observation(native.generation, observation, kind, None)
            }
            request @ (AdapterRequest::SetProperty { .. }
            | AdapterRequest::InvokeSourceCommand { .. }) => {
                submit_engineering(&self.worker, request, None)
            }
        }
    }
}

impl NativeAdapter {
    fn set_observation(
        &self,
        generation: u64,
        observation: ObservationId,
        kind: ObservationKind,
        source: Option<NodeIdentity>,
    ) -> Result<(), String> {
        match kind {
            ObservationKind::Video => self.worker.observe_video(generation, observation, source),
            ObservationKind::NdArray => {
                self.worker.observe_ndarray(generation, observation, source)
            }
        }
    }
}

/// Reuse native direct-engineering admission without transferring worker ownership.
/// Callers must supply native revisions from this exact worker connection.
pub fn submit_engineering(
    worker: &PipeWireWorker,
    request: AdapterRequest,
    retained: Option<Arc<dyn std::any::Any + Send + Sync>>,
) -> Result<(), String> {
    let native = worker.snapshot();
    match request {
        AdapterRequest::SetProperty {
            request,
            source,
            prop_info_revision,
            base_props_revision,
            info,
            value,
        } => {
            let bytes = prepare_engineering_property(
                &native,
                source,
                prop_info_revision,
                base_props_revision,
                &info.key,
                &value,
            )?;
            if retained.is_some() {
                worker.set_property_retaining(
                    request,
                    source,
                    prop_info_revision,
                    base_props_revision,
                    bytes,
                    retained,
                )
            } else {
                worker.set_property(
                    request,
                    source,
                    prop_info_revision,
                    base_props_revision,
                    bytes,
                )
            }
        }
        AdapterRequest::InvokeSourceCommand {
            request,
            source,
            command,
        } => {
            native_node_id(&native, source)?;
            if retained.is_some() {
                worker.invoke_source_command_retaining(request, source, command, retained)
            } else {
                worker.invoke_source_command(request, source, command)
            }
        }
        _ => Err("Not a direct engineering mutation".into()),
    }
}
/// Resolve trusted current PropInfo; wire/UI metadata cannot grant writability.
pub fn engineering_property_info(
    native: &pipewire_worker::GraphSnapshot,
    source: NodeIdentity,
    info_revision: u64,
    props_revision: u64,
    key: &pipewireao_gui::client::PropertyKey,
) -> Result<pipewireao_gui::client::PropInfoSnapshot, String> {
    let node_id = native_node_id(native, source)?;
    let node = native
        .nodes
        .iter()
        .find(|node| node.id == node_id)
        .ok_or("Engineering source disappeared")?;
    if node.prop_info_revision != info_revision
        || node.props_revision != props_revision
        || node.property_error.is_some()
    {
        return Err("Property draft is based on stale native observations".into());
    }
    let infos = node
        .prop_info
        .iter()
        .map(|(_, bytes)| parse_prop_info(bytes))
        .collect::<Result<Vec<_>, _>>()?;
    let mut matching = infos.into_iter().filter(|info| info.key == *key);
    let info = matching.next().ok_or("Property is no longer advertised")?;
    if matching.next().is_some() {
        return Err("Ambiguous property advertisement".into());
    }
    if !info.writable {
        return Err("Native property is read-only".into());
    }
    Ok(info)
}
pub(crate) fn prepare_engineering_property(
    native: &pipewire_worker::GraphSnapshot,
    source: NodeIdentity,
    info_revision: u64,
    props_revision: u64,
    key: &pipewireao_gui::client::PropertyKey,
    value: &pipewireao_gui::client::PropertyValue,
) -> Result<Vec<u8>, String> {
    let info = engineering_property_info(native, source, info_revision, props_revision, key)?;
    pipewireao_gui::property_editor::validate_property_value(&info, value)?;
    serialize_property(&info, value)
}

fn native_node_id(
    native: &pipewire_worker::GraphSnapshot,
    identity: NodeIdentity,
) -> Result<u32, String> {
    if identity.connection_generation != ConnectionGeneration(native.generation) {
        return Err("request refers to a stale connection generation".into());
    }
    if identity.object_serial.is_none() {
        return Err("source object serial is unavailable".into());
    }
    let node_id = u32::try_from(identity.object_id)
        .map_err(|_| "source object identity is outside the native range".to_owned())?;
    native
        .nodes
        .iter()
        .any(|node| {
            node.id == node_id && NativeAdapter::node_identity(native.generation, node) == identity
        })
        .then_some(node_id)
        .ok_or_else(|| "source is no longer available".to_owned())
}

pub fn raw_snapshot(
    source: NodeIdentity,
    frame: pipewire_worker::NdArrayFrameSnapshot,
    history: Option<Arc<Vec<u8>>>,
) -> NdArrayFrameSnapshot {
    let mut projected = ndarray_snapshot(source, frame);
    if let Some(history) = history {
        // A rejected prefix must never suppress the current measurement.
        let _ = pipewireao_gui::client::ObservationHistory::attach_history(
            &mut projected,
            Arc::unwrap_or_clone(history),
            true,
        );
    }
    projected
}

pub fn ndarray_snapshot(
    source: NodeIdentity,
    frame: pipewire_worker::NdArrayFrameSnapshot,
) -> NdArrayFrameSnapshot {
    NdArrayFrameSnapshot {
        metadata_records: frame.metadata_records,
        trigger_classification: frame.trigger_classification,
        optical_classification: frame.optical_classification,
        acquisition: frame.acquisition,
        source,
        sample_revision: frame.sample_revision,
        header: frame.header,
        native_shape: frame.native_shape,
        native_rank: frame.native_rank,
        rows: frame.rows,
        columns: frame.columns,
        element_type: element_type(frame.element_type),
        layout: ndarray_layout(frame.layout),
        schema: frame.schema,
        bytes: Arc::new(SampleBytes::new(frame.bytes.to_vec())),
    }
}

fn element_type(value: spa::param::format::ElementType) -> NdArrayElementType {
    use spa::param::format::ElementType as Native;
    match value {
        Native::Bool8 => NdArrayElementType::Bool8,
        Native::I8 => NdArrayElementType::I8,
        Native::U8 => NdArrayElementType::U8,
        Native::I16Le => NdArrayElementType::I16Le,
        Native::U16Le => NdArrayElementType::U16Le,
        Native::I32Le => NdArrayElementType::I32Le,
        Native::U32Le => NdArrayElementType::U32Le,
        Native::I64Le => NdArrayElementType::I64Le,
        Native::U64Le => NdArrayElementType::U64Le,
        Native::I128Le => NdArrayElementType::I128Le,
        Native::U128Le => NdArrayElementType::U128Le,
        Native::F32Le => NdArrayElementType::F32Le,
        Native::F64Le => NdArrayElementType::F64Le,
        other => NdArrayElementType::Unsupported(other.as_raw()),
    }
}

fn ndarray_layout(value: spa::param::format::NdArrayLayout) -> NdArrayLayout {
    use spa::param::format::NdArrayLayout as Native;
    match value {
        Native::RowMajor => NdArrayLayout::RowMajor,
        Native::ColumnMajor => NdArrayLayout::ColumnMajor,
        other => NdArrayLayout::Unsupported(other.as_raw()),
    }
}

#[cfg(test)]
#[path = "native_adapter/ndarray_tests.rs"]
mod ndarray_tests;
#[cfg(test)]
#[path = "native_adapter/tests.rs"]
mod tests;

#[cfg(test)]
#[path = "native_adapter/egrabber_tests.rs"]
mod egrabber_tests;

#[cfg(test)]
#[path = "native_adapter/props_tests.rs"]
mod props_tests;

#[cfg(test)]
#[path = "native_adapter/client_info_tests.rs"]
mod client_info_tests;
