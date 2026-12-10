use core::fmt::Debug;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use statengine_core::{
    ActionError, Event, EventOutcome, Listener, ListenerCtx, RegionResult, TransitionMeta,
};
use tracing::{Span, debug_span};

use crate::trace::TraceContext;

/// A `Listener` that emits tracing telemetry and tracks health counters.
#[derive(Clone, Default)]
pub struct Telemetry {
    state: Arc<TelemetryState>,
}

#[derive(Default)]
struct TelemetryState {
    events_received: AtomicU64,
    events_accepted: AtomicU64,
    events_denied: AtomicU64,
    events_deferred: AtomicU64,
    transitions_started: AtomicU64,
    transitions_completed: AtomicU64,
    state_entries: AtomicU64,
    state_exits: AtomicU64,
    action_failures: AtomicU64,
    machines_started: AtomicU64,
    machines_stopped: AtomicU64,
    machines_reset: AtomicU64,
    machines_terminated: AtomicU64,
    last_error: Mutex<Option<String>>,
    spans: Mutex<HashMap<String, Span>>,
    active_spans: Mutex<Vec<(String, Span)>>,
}

/// A point-in-time health and metrics snapshot.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct TelemetryHealth {
    pub events_received: u64,
    pub events_accepted: u64,
    pub events_denied: u64,
    pub events_deferred: u64,
    pub transitions_started: u64,
    pub transitions_completed: u64,
    pub state_entries: u64,
    pub state_exits: u64,
    pub action_failures: u64,
    pub machines_started: u64,
    pub machines_stopped: u64,
    pub machines_reset: u64,
    pub machines_terminated: u64,
    pub last_error: Option<String>,
}

impl Telemetry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns the current counters and the last action failure message.
    pub fn health(&self) -> TelemetryHealth {
        let state = &self.state;
        TelemetryHealth {
            events_received: state.events_received.load(Ordering::Relaxed),
            events_accepted: state.events_accepted.load(Ordering::Relaxed),
            events_denied: state.events_denied.load(Ordering::Relaxed),
            events_deferred: state.events_deferred.load(Ordering::Relaxed),
            transitions_started: state.transitions_started.load(Ordering::Relaxed),
            transitions_completed: state.transitions_completed.load(Ordering::Relaxed),
            state_entries: state.state_entries.load(Ordering::Relaxed),
            state_exits: state.state_exits.load(Ordering::Relaxed),
            action_failures: state.action_failures.load(Ordering::Relaxed),
            machines_started: state.machines_started.load(Ordering::Relaxed),
            machines_stopped: state.machines_stopped.load(Ordering::Relaxed),
            machines_reset: state.machines_reset.load(Ordering::Relaxed),
            machines_terminated: state.machines_terminated.load(Ordering::Relaxed),
            last_error: state.last_error.lock().ok().and_then(|error| error.clone()),
        }
    }

    fn record_error(&self, error: &ActionError) {
        if let Ok(mut last_error) = self.state.last_error.lock() {
            *last_error = Some(error.message().to_string());
        }
    }

    fn take_span(&self, key: &str) -> Option<Span> {
        let span = self
            .state
            .spans
            .lock()
            .ok()
            .and_then(|mut spans| spans.remove(key));
        if let Ok(mut active) = self.state.active_spans.lock()
            && let Some(index) = active.iter().rposition(|(active_key, _)| active_key == key)
        {
            active.remove(index);
        }
        span
    }

    fn current_span(&self) -> Option<Span> {
        self.state
            .active_spans
            .lock()
            .ok()
            .and_then(|active| active.last().map(|(_, span)| span.clone()))
    }
}

