//! Discovery and client-side native WirePlumber session transport.
pub mod client;
pub mod discovery;
pub mod protocol;
pub mod replies;
pub mod requests;
pub mod transport;

#[cfg(test)]
#[path = "tests/fixtures.rs"]
mod fixtures;
