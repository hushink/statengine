use core::fmt;

use smallvec::SmallVec;

use crate::behavior::ActionError;
use crate::configuration::{Configuration, RegionKey, TransitionId};

/// What to do when an action fails.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum ActionFailurePolicy {
    /// Keep the source configuration (or no configuration change for an
    /// internal transition) and report the failure.
    #[default]
    Abort,
    /// Commit the target configuration anyway and report the failure.
    FailForward,
}

/// Which transition wins when parent and child states are both active.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum TransitionConflictPolicy {
    /// A transition from a deeper source state wins.
    #[default]
    Child,
    /// A transition from a shallower source state wins.
    Parent,
}

/// Why an event was denied.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum DeniedReason {
    NoMatchingTransition,
    GuardsRejected,
    AuthorizationDenied,
    InterceptorBlocked,
    DeferredQueueFull,
}

/// The outcome of processing one event in one region.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum EventOutcome<S> {
    Accepted {
        transitions: SmallVec<[TransitionId; 8]>,
        configuration: Configuration<S>,
    },
    Denied {
        reason: DeniedReason,
    },
    Deferred {
        position: usize,
    },
    Failed {
        error: ActionError,
    },
}

/// The outcome of one event in one region.
#[derive(Debug, Clone)]
pub struct RegionResult<S> {
    pub region: RegionKey<S>,
    pub outcome: EventOutcome<S>,
}

/// The result of one call to `send`.
///
/// `results` describes the event that was sent; `follow_ups` describes events
/// enqueued by actions during the same run-to-completion pass.
#[derive(Debug, Clone)]
pub struct SendReport<S> {
    results: SmallVec<[RegionResult<S>; 8]>,
    follow_ups: SmallVec<[RegionResult<S>; 8]>,
}

impl<S> SendReport<S> {
    pub(crate) fn new(
        results: SmallVec<[RegionResult<S>; 8]>,
        follow_ups: SmallVec<[RegionResult<S>; 8]>,
    ) -> Self {
        Self {
            results,
            follow_ups,
        }
    }

    pub fn results(&self) -> &[RegionResult<S>] {
        &self.results
    }

    pub fn follow_ups(&self) -> &[RegionResult<S>] {
        &self.follow_ups
    }

    /// Convenience accessor for the single-region case.
    pub fn outcome(&self) -> Option<&EventOutcome<S>> {
        self.results.first().map(|result| &result.outcome)
    }

    /// Returns the first action failure, including follow-up events.
    pub fn ensure_ok(&self) -> Result<(), &ActionError> {
        for result in self.results.iter().chain(self.follow_ups.iter()) {
            if let EventOutcome::Failed { error } = &result.outcome {
                return Err(error);
            }
        }
        Ok(())
    }
}

/// A fatal error that prevents an event from being processed at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum SendError {
    NotRunning,
    Terminated,
    EventQueueFull,
    InternalInvariant,
}

impl fmt::Display for SendError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self {
            Self::NotRunning => "state machine is not running",
            Self::Terminated => "state machine is terminated",
            Self::EventQueueFull => "state machine event queue is full",
            Self::InternalInvariant => "state machine internal invariant was violated",
        };
        f.write_str(message)
    }
}

impl core::error::Error for SendError {}
