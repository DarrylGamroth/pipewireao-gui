use super::{
    ConnectionGeneration, GraphSnapshot, LocalRequestId, NdArrayFrameSnapshot, NdArraySelection,
    NodeIdentity, ObservationId, ObservationKind, PortObservation, PropInfoSnapshot, PropertyKey,
    PropertyValue, RequestStage, SampleSnapshot,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SourceCommand {
    StartAcquisition,
    PauseAcquisition,
}

#[derive(Clone, Debug)]
pub enum ClientIntent {
    Profile(Option<crate::profiling::ProfileMode>),
    RequestSelectedObservation {
        observation: ObservationId,
        source: NodeIdentity,
        selection: NdArraySelection,
        port: Option<Box<PortObservation>>,
    },
    RequestPortObservation {
        observation: ObservationId,
        port: Box<PortObservation>,
    },
    RequestObservation {
        observation: ObservationId,
        kind: ObservationKind,
        source: NodeIdentity,
    },
    StopObservation {
        observation: ObservationId,
        kind: ObservationKind,
    },
    UpdatePropertyDraft {
        source: NodeIdentity,
        prop_info_revision: u64,
        base_props_revision: u64,
        key: PropertyKey,
        value: PropertyValue,
    },
    InvokeSourceCommand {
        source: NodeIdentity,
        command: SourceCommand,
    },
    ClearObservations,
}

#[derive(Clone, Debug)]
pub enum AdapterRequest {
    Profile(Option<crate::profiling::ProfileMode>),
    RequestSelectedObservation {
        observation: ObservationId,
        source: NodeIdentity,
        selection: NdArraySelection,
        port: Option<Box<PortObservation>>,
    },
    RequestPortObservation {
        observation: ObservationId,
        port: Box<PortObservation>,
    },
    RequestObservation {
        observation: ObservationId,
        kind: ObservationKind,
        source: NodeIdentity,
    },
    StopObservation {
        observation: ObservationId,
        kind: ObservationKind,
    },
    SetProperty {
        request: LocalRequestId,
        source: NodeIdentity,
        prop_info_revision: u64,
        base_props_revision: u64,
        info: Box<PropInfoSnapshot>,
        value: PropertyValue,
    },
    InvokeSourceCommand {
        request: LocalRequestId,
        source: NodeIdentity,
        command: SourceCommand,
    },
}

impl AdapterRequest {
    pub fn request_id(&self) -> Option<LocalRequestId> {
        match self {
            Self::Profile(_)
            | Self::RequestSelectedObservation { .. }
            | Self::RequestObservation { .. }
            | Self::RequestPortObservation { .. }
            | Self::StopObservation { .. } => None,
            Self::SetProperty { request, .. } | Self::InvokeSourceCommand { request, .. } => {
                Some(*request)
            }
        }
    }
}

#[derive(Clone, Debug)]
pub enum AdapterEvent {
    Profile {
        generation: ConnectionGeneration,
        data: std::sync::Arc<crate::profiling::Profile>,
    },
    Graph {
        generation: ConnectionGeneration,
        revision: u64,
        snapshot: GraphSnapshot,
    },
    Sample {
        generation: ConnectionGeneration,
        sample: SampleSnapshot,
    },
    /// A standalone selected transport sample; it cannot replace the raw source image.
    SelectedSample {
        generation: ConnectionGeneration,
        selection: NdArraySelection,
        frame: NdArrayFrameSnapshot,
    },
    /// One complete group in Source, Slopes, Flux, Validity, optional Summary order.
    NdArrayObservationGroup {
        generation: ConnectionGeneration,
        view_id: String,
        frames: Vec<NdArrayFrameSnapshot>,
    },
    /// Announces group mode or retires its tuple without retiring generic samples.
    NdArrayObservationGroupInvalidated {
        generation: ConnectionGeneration,
        view_id: String,
    },
    /// One transport selection failed; other selections from this source remain valid.
    ObservationSelectionInvalidated {
        generation: ConnectionGeneration,
        source: NodeIdentity,
        kind: ObservationKind,
        selection: NdArraySelection,
        diagnostic: Option<String>,
    },
    /// The worker retired a sample stream while its source may still exist.
    ObservationInvalidated {
        generation: ConnectionGeneration,
        source: NodeIdentity,
        kind: ObservationKind,
        diagnostic: Option<String>,
    },
    RequestStage {
        generation: ConnectionGeneration,
        request: LocalRequestId,
        stage: RequestStage,
    },
    /// Suspend queued edits without changing any already submitted outcome.
    EngineeringAccessRevoked { generation: ConnectionGeneration },
    PropertyRequestsIndeterminate {
        generation: ConnectionGeneration,
        source: NodeIdentity,
        reason: String,
    },
    Disconnected {
        generation: ConnectionGeneration,
        diagnostic: Option<String>,
    },
}

/// Transport support only; verification, operator opt-in and owner permissions still apply.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct AdapterCapabilities {
    pub exact_port_observations: bool,
    pub generic_property_writes: bool,
    pub source_commands: bool,
    pub live_update_rate: bool,
}

