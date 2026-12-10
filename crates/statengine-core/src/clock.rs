/// Time source used by timer triggers.
///
/// Tests can inject a manual clock; `std` builds can use `StdClock`.
pub trait Clock: Send + Sync {
    fn now(&self) -> Instant;
}

impl Clock for crate::compat::Arc<dyn Clock> {
    fn now(&self) -> Instant {
        self.as_ref().now()
    }
}

#[cfg(feature = "std")]
pub use std::time::Instant;

/// A monotonic instant for `no_std` builds.
///
/// It is a duration since an arbitrary origin chosen by the clock provider.
#[cfg(not(feature = "std"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Instant(core::time::Duration);

#[cfg(not(feature = "std"))]
impl Instant {
    /// Creates an instant from a duration since the clock's origin.
    pub const fn from_duration(duration: core::time::Duration) -> Self {
        Self(duration)
    }

    /// Duration since `earlier`, saturating at zero.
    pub fn saturating_duration_since(&self, earlier: Instant) -> core::time::Duration {
        self.0.saturating_sub(earlier.0)
    }
}

#[cfg(not(feature = "std"))]
impl core::ops::Add<core::time::Duration> for Instant {
    type Output = Instant;

    fn add(self, rhs: core::time::Duration) -> Self::Output {
        Instant(self.0.saturating_add(rhs))
    }
}

/// The default monotonic clock.
#[cfg(feature = "std")]
#[derive(Debug, Default, Clone, Copy)]
pub struct StdClock;

#[cfg(feature = "std")]
impl Clock for StdClock {
    fn now(&self) -> Instant {
        Instant::now()
    }
}
