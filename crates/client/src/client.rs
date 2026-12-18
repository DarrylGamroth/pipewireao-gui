//! Transport-neutral snapshots, intents, adapter events, and deterministic reduction.

mod adapter;
mod graph;
mod history;
mod model;
mod ndarray_channels;
mod observation;
mod port_observation;
mod property;
mod sample;
pub(crate) use history::HistoryWindow;
pub use history::{HistoryReader, ObservationHistory};
mod snapshot;

/// Default GUI observer cadence; independent of the scientific sample rate.
pub const DEFAULT_OBSERVATION_UPDATE_RATE: std::time::Duration =
    std::time::Duration::from_millis(33);

pub use adapter::{
    AdapterCapabilities, AdapterConfiguration, AdapterEvent, AdapterRequest, ClientAdapter,
    ClientIntent, SourceCommand, submit_requests,
};
pub use graph::{
    ClientInfoSnapshot, ConnectionGeneration, ConnectionStatus, GraphSnapshot, LinkSnapshot,
    NodeIdentity, NodeSnapshot, PortDirection, PortSnapshot, SourceMatchCriteria,
};
pub use model::ClientModel;
pub use ndarray_channels::{
    ChannelDescription, MAX_NDARRAY_CHANNELS_BYTES, NDARRAY_CHANNELS_PROPERTY, NdArrayChannels,
    NdArrayPlanes,
};
pub use observation::{
    NdArraySelection, ObservationId, ObservationKind, ObservationSnapshot, ObservationState,
    ViewBinding,
};
pub use port_observation::PortObservation;
pub use property::{
    DraftSubmissionState, EnumerationChoice, FloatConstraint, FloatStorage, IntegerConstraint,
    IntegerStorage, LocalRequestId, ObservedPropertyValue, PropInfoSnapshot, PropertyDraft,
    PropertyKey, PropertyRequestSnapshot, PropertyRole, PropertyShape, PropertySnapshot,
    PropertyValue, PropertyVisibility, PropsObservation, PropsObservationKind, RequestStage,
    SourceCommandRequestSnapshot, SourceControlObservation, SourceControlSnapshot,
};
pub use sample::{
    MAX_NDARRAY_DIMENSIONS, NDARRAY_OBSERVATION_GROUP_ROLES, NdArrayElementType,
    NdArrayFrameSnapshot, NdArrayLayout, NdArrayObservationGroup, SHACK_HARTMANN_PRODUCT_ROLES,
    SampleAcquisition, SampleBytes, SampleClock, SampleHeader, SampleMetadataRecord,
    SampleSnapshot, SampleTiming, VideoFrameSnapshot, VideoPixelFormat,
    ndarray_observation_group_roles, validate_sample_metadata_records,
};
pub use snapshot::ClientSnapshot;

#[cfg(test)]
pub(crate) mod tests;

pub use crate::operator_view::{OpticalClassification, TriggerClassification, TriggerState};

#[cfg(test)]
mod optical_tests;
