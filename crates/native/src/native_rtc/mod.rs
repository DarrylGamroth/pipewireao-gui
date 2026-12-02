//! GUI-owned native WirePlumber session client, outside the shared/WASM model.
//!
//! Relocated from pipewireao-rtc; provenance and native contract conformance are
//! recorded in docs/NATIVE_RTC_CLIENT.md. These internal modules retain complete
//! v1 value/record helpers, including test-only server encoders.
#![allow(dead_code, missing_docs)]
#![deny(unsafe_code)]

mod connection;
pub mod control;
pub mod session;

pub use control::types::{
    ExecutionGroupState, LifecycleState, LiveGraphStatus, NdArrayParameterValue,
    ParameterGeneration, PropertyGeneration, ScalarValue,
};
