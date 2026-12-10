//! Proptest integration helpers.

pub use proptest;

use std::ops::Range;
use std::time::Duration;

use proptest::prelude::Strategy;

/// Generates millisecond durations from the given range.
pub fn duration_ms(range: Range<u64>) -> impl Strategy<Value = Duration> {
    range.prop_map(Duration::from_millis)
}
