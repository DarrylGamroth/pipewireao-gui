//! Native backend and WebSocket server for the PipeWireAO GUI.

mod assets;
mod async_service;
pub mod backend;
mod configuration;
mod engineering;
mod files;
mod instrument;
#[cfg(test)]
#[path = "../../../tests/fixtures/operator_view_limits.rs"]
mod limit_fixture;
mod management;
pub mod module_args;
mod observation;
mod rtc;
pub mod server;
pub mod service;
mod sessions;
mod wire;

#[cfg(test)]
use pipewireao_gui::{bridge_pod, bridge_properties, bridge_protocol, client};
use pipewireao_gui_native::{
    artifact_loader, artifact_reader, configuration_service, native_adapter, native_property,
    native_rtc, pipewire_worker, rtc_adapter,
};
