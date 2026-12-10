use core::time::Duration;

use crate::compat::*;
use crate::configuration::{Configuration, RegionKey, TransitionId};
use crate::event::{Event, EventEnvelope};
use crate::lifecycle::LifecycleState;
use crate::model::ModelFingerprint;
use crate::persistence::MachineId;

/// Version of the snapshot data format.
pub const SNAPSHOT_FORMAT_VERSION: u32 = 1;

/// A complete, restorable view of a machine at one point in time.
///
/// The snapshot deliberately excludes models, listeners, interceptors, and
/// pending event-queue entries. Persisters stamp the revision they assign with
/// [`MachineSnapshot::with_revision`].
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(
    feature = "serde",
    serde(bound(
        serialize = "Ctx: serde::Serialize, S: serde::Serialize + Eq + core::hash::Hash, E: serde::Serialize",
        deserialize = "Ctx: serde::Deserialize<'de>, S: serde::Deserialize<'de> + Eq + core::hash::Hash, E: serde::Deserialize<'de>"
    ))
)]
#[derive(Debug, Clone)]
pub struct MachineSnapshot<Ctx, S, E: Event> {
    pub(crate) format_version: u32,
    pub(crate) model_fingerprint: ModelFingerprint,
    pub(crate) machine_id: MachineId,
    pub(crate) revision: u64,
    pub(crate) lifecycle: LifecycleState,
    pub(crate) configuration: Configuration<S>,
    pub(crate) history: HashMap<RegionKey<S>, S>,
    pub(crate) deferred: Vec<EventEnvelope<E>>,
    pub(crate) context: Ctx,
    pub(crate) timers: Vec<TimerSnapshot<S>>,
    #[cfg_attr(feature = "serde", serde(default = "default_event_queue_capacity"))]
    pub(crate) event_queue_capacity: usize,
    #[cfg_attr(feature = "serde", serde(default = "default_deferred_queue_capacity"))]
    pub(crate) deferred_queue_capacity: usize,
}

#[cfg(feature = "serde")]
fn default_event_queue_capacity() -> usize {
    crate::DEFAULT_EVENT_QUEUE_CAPACITY
}

#[cfg(feature = "serde")]
fn default_deferred_queue_capacity() -> usize {
    crate::DEFAULT_DEFERRED_QUEUE_CAPACITY
}

impl<Ctx, S, E: Event> MachineSnapshot<Ctx, S, E> {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        format_version: u32,
        model_fingerprint: ModelFingerprint,
        machine_id: MachineId,
        revision: u64,
        lifecycle: LifecycleState,
        configuration: Configuration<S>,
        history: HashMap<RegionKey<S>, S>,
        deferred: Vec<EventEnvelope<E>>,
        context: Ctx,
        timers: Vec<TimerSnapshot<S>>,
        event_queue_capacity: usize,
        deferred_queue_capacity: usize,
    ) -> Self {
        Self {
            format_version,
            model_fingerprint,
            machine_id,
            revision,
            lifecycle,
            configuration,
            history,
            deferred,
            context,
            timers,
            event_queue_capacity,
            deferred_queue_capacity,
        }
    }

    pub fn format_version(&self) -> u32 {
        self.format_version
    }

    pub fn model_fingerprint(&self) -> ModelFingerprint {
        self.model_fingerprint
    }

    pub fn machine_id(&self) -> &MachineId {
        &self.machine_id
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn lifecycle(&self) -> LifecycleState {
        self.lifecycle
    }

    pub fn configuration(&self) -> &Configuration<S> {
        &self.configuration
    }

    pub fn history(&self) -> &HashMap<RegionKey<S>, S> {
        &self.history
    }

    pub fn deferred(&self) -> &[EventEnvelope<E>] {
        &self.deferred
    }

    pub fn context(&self) -> &Ctx {
        &self.context
    }

    pub fn timers(&self) -> &[TimerSnapshot<S>] {
        &self.timers
    }

    /// Capacity of the follow-up event queue.
    pub fn event_queue_capacity(&self) -> usize {
        self.event_queue_capacity
    }

    /// Capacity of the deferred-event queue.
    pub fn deferred_queue_capacity(&self) -> usize {
        self.deferred_queue_capacity
    }

    /// Stamps the revision assigned by a persister.
    pub fn with_revision(mut self, revision: u64) -> Self {
        self.revision = revision;
        self
    }

    /// Overrides the format version, for migration tooling.
    pub fn with_format_version(mut self, format_version: u32) -> Self {
        self.format_version = format_version;
        self
    }
}

/// A timer captured as remaining time rather than an absolute deadline.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimerSnapshot<S> {
    pub(crate) transition: TransitionId,
    pub(crate) source: S,
    pub(crate) remaining: Duration,
    pub(crate) period: Option<Duration>,
}

impl<S> TimerSnapshot<S> {
    pub(crate) fn new(
        transition: TransitionId,
        source: S,
        remaining: Duration,
        period: Option<Duration>,
    ) -> Self {
        Self {
            transition,
            source,
            remaining,
            period,
        }
    }

    pub fn transition(&self) -> TransitionId {
        self.transition
    }

    pub fn source(&self) -> &S {
        &self.source
    }

    pub fn remaining(&self) -> Duration {
        self.remaining
    }

    pub fn period(&self) -> Option<Duration> {
        self.period
    }
}