impl<Ctx, S, E> Listener<Ctx, S, E> for Telemetry
where
    S: Debug + Send + Sync + 'static,
    E: Event,
{
    fn machine_started(&self, _cx: &Ctx, _out: &mut ListenerCtx<'_, E>) {
        self.state.machines_started.fetch_add(1, Ordering::Relaxed);
        tracing::info!(target: "statengine.machine", "machine started");
    }

    fn machine_stopped(&self, _cx: &Ctx, _out: &mut ListenerCtx<'_, E>) {
        self.state.machines_stopped.fetch_add(1, Ordering::Relaxed);
        tracing::info!(target: "statengine.machine", "machine stopped");
    }

    fn machine_reset(&self, _cx: &Ctx, _out: &mut ListenerCtx<'_, E>) {
        self.state.machines_reset.fetch_add(1, Ordering::Relaxed);
        tracing::info!(target: "statengine.machine", "machine reset");
    }

    fn machine_terminated(&self, _cx: &Ctx, _out: &mut ListenerCtx<'_, E>) {
        self.state
            .machines_terminated
            .fetch_add(1, Ordering::Relaxed);
        tracing::info!(target: "statengine.machine", "machine terminated");
    }

    fn event_received(&self, _cx: &Ctx, _out: &mut ListenerCtx<'_, E>, event: &E) {
        self.state.events_received.fetch_add(1, Ordering::Relaxed);
        tracing::debug!(target: "statengine.event", event = ?event, "event received");
    }

    fn event_accepted(
        &self,
        _cx: &Ctx,
        _out: &mut ListenerCtx<'_, E>,
        event: &E,
        result: &RegionResult<S>,
    ) {
        self.state.events_accepted.fetch_add(1, Ordering::Relaxed);
        tracing::debug!(
            target: "statengine.event",
            event = ?event,
            region = ?result.region,
            "event accepted"
        );
    }

    fn event_denied(
        &self,
        _cx: &Ctx,
        _out: &mut ListenerCtx<'_, E>,
        event: &E,
        result: &RegionResult<S>,
    ) {
        self.state.events_denied.fetch_add(1, Ordering::Relaxed);
        match &result.outcome {
            EventOutcome::Denied { reason } => {
                tracing::warn!(
                    target: "statengine.event",
                    event = ?event,
                    region = ?result.region,
                    reason = ?reason,
                    "event denied"
                );
            }
            _ => {
                tracing::debug!(
                    target: "statengine.event",
                    event = ?event,
                    region = ?result.region,
                    "event not accepted"
                );
            }
        }
    }

    fn event_deferred(&self, _cx: &Ctx, _out: &mut ListenerCtx<'_, E>, event: &E, position: usize) {
        self.state.events_deferred.fetch_add(1, Ordering::Relaxed);
        tracing::debug!(
            target: "statengine.event",
            event = ?event,
            position,
            "event deferred"
        );
    }

    fn transition_started(
        &self,
        _cx: &Ctx,
        _out: &mut ListenerCtx<'_, E>,
        meta: &TransitionMeta<'_, S, E>,
    ) {
        self.state
            .transitions_started
            .fetch_add(1, Ordering::Relaxed);

        let span = match meta.headers.and_then(TraceContext::extract) {
            Some(trace) => debug_span!(
                target: "statengine.transition",
                "statengine.transition",
                from = ?meta.from,
                to = ?meta.to,
                trigger = ?meta.trigger,
                trace_id = %trace.trace_id_hex(),
                parent_span_id = %trace.span_id_hex(),
                sampled = trace.sampled(),
            ),
            None => debug_span!(
                target: "statengine.transition",
                "statengine.transition",
                from = ?meta.from,
                to = ?meta.to,
                trigger = ?meta.trigger,
            ),
        };
        let key = transition_key(meta);
        if let Ok(mut spans) = self.state.spans.lock() {
            spans.insert(key.clone(), span.clone());
        }
        if let Ok(mut active) = self.state.active_spans.lock() {
            active.push((key, span.clone()));
        }
        span.in_scope(|| tracing::debug!(target: "statengine.transition", "transition started"));
    }

    fn transition_completed(
        &self,
        _cx: &Ctx,
        _out: &mut ListenerCtx<'_, E>,
        meta: &TransitionMeta<'_, S, E>,
    ) {
        self.state
            .transitions_completed
            .fetch_add(1, Ordering::Relaxed);

        let key = transition_key(meta);
        if let Some(span) = self.take_span(&key) {
            span.in_scope(
                || tracing::debug!(target: "statengine.transition", "transition completed"),
            );
        } else {
            tracing::debug!(target: "statengine.transition", "transition completed");
        }
    }

    fn state_entered(&self, _cx: &Ctx, _out: &mut ListenerCtx<'_, E>, state: &S) {
        self.state.state_entries.fetch_add(1, Ordering::Relaxed);
        let trace = || tracing::trace!(target: "statengine.state", state = ?state, "state entered");
        match self.current_span() {
            Some(span) => span.in_scope(trace),
            None => trace(),
        }
    }

    fn state_exited(&self, _cx: &Ctx, _out: &mut ListenerCtx<'_, E>, state: &S) {
        self.state.state_exits.fetch_add(1, Ordering::Relaxed);
        let trace = || tracing::trace!(target: "statengine.state", state = ?state, "state exited");
        match self.current_span() {
            Some(span) => span.in_scope(trace),
            None => trace(),
        }
    }

    fn action_failed(
        &self,
        _cx: &Ctx,
        _out: &mut ListenerCtx<'_, E>,
        meta: &TransitionMeta<'_, S, E>,
        error: &ActionError,
    ) {
        self.state.action_failures.fetch_add(1, Ordering::Relaxed);
        self.record_error(error);

        let key = transition_key(meta);
        if let Some(span) = self.take_span(&key) {
            span.in_scope(|| {
                tracing::error!(
                    target: "statengine.action",
                    phase = ?error.phase(),
                    message = error.message(),
                    "action failed"
                )
            });
        } else {
            tracing::error!(
                target: "statengine.action",
                phase = ?error.phase(),
                message = error.message(),
                "action failed"
            );
        }
    }
}

fn transition_key<S: Debug, E: Event>(meta: &TransitionMeta<'_, S, E>) -> String {
    format!("{:?}->{:?}", meta.from, meta.to)
}
