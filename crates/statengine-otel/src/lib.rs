//! Telemetry for `statengine`.
//!
//! [`Telemetry`] is a [`statengine_core::Listener`] that emits `tracing`
//! events/spans and maintains health counters. Exporting to OpenTelemetry is
//! done by bridging `tracing` through the usual OpenTelemetry subscriber.

pub mod telemetry;
pub mod trace;

pub use telemetry::{Telemetry, TelemetryHealth};
pub use trace::{TraceContext, TraceError};
