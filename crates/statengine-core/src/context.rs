use core::fmt::Debug;

use crate::behavior::{ActionError, ActionPhase};
use crate::event::{Event, EventEnvelope, EventQueue, HeaderMap};
use crate::model::TransitionDef;

/// What caused a transition to be selected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum TriggerKind {
    Event,
    Timer,
    Initial,
    Completion,
}

/// Immutable information shared by guards, actions, and listeners.
#[derive(Debug)]
pub struct TransitionMeta<'a, S, E: Event> {
    pub event: Option<&'a E>,
    pub headers: Option<&'a HeaderMap>,
    pub from: &'a S,
    pub to: Option<&'a S>,
    pub transition: Option<&'a TransitionDef<S, E::Key>>,
    pub trigger: TriggerKind,
}

impl<S, E: Event> Clone for TransitionMeta<'_, S, E> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<S, E: Event> Copy for TransitionMeta<'_, S, E> {}

/// Read-only context passed to guards.
#[derive(Debug)]
pub struct GuardCtx<'a, S, E: Event> {
    pub meta: TransitionMeta<'a, S, E>,
}

/// Context passed to actions.
///
/// Actions may enqueue follow-up events, but they cannot access the machine
/// directly. This keeps run-to-completion deterministic.
pub struct ActionCtx<'a, S, E: Event> {
    pub meta: TransitionMeta<'a, S, E>,
    pub phase: ActionPhase,
    error: Option<&'a ActionError>,
    queue: &'a mut EventQueue<E>,
}

impl<'a, S, E: Event> ActionCtx<'a, S, E> {
    pub(crate) fn new(
        meta: TransitionMeta<'a, S, E>,
        phase: ActionPhase,
        error: Option<&'a ActionError>,
        queue: &'a mut EventQueue<E>,
    ) -> Self {
        Self {
            meta,
            phase,
            error,
            queue,
        }
    }

    /// The failure being handled when this is an `on_error` action.
    pub fn error(&self) -> Option<&ActionError> {
        self.error
    }

    /// Queues a follow-up event. It is processed after the current event's
    /// run-to-completion step completes.
    pub fn enqueue(&mut self, event: E) {
        self.queue.push(EventEnvelope::new(event));
    }
}
