//! Shared RTC adapter boundary. Support never grants mutation authority.

use super::{RtcCommand, RtcEvent, RtcRequest, RtcSelectedSession, RtcSessionEntry};
use crate::client::NodeIdentity;

/// Operation classes implemented by a backend, independent of current access.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RtcCapabilities {
    pub discovery: bool,
    pub session_selection: bool,
    pub enablement: bool,
    pub lifecycle: bool,
    pub scalar_properties: bool,
    pub artifacts: bool,
    /// Accepts owned vectors; native hosts instead prepare a parameter artifact.
    pub dm_offset_vectors: bool,
    pub configuration_management: bool,
    pub simulator_settings: bool,
}

impl RtcCapabilities {
    pub const NATIVE: Self = Self {
        discovery: true,
        session_selection: true,
        enablement: false,
        lifecycle: true,
        scalar_properties: true,
        artifacts: true,
        dm_offset_vectors: false,
        configuration_management: true,
        simulator_settings: true,
    };
    pub const BRIDGE: Self = Self {
        discovery: false,
        session_selection: false,
        enablement: true,
        lifecycle: false,
        scalar_properties: true,
        artifacts: false,
        dm_offset_vectors: true,
        configuration_management: false,
        simulator_settings: false,
    };

    /// Full-profile RTC workflows; management support is negotiated separately.
    pub const BRIDGE_FULL: Self = Self {
        lifecycle: true,
        artifacts: true,
        ..Self::BRIDGE
    };

    /// Reject unsupported operations before any transport submission.
    pub fn check(&self, request: &RtcAdapterRequest) -> Result<(), String> {
        let supported = match request {
            RtcAdapterRequest::Enable(_) => self.enablement,
            RtcAdapterRequest::DmOffset { .. } => self.dm_offset_vectors,
            RtcAdapterRequest::Command(request) => match &request.command {
                RtcCommand::SessionStart
                | RtcCommand::SessionStop
                | RtcCommand::StartGroup { .. }
                | RtcCommand::StopGroup { .. }
                | RtcCommand::Reset => self.lifecycle,
                RtcCommand::PropertiesSet { .. } => self.scalar_properties,
                RtcCommand::Parameter { .. } => self.artifacts,
                _ => true,
            },
        };
        supported
            .then_some(())
            .ok_or_else(|| "This RTC operation is unsupported by the backend".into())
    }
}

/// Owned operations, excluding transport envelopes and host filesystem resources.
#[derive(Clone, Debug, PartialEq)]
pub enum RtcAdapterRequest {
    Enable(bool),
    Command(RtcRequest),
    DmOffset {
        settings: Option<Box<crate::dm_control::ShapeSettings>>,
        request: RtcRequest,
        view_id: String,
        source: NodeIdentity,
        values: Vec<f32>,
    },
}

/// Verified attachment and operation results, without wire correlation envelopes.
#[derive(Clone, Debug, PartialEq)]
pub enum RtcAdapterEvent {
    Selected {
        generation: u64,
        session: RtcSelectedSession,
    },
    SelectionFailed {
        generation: u64,
        entry: RtcSessionEntry,
    },
    Enabled(bool),
    Rtc(RtcEvent),
    Rejected(String),
}

/// One attached backend. Construction and discovery remain host-specific.
pub trait RtcAdapter {
    /// A retained native resource or a host-issued prepared artifact handle.
    type Artifact;

    fn capabilities(&self) -> RtcCapabilities;
    fn busy(&self) -> bool;
    /// Send once; errors mean the operation was not submitted.
    fn submit(
        &mut self,
        request: RtcAdapterRequest,
        artifact: Option<Self::Artifact>,
    ) -> Result<(), String>;
    /// Drain a bounded owned batch. An error retires the transport without replay.
    fn poll(&mut self) -> Result<Vec<RtcAdapterEvent>, String>;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn command(command: RtcCommand) -> RtcAdapterRequest {
        RtcAdapterRequest::Command(RtcRequest {
            id: "one".into(),
            generation: 1,
            session_id: None,
            command,
        })
    }

    #[test]
    fn profiles_keep_unsupported_operations_out_of_the_transport() {
        let native = RtcCapabilities::NATIVE;
        let bridge = RtcCapabilities::BRIDGE;
        assert!(native.check(&command(RtcCommand::SessionStart)).is_ok());
        assert!(bridge.check(&command(RtcCommand::SessionStart)).is_err());
        assert!(native.check(&RtcAdapterRequest::Enable(true)).is_err());
        assert!(bridge.check(&RtcAdapterRequest::Enable(true)).is_ok());
        assert!(bridge.check(&command(RtcCommand::Status)).is_ok());
        assert!(
            bridge
                .check(&command(RtcCommand::PropertiesSet {
                    graph: "rtc".into(),
                    values: Default::default()
                }))
                .is_ok()
        );
        assert!(
            bridge
                .check(&command(RtcCommand::Parameter {
                    graph: "rtc".into(),
                    parameter: "dm".into(),
                    element_type: "Float32".into(),
                    dimensions: vec![1],
                    schema: "offset".into(),
                    path: "/tmp/forbidden".into()
                }))
                .is_err()
        );
        assert!(
            !bridge.configuration_management && !bridge.simulator_settings && !bridge.artifacts
        );
        assert!(native.configuration_management && native.simulator_settings && native.artifacts);
    }
}
