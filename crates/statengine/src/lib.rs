//! Single-crate facade for `statengine`.
//!
//! Depend on this crate to get the core engine, the chart macros, and the
//! optional adapters behind feature flags. The underlying `statengine-*`
//! crates remain implementation details.
//!
//! # Features
//!
//! - `std` (default): standard clock, default constructors, service layer
//! - `no_std`: `no_std` + `alloc` core (disable default features)
//! - `macros` (default): `statemachine!` and `#[derive(Event)]`
//! - `serde`: snapshots, `FilePersister`, `ExtendedState`
//! - `test`: `TestHarness`, `TestPlan`, virtual clock
//! - `test-trybuild`: `test` plus the `trybuild` re-export
//! - `test-proptest`: `test` plus the `proptest` re-export
//! - `tokio`: timer driver, async service, async activities
//! - `otel`: tracing metrics and W3C trace context propagation
//! - `auth`: authorizer hooks
//! - `scxml`: SCXML / Mermaid / DOT import and export
//! - `compose`: runtime submachine hosting
//! - `journal`: event journal and replay
//! - `distributed`: ensembles, leases, distributed service
//! - `distributed-redis`: `distributed` plus the Redis-backed ensemble
//! - `distributed-etcd`: `distributed` plus the etcd-backed ensemble
//! - `persist-redb`: embedded redb snapshot persistence
//! - `persist-redis`: Redis snapshot persistence
//! - `persist-mysql`: MySQL snapshot persistence
//! - `persist-postgres`: PostgreSQL snapshot persistence
//! - `persist-mongodb`: MongoDB snapshot persistence
//! - `typestate`: typestate facade
//! - `full`: all of the above (except the `test-*` extras)
//!
//! The core API is re-exported at the crate root, so `statengine::StateMachine`
//! and `statengine::Event` work directly. Optional crates are exposed as
//! modules named after the adapter, e.g. `statengine::tokio::TokioMachine` or
//! `statengine::serde::FilePersister`.
//!
//! # Example
//!
//! ```ignore
//! // Cargo.toml: statengine = { version = "0.0.1", features = ["tokio", "serde"] }
//! use statengine::{CompiledModel, StateMachine};
//! ```
//!
//! For `no_std` targets, disable default features and enable `no_std`:
//!
//! ```text
//! // Cargo.toml: statengine = { version = "0.0.1", default-features = false, features = ["no_std", "macros"] }
//! ```

#![cfg_attr(not(feature = "std"), no_std)]

/// The core engine crate, kept as a re-export so macros can resolve it.
pub use statengine_core as core;
pub use statengine_core::*;

#[cfg(feature = "macros")]
pub use statengine_macros as macros;
#[cfg(feature = "macros")]
pub use statengine_macros::{Event, statemachine};

#[cfg(feature = "serde")]
pub use statengine_serde as serde;

#[cfg(feature = "test")]
pub use statengine_test as test;

#[cfg(feature = "tokio")]
pub use statengine_tokio as tokio;

#[cfg(feature = "otel")]
pub use statengine_otel as otel;

#[cfg(feature = "auth")]
pub use statengine_auth as auth;

#[cfg(feature = "scxml")]
pub use statengine_scxml as scxml;

#[cfg(feature = "compose")]
pub use statengine_compose as compose;

#[cfg(feature = "journal")]
pub use statengine_journal as journal;

#[cfg(feature = "distributed")]
pub use statengine_distributed as distributed;

#[cfg(feature = "persist-redb")]
pub use statengine_persist_redb as persist_redb;

#[cfg(feature = "persist-redis")]
pub use statengine_persist_redis as persist_redis;

#[cfg(feature = "persist-mysql")]
pub use statengine_persist_mysql as persist_mysql;

#[cfg(feature = "persist-postgres")]
pub use statengine_persist_postgres as persist_postgres;

#[cfg(feature = "persist-mongodb")]
pub use statengine_persist_mongodb as persist_mongodb;

#[cfg(feature = "typestate")]
pub use statengine_typestate as typestate;
