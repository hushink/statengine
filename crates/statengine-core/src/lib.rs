//! Core state machine engine for `statengine`.
//!
//! The crate is `no_std` compatible with `alloc` when the `std` feature is
//! disabled and the `no_std` feature is enabled. The default `std` feature
//! provides `StdClock` and the service layer.
//!
//! M1 provides the immutable compiled model, the state-centric builder, and
//! build-time structural validation. M2 adds synchronous run-to-completion
//! event processing, guards, actions, and action failure policies.

#![cfg_attr(not(feature = "std"), no_std)]

extern crate alloc;

pub(crate) mod compat;

pub mod authorizer;
pub mod behavior;
pub mod builder;
pub mod clock;
pub mod configuration;
pub mod context;
pub mod editor;
pub mod error;
pub mod event;
pub mod factory;
pub mod lifecycle;
pub mod listener;
pub mod model;
pub mod persistence;
pub mod result;
pub mod runtime;
#[cfg(feature = "std")]
pub mod service;
pub mod snapshot;
pub mod timer;

pub use authorizer::Authorizer;
pub use behavior::{Action, ActionError, ActionPhase, Guard};
pub use builder::{
    ChoiceConfig, CompositeConfig, ForkConfig, JoinConfig, MachineBuilder, MultiSourceConfig,
    RegionConfig, StateConfig, TransitionBuilder,
};
pub use clock::Clock;
#[cfg(feature = "std")]
pub use clock::StdClock;
pub use configuration::{Configuration, RegionId, RegionKey, TransitionId};
pub use context::{ActionCtx, GuardCtx, TransitionMeta, TriggerKind};
pub use editor::{ModelEditor, ModelReplaceError};
pub use error::{BuildError, IssueCode, IssueLocation, ModelIssue, Severity};
pub use event::{DEFAULT_EVENT_QUEUE_CAPACITY, Event, EventEnvelope, HeaderMap, HeaderValue};
pub use factory::{FactoryError, MachineFactory};
pub use lifecycle::{LifecycleState, StartError};
pub use listener::{Interceptor, Listener, ListenerCtx};
pub use model::{
    CompiledModel, HistoryKind, ModelFingerprint, PseudoStateKind, RegionDef, StateDef,
    TimerTrigger, TransitionDef, TransitionKind,
};
pub use persistence::{
    InMemoryPersister, MachineId, PersistError, PersistenceMode, Persister, RestoreError,
};
pub use result::{
    ActionFailurePolicy, DeniedReason, EventOutcome, RegionResult, SendError, SendReport,
    TransitionConflictPolicy,
};
pub use runtime::{DEFAULT_DEFERRED_QUEUE_CAPACITY, StateMachine};
#[cfg(feature = "std")]
pub use service::{MachineLease, ServiceError, StateMachineService};
pub use snapshot::{MachineSnapshot, SNAPSHOT_FORMAT_VERSION, TimerSnapshot};
pub use timer::TimerPolicy;
