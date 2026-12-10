//! `std` / `alloc` compatibility shims.
//!
//! With the `std` feature (default) these resolve to `std` items. Without it,
//! the crate uses `alloc` plus `hashbrown` for `HashMap`/`HashSet`.

#[cfg(not(feature = "std"))]
pub(crate) use alloc::boxed::Box;
#[cfg(feature = "std")]
pub(crate) use std::boxed::Box;

#[cfg(not(feature = "std"))]
pub(crate) use alloc::collections::VecDeque;
#[cfg(feature = "std")]
pub(crate) use std::collections::VecDeque;

#[cfg(not(feature = "std"))]
pub(crate) use hashbrown::{HashMap, HashSet};
#[cfg(feature = "std")]
pub(crate) use std::collections::{HashMap, HashSet};

#[cfg(not(feature = "std"))]
pub(crate) use alloc::format;
#[cfg(feature = "std")]
pub(crate) use std::format;

#[cfg(not(feature = "std"))]
pub(crate) use alloc::string::{String, ToString};
#[cfg(feature = "std")]
pub(crate) use std::string::{String, ToString};

#[cfg(not(feature = "std"))]
pub(crate) use alloc::sync::Arc;
#[cfg(feature = "std")]
pub(crate) use std::sync::Arc;

#[cfg(not(feature = "std"))]
pub(crate) use alloc::vec;
#[cfg(feature = "std")]
pub(crate) use std::vec;

#[cfg(not(feature = "std"))]
pub(crate) use alloc::vec::Vec;
#[cfg(feature = "std")]
pub(crate) use std::vec::Vec;

/// Deterministic FNV-1a hasher used for model fingerprints.
///
/// It deliberately does not depend on `std`'s `DefaultHasher` so fingerprints
/// are identical on `std` and `no_std` builds.
pub(crate) struct StableHasher(u64);

impl StableHasher {
    pub(crate) fn new() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }
}

impl core::hash::Hasher for StableHasher {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.0 ^= u64::from(*byte);
            self.0 = self.0.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
}
