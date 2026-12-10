//! Tokio adapters for `statengine`.
//!
//! The core engine stays synchronous; this crate drives timers on a tokio
//! runtime, exposes an async machine handle, and wraps the sync service in an
//! async-friendly facade.

pub mod activity;
pub mod clock;
pub mod distributed;
pub mod driver;
pub mod service;

pub use activity::StateActivities;
pub use clock::TokioClock;
pub use distributed::{AsyncDistributedLease, AsyncDistributedService};
pub use driver::{DriverError, TokioMachine};
pub use service::{AsyncMachineLease, AsyncStateMachineService};
