//! Single-bot benchmark admission, stop policy and independent shutdown evidence.
pub mod persistence_witness;
mod qualification;
mod stops;
mod supervised;
pub use qualification::{Qualification, admission, telemetry, telemetry_status};
pub use stops::{Stops, TelemetryTail};
pub use supervised::{NativeHost, SupervisedNative};

#[cfg(test)]
pub(crate) mod tests;
