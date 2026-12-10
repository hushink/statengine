use crate::behavior::ActionError;
use crate::context::TransitionMeta;
use crate::event::{Event, EventEnvelope, EventQueue};
use crate::result::RegionResult;

/// Capability handle passed to listeners.
///
/// Listeners observe the machine through `&Ctx` and may only enqueue follow-up
/// events; they cannot mutate the context or send recursively.
pub struct ListenerCtx<'a, E: Event> {
    queue: &'a mut EventQueue<E>,
}

impl<'a, E: Event> ListenerCtx<'a, E> {
    pub(crate) fn new(queue: &'a mut EventQueue<E>) -> Self {
        Self { queue }
    }

    /// Queues a follow-up event for the current run-to-completion step.
    pub fn enqueue(&mut self, event: E) {
        self.queue.push(EventEnvelope::new(event));
    }
}

/// Observes machine activity without influencing it.
///
/// Every method has a no-op default, so implementors only override the hooks
/// they care about. Listeners receive the user context read-only.
pub trait Listener<Ctx, S, E: Event>: Send + Sync + 'static {
    fn machine_started(&self, _cx: &Ctx, _out: &mut ListenerCtx<'_, E>) {}

    fn machine_stopped(&self, _cx: &Ctx, _out: &mut ListenerCtx<'_, E>) {}

    fn machine_reset(&self, _cx: &Ctx, _out: &mut ListenerCtx<'_, E>) {}

    fn machine_terminated(&self, _cx: &Ctx, _out: &mut ListenerCtx<'_, E>) {}

    fn event_received(&self, _cx: &Ctx, _out: &mut ListenerCtx<'_, E>, _event: &E) {}

    fn event_accepted(
        &self,
        _cx: &Ctx,
        _out: &mut ListenerCtx<'_, E>,
        _event: &E,
        _result: &RegionResult<S>,
    ) {
    }

    fn event_denied(
        &self,
        _cx: &Ctx,
        _out: &mut ListenerCtx<'_, E>,
        _event: &E,
        _result: &RegionResult<S>,
    ) {
    }

    fn event_deferred(
        &self,
        _cx: &Ctx,
        _out: &mut ListenerCtx<'_, E>,
        _event: &E,
        _position: usize,
    ) {
    }

    fn transition_started(
        &self,
        _cx: &Ctx,
        _out: &mut ListenerCtx<'_, E>,
        _meta: &TransitionMeta<'_, S, E>,
    ) {
    }

    fn transition_completed(
        &self,
        _cx: &Ctx,
        _out: &mut ListenerCtx<'_, E>,
        _meta: &TransitionMeta<'_, S, E>,
    ) {
    }

    fn state_entered(&self, _cx: &Ctx, _out: &mut ListenerCtx<'_, E>, _state: &S) {}

    fn state_exited(&self, _cx: &Ctx, _out: &mut ListenerCtx<'_, E>, _state: &S) {}

    fn action_failed(
        &self,
        _cx: &Ctx,
        _out: &mut ListenerCtx<'_, E>,
        _meta: &TransitionMeta<'_, S, E>,
        _error: &ActionError,
    ) {
    }
}

/// Controlled hook that can observe and veto event processing.
///
/// Interceptors run in registration order. Returning `false` from
/// [`Interceptor::before_event`] blocks the event without running any
/// transition and reports [`crate::DeniedReason::InterceptorBlocked`].
pub trait Interceptor<Ctx, S, E: Event>: Send + Sync + 'static {
    /// Called before an event is processed. Return `false` to block it.
    fn before_event(&self, _cx: &Ctx, _event: &E) -> bool {
        true
    }

    /// Called after an event finished its run-to-completion step.
    fn after_event(&self, _cx: &Ctx, _event: &E, _results: &[RegionResult<S>]) {}

    /// Called when an action fails and after any transition-level `on_error`
    /// action has run.
    fn on_error(&self, _cx: &Ctx, _meta: &TransitionMeta<'_, S, E>, _error: &ActionError) {}

    fn before_start(&self, _cx: &Ctx) {}

    fn after_start(&self, _cx: &Ctx) {}

    fn before_stop(&self, _cx: &Ctx) {}

    fn after_stop(&self, _cx: &Ctx) {}

    /// Called after a machine was restored from a snapshot.
    fn on_restore(&self, _cx: &Ctx) {}
}
