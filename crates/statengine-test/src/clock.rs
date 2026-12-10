use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use statengine_core::Clock;

/// A manually advanced clock for deterministic timer tests.
#[derive(Clone)]
pub struct VirtualClock {
    now: Arc<Mutex<Instant>>,
}

impl VirtualClock {
    pub fn new() -> Self {
        Self {
            now: Arc::new(Mutex::new(Instant::now())),
        }
    }

    pub fn at(now: Instant) -> Self {
        Self {
            now: Arc::new(Mutex::new(now)),
        }
    }

    pub fn instant(&self) -> Instant {
        *self.now.lock().expect("virtual clock mutex poisoned")
    }

    /// Moves time forward without polling any machine.
    pub fn advance(&self, duration: Duration) {
        *self.now.lock().expect("virtual clock mutex poisoned") += duration;
    }
}

impl Default for VirtualClock {
    fn default() -> Self {
        Self::new()
    }
}

impl Clock for VirtualClock {
    fn now(&self) -> Instant {
        self.instant()
    }
}
