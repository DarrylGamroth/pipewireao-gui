//! Browser-compatible operator-view configuration, client model, and egui
//! panel layer for PipeWireAO.
//!
//! Native PipeWire and desktop-windowing integration lives in the binary
//! adapter and is intentionally absent from this library's dependency graph.

// This library target is an internal package boundary used by the native
// binary and the WebAssembly compile gate, not a published Rust API. The
// maintained architecture and capability documentation lives in README.md.
#![allow(missing_docs)]

#[cfg(test)]
mod schema_tests;
#[cfg(test)]
mod test_ui;

pub mod actuator_layout;
pub mod appearance;
pub mod array_display;
pub mod artifact;
pub mod bridge_pod;
pub mod bridge_properties;
pub mod bridge_protocol;
pub mod browser_adapter;
pub mod browser_rtc;
pub mod browser_transport;
pub mod client;
pub mod clipboard;
pub(crate) mod colormap;
pub mod configuration;
pub mod dm_control;
pub mod engineering;
pub mod event_log;
pub mod export;
pub mod file_transfer;
pub mod filter_graph;
pub mod fits_export;
pub mod fits_inspection;
pub mod graph_panel;
pub mod operator_view;
pub(crate) mod panel;
pub mod panel_actions;
pub mod profiling;
mod property_display;
pub mod property_editor;
#[doc(hidden)]
pub mod property_projection;
pub mod rtc;
pub mod rtc_bridge;
mod scalar_viewport;
pub mod schemas;
pub mod session_bridge;
pub mod settings_search;
pub mod simulated_adapter;
pub mod simulator_settings;
pub mod units;
pub mod view_panel;
pub mod workspace;
pub mod workspace_navigation;
pub mod workstation_menu;

pub mod instrument_snapshot;
pub mod management;
