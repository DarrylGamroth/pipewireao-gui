//! Native PipeWire observation, RTC sessions and host services.
#![allow(missing_docs)]

use pipewireao_gui::schemas;

pub mod artifact_loader;
pub mod artifact_reader;
pub mod configuration_service;
pub mod layout_store;
pub mod native_adapter;
pub mod native_property;
pub mod native_rtc;
pub mod pipewire_worker;
pub mod rtc_adapter;
pub mod rtc_session;
pub mod satellite_spots;

#[cfg(test)]
#[path = "../../client/src/test_ui.rs"]
mod test_ui;

/// Repository assets used by native regression fixtures.
#[cfg(test)]
pub(crate) fn repository_root() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}
