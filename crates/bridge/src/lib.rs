// Native bridge implementation owned by the loadable module and its tests.

// Native code stays out of the portable/WASM library and the thin executable.
#[path = "engineering.rs"]
mod engineering;
pub mod module_args;
#[cfg(test)]
use pipewireao_gui::{bridge_pod, bridge_properties, bridge_protocol, client};
use pipewireao_gui_native::native_adapter;
use pipewireao_gui_native::native_property;
use pipewireao_gui_native::pipewire_worker;

use pipewireao_gui_native::artifact_reader;
#[path = "assets.rs"]
mod assets;
#[path = "configuration.rs"]
mod configuration;
#[path = "files.rs"]
mod files;
#[path = "instrument.rs"]
mod instrument;
use pipewireao_gui_native::native_rtc;

use pipewireao_gui_native::artifact_loader;
use pipewireao_gui_native::configuration_service;
#[path = "management.rs"]
mod management;
#[path = "rtc.rs"]
mod rtc;
use pipewireao_gui_native::rtc_adapter;

#[path = "observation.rs"]
mod observation;
#[path = "server.rs"]
pub mod server;
#[path = "sessions.rs"]
mod sessions;
#[path = "wire.rs"]
mod wire;

#[path = "service.rs"]
pub mod service;

#[path = "transport.rs"]
mod transport;

mod async_service;
/// Typed native operations and owned observations for independent protocol modules.
pub mod backend;
mod pod_controls;
