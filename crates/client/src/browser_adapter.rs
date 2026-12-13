//! Read-only browser transport and bounded, target-neutral bridge projections.
//!
//! Native generations are socket-local. Only the caller's local generation is
//! exposed to the client model; a sample socket must freshly verify its source.

#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
mod admission;
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
mod assembly;
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
mod controls;
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
mod events;
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
mod freshness;
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
mod groups;
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
mod projection;
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
mod recovery;
#[cfg(target_arch = "wasm32")]
mod socket;
#[cfg(target_arch = "wasm32")]
pub use socket::BrowserAdapter;

#[cfg(test)]
mod tests;

/// Whether the adapter has acknowledged access or still awaits Enable(true).
#[cfg_attr(not(any(test, target_arch = "wasm32")), allow(dead_code))]
pub(crate) fn engineering_access_requested(
    enabled: bool,
    pending: Option<&crate::engineering::Request>,
) -> bool {
    enabled || matches!(pending, Some(crate::engineering::Request::Enable(true)))
}