impl AdapterCapabilities {
    pub fn check(&self, request: &AdapterRequest) -> Result<(), String> {
        let supported = match request {
            AdapterRequest::RequestPortObservation { .. }
            | AdapterRequest::RequestSelectedObservation { port: Some(_), .. } => {
                self.exact_port_observations
            }
            AdapterRequest::SetProperty { .. } => self.generic_property_writes,
            AdapterRequest::InvokeSourceCommand { .. } => self.source_commands,
            _ => true,
        };
        supported
            .then_some(())
            .ok_or_else(|| "This observation operation is unsupported by the backend".into())
    }
}

/// Submit model requests with the same admission and outcome bookkeeping in every host.
/// Failed observations may produce reconciliation requests; these are drained here too.
pub fn submit_requests(
    model: &mut super::ClientModel,
    mut adapter: Option<&mut dyn ClientAdapter>,
    direct_engineering_access: bool,
    requests: Vec<AdapterRequest>,
) -> Vec<String> {
    let mut pending = std::collections::VecDeque::from(requests);
    let mut errors = Vec::new();
    while let Some(request) = pending.pop_front() {
        let result = if !direct_engineering_access
            && matches!(
                request,
                AdapterRequest::SetProperty { .. } | AdapterRequest::InvokeSourceCommand { .. }
            ) {
            Err("Direct engineering access is disabled".to_owned())
        } else {
            adapter
                .as_mut()
                .ok_or_else(|| "Client adapter is disconnected".to_owned())
                .and_then(|adapter| {
                    adapter.capabilities().check(&request)?;
                    adapter.submit(request.clone())
                })
        };
        match result {
            Ok(()) => model.adapter_submission_succeeded(&request),
            Err(error) => {
                errors.push(error.clone());
                pending.extend(model.adapter_submission_failed(&request, error));
            }
        }
    }
    errors
}

/// Owned metadata interests and verified RTC presentation supplied by the host.
/// Enabling the projection does not authorize generic PipeWire writes.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct AdapterConfiguration {
    pub selected_inspector: Option<NodeIdentity>,
    pub rtc_control_graphs: Vec<String>,
    pub rtc_controls_enabled: bool,
}

pub trait ClientAdapter {
    fn capabilities(&self) -> AdapterCapabilities {
        AdapterCapabilities::default()
    }

    fn configure(&mut self, configuration: AdapterConfiguration) -> Result<(), String> {
        if configuration == AdapterConfiguration::default() {
            Ok(())
        } else {
            Err("observer metadata configuration is unsupported".into())
        }
    }

    fn set_update_rate(&mut self, _update_rate: std::time::Duration) -> Result<(), String> {
        Err("live observer cadence changes are unsupported".into())
    }

    fn poll(&mut self) -> Vec<AdapterEvent>;
    fn submit(&mut self, request: AdapterRequest) -> Result<(), String>;
}

#[cfg(test)]
mod tests {
    use super::*;

    struct MinimalAdapter;
    impl ClientAdapter for MinimalAdapter {
        fn poll(&mut self) -> Vec<AdapterEvent> {
            Vec::new()
        }
        fn submit(&mut self, _request: AdapterRequest) -> Result<(), String> {
            Ok(())
        }
    }

    #[test]
    fn unspecified_support_is_conservative_and_configuration_is_not_silently_ignored() {
        let mut adapter = MinimalAdapter;
        assert_eq!(adapter.capabilities(), AdapterCapabilities::default());
        assert!(adapter.configure(AdapterConfiguration::default()).is_ok());
        assert!(
            adapter
                .configure(AdapterConfiguration {
                    rtc_controls_enabled: true,
                    ..Default::default()
                })
                .is_err()
        );
        assert!(
            adapter
                .set_update_rate(std::time::Duration::from_millis(50))
                .is_err()
        );
    }
}
