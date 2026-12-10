use std::time::Instant;

use statengine_core::Clock;

/// A clock backed by tokio's timer, so paused-time tests stay consistent with
/// the driver's `sleep_until` calls.
#[derive(Debug, Default, Clone, Copy)]
pub struct TokioClock;

impl Clock for TokioClock {
    fn now(&self) -> Instant {
        tokio::time::Instant::now().into_std()
    }
}
