use core::fmt::Debug;
use core::hash::Hash;
use core::time::Duration;

use smallvec::{SmallVec, smallvec};

use crate::authorizer::Authorizer;
use crate::behavior::{ActionError, ActionPhase, ActionRef, TransitionBehavior};
#[cfg(feature = "std")]
use crate::clock::StdClock;
use crate::clock::{Clock, Instant};
use crate::compat::*;
use crate::configuration::{Configuration, RegionKey, TransitionId};
use crate::context::{ActionCtx, GuardCtx, TransitionMeta, TriggerKind};
use crate::editor::ModelReplaceError;
use crate::event::{Event, EventEnvelope, EventQueue, HeaderMap};
use crate::lifecycle::{LifecycleState, StartError};
use crate::listener::{Interceptor, Listener, ListenerCtx};
use crate::model::{
    CompiledModel, HistoryDef, HistoryKind, PseudoStateDef, TimerKind, TransitionDef,
    TransitionKind,
};
use crate::persistence::{MachineId, PersistError, PersistenceMode, Persister, RestoreError};
use crate::result::{
    ActionFailurePolicy, DeniedReason, EventOutcome, RegionResult, SendError, SendReport,
    TransitionConflictPolicy,
};
use crate::snapshot::{MachineSnapshot, SNAPSHOT_FORMAT_VERSION, TimerSnapshot};
use crate::timer::TimerPolicy;

/// Default capacity of the deferred-event queue.
pub const DEFAULT_DEFERRED_QUEUE_CAPACITY: usize = 1024;

type StateList<S> = SmallVec<[S; 8]>;
type TransitionPlan<S> = (Configuration<S>, StateList<S>, StateList<S>);

/// A single-owner runtime state machine.
///
/// The machine owns its user context and processes events synchronously with
/// run-to-completion semantics.
pub struct StateMachine<Ctx: 'static, S: 'static, E: Event> {
    model: Arc<CompiledModel<Ctx, S, E>>,
    ctx: Ctx,
    configuration: Configuration<S>,
    event_queue: EventQueue<E>,
    policy: ActionFailurePolicy,
    conflict_policy: TransitionConflictPolicy,
    terminated: bool,
    history: HashMap<RegionKey<S>, S>,
    deferred: VecDeque<EventEnvelope<E>>,
    deferred_capacity: usize,
    clock: Box<dyn Clock>,
    timers: Vec<ActiveTimer<S>>,
    suspended_timers: Vec<TimerSnapshot<S>>,
    lifecycle: LifecycleState,
    listeners: Vec<Arc<dyn Listener<Ctx, S, E>>>,
    interceptors: Vec<Arc<dyn Interceptor<Ctx, S, E>>>,
    revision: u64,
    persistence: Option<PersistenceState<Ctx, S, E>>,
    authorizer: Option<Arc<dyn Authorizer<Ctx, S, E>>>,
    timer_policy: TimerPolicy,
}

struct PersistenceState<Ctx, S, E: Event> {
    machine_id: MachineId,
    persister: Box<dyn Persister<Ctx, S, E>>,
    mode: PersistenceMode,
    clone_ctx: Arc<dyn Fn(&Ctx) -> Ctx + Send + Sync>,
    event_queue_capacity: usize,
    deferred_queue_capacity: usize,
}

#[derive(Clone)]
struct ActiveTimer<S> {
    transition: usize,
    source: S,
    deadline: Instant,
    period: Option<Duration>,
}

struct Hooks<'a, Ctx: 'static, S: 'static, E: Event> {
    listeners: &'a [Arc<dyn Listener<Ctx, S, E>>],
    interceptors: &'a [Arc<dyn Interceptor<Ctx, S, E>>],
}

fn notify_event_received<Ctx: 'static, S: 'static, E: Event>(
    hooks: &Hooks<'_, Ctx, S, E>,
    cx: &Ctx,
    queue: &mut EventQueue<E>,
    event: &E,
) {
    let mut out = ListenerCtx::new(queue);
    for listener in hooks.listeners {
        listener.event_received(cx, &mut out, event);
    }
}

fn notify_event_outcomes<Ctx: 'static, S: 'static, E: Event>(
    hooks: &Hooks<'_, Ctx, S, E>,
    cx: &Ctx,
    queue: &mut EventQueue<E>,
    event: &E,
    results: &[RegionResult<S>],
) {
    let mut out = ListenerCtx::new(queue);
    for result in results {
        match &result.outcome {
            EventOutcome::Accepted { .. } => {
                for listener in hooks.listeners {
                    listener.event_accepted(cx, &mut out, event, result);
                }
            }
            EventOutcome::Denied { .. } => {
                for listener in hooks.listeners {
                    listener.event_denied(cx, &mut out, event, result);
                }
            }
            EventOutcome::Deferred { position } => {
                for listener in hooks.listeners {
                    listener.event_deferred(cx, &mut out, event, *position);
                }
            }
            EventOutcome::Failed { .. } => {}
        }
    }
}

fn notify_transition_started<Ctx: 'static, S: 'static, E: Event>(
    hooks: &Hooks<'_, Ctx, S, E>,
    cx: &Ctx,
    queue: &mut EventQueue<E>,
    meta: &TransitionMeta<'_, S, E>,
) {
    let mut out = ListenerCtx::new(queue);
    for listener in hooks.listeners {
        listener.transition_started(cx, &mut out, meta);
    }
}

fn notify_transition_completed<Ctx: 'static, S: 'static, E: Event>(
    hooks: &Hooks<'_, Ctx, S, E>,
    cx: &Ctx,
    queue: &mut EventQueue<E>,
    meta: &TransitionMeta<'_, S, E>,
) {
    let mut out = ListenerCtx::new(queue);
    for listener in hooks.listeners {
        listener.transition_completed(cx, &mut out, meta);
    }
}

fn notify_state_entered<Ctx: 'static, S: 'static, E: Event>(
    hooks: &Hooks<'_, Ctx, S, E>,
    cx: &Ctx,
    queue: &mut EventQueue<E>,
    state: &S,
) {
    let mut out = ListenerCtx::new(queue);
    for listener in hooks.listeners {
        listener.state_entered(cx, &mut out, state);
    }
}

fn notify_state_exited<Ctx: 'static, S: 'static, E: Event>(
    hooks: &Hooks<'_, Ctx, S, E>,
    cx: &Ctx,
    queue: &mut EventQueue<E>,
    state: &S,
) {
    let mut out = ListenerCtx::new(queue);
    for listener in hooks.listeners {
        listener.state_exited(cx, &mut out, state);
    }
}

fn notify_action_failed<Ctx: 'static, S: 'static, E: Event>(
    hooks: &Hooks<'_, Ctx, S, E>,
    cx: &Ctx,
    queue: &mut EventQueue<E>,
    meta: &TransitionMeta<'_, S, E>,
    error: &ActionError,
) {
    for interceptor in hooks.interceptors {
        interceptor.on_error(cx, meta, error);
    }
    let mut out = ListenerCtx::new(queue);
    for listener in hooks.listeners {
        listener.action_failed(cx, &mut out, meta, error);
    }
}

fn notify_machine_started<Ctx: 'static, S: 'static, E: Event>(
    hooks: &Hooks<'_, Ctx, S, E>,
    cx: &Ctx,
    queue: &mut EventQueue<E>,
) {
    let mut out = ListenerCtx::new(queue);
    for listener in hooks.listeners {
        listener.machine_started(cx, &mut out);
    }
}

fn notify_machine_stopped<Ctx: 'static, S: 'static, E: Event>(
    hooks: &Hooks<'_, Ctx, S, E>,
    cx: &Ctx,
    queue: &mut EventQueue<E>,
) {
    let mut out = ListenerCtx::new(queue);
    for listener in hooks.listeners {
        listener.machine_stopped(cx, &mut out);
    }
}

fn notify_machine_reset<Ctx: 'static, S: 'static, E: Event>(
    hooks: &Hooks<'_, Ctx, S, E>,
    cx: &Ctx,
    queue: &mut EventQueue<E>,
) {
    let mut out = ListenerCtx::new(queue);
    for listener in hooks.listeners {
        listener.machine_reset(cx, &mut out);
    }
}

fn notify_machine_terminated<Ctx: 'static, S: 'static, E: Event>(
    hooks: &Hooks<'_, Ctx, S, E>,
    cx: &Ctx,
    queue: &mut EventQueue<E>,
) {
    let mut out = ListenerCtx::new(queue);
    for listener in hooks.listeners {
        listener.machine_terminated(cx, &mut out);
    }
}

impl<Ctx, S, E> StateMachine<Ctx, S, E>
where
    Ctx: Send + 'static,
    S: Clone + Eq + Hash + Debug + Send + Sync + 'static,
    E: Event,
{
    /// Creates a machine whose initial configuration is fully entered.
    #[cfg(feature = "std")]
    pub fn new(model: CompiledModel<Ctx, S, E>, ctx: Ctx) -> Self {
        Self::new_shared(Arc::new(model), ctx)
    }

    /// Creates a machine from an already shared compiled model.
    #[cfg(feature = "std")]
    pub fn new_shared(model: Arc<CompiledModel<Ctx, S, E>>, ctx: Ctx) -> Self {
        Self::new_shared_with_clock(model, ctx, StdClock)
    }

    /// Creates a machine with an injected clock.
    pub fn new_with_clock<C>(model: CompiledModel<Ctx, S, E>, ctx: Ctx, clock: C) -> Self
    where
        C: Clock + 'static,
    {
        Self::new_shared_with_clock(Arc::new(model), ctx, clock)
    }

    /// Creates a machine from a shared model with an injected clock.
    pub fn new_shared_with_clock<C>(
        model: Arc<CompiledModel<Ctx, S, E>>,
        ctx: Ctx,
        clock: C,
    ) -> Self
    where
        C: Clock + 'static,
    {
        let configuration = model.initial_configuration();
        let mut machine = Self {
            model,
            ctx,
            configuration,
            event_queue: EventQueue::new(),
            policy: ActionFailurePolicy::Abort,
            conflict_policy: TransitionConflictPolicy::Child,
            terminated: false,
            history: HashMap::new(),
            deferred: VecDeque::new(),
            deferred_capacity: DEFAULT_DEFERRED_QUEUE_CAPACITY,
            clock: Box::new(clock),
            timers: Vec::new(),
            suspended_timers: Vec::new(),
            lifecycle: LifecycleState::Running,
            listeners: Vec::new(),
            interceptors: Vec::new(),
            revision: 0,
            persistence: None,
            authorizer: None,
            timer_policy: TimerPolicy::SkipMissed,
        };
        machine.rearm_all_timers();
        machine
    }

    /// Creates an uninitialized machine. Call [`Self::start`] to enter the
    /// initial configuration and run initial actions.
    #[cfg(feature = "std")]
    pub fn uninitialized(model: CompiledModel<Ctx, S, E>, ctx: Ctx) -> Self {
        Self::uninitialized_shared(Arc::new(model), ctx)
    }

    /// Creates an uninitialized machine from an already shared compiled model.
    #[cfg(feature = "std")]
    pub fn uninitialized_shared(model: Arc<CompiledModel<Ctx, S, E>>, ctx: Ctx) -> Self {
        Self::uninitialized_shared_with_clock(model, ctx, StdClock)
    }

    /// Creates an uninitialized machine with an injected clock.
    pub fn uninitialized_with_clock<C>(model: CompiledModel<Ctx, S, E>, ctx: Ctx, clock: C) -> Self
    where
        C: Clock + 'static,
    {
        Self::uninitialized_shared_with_clock(Arc::new(model), ctx, clock)
    }

    /// Creates an uninitialized machine from a shared model with a clock.
    pub fn uninitialized_shared_with_clock<C>(
        model: Arc<CompiledModel<Ctx, S, E>>,
        ctx: Ctx,
        clock: C,
    ) -> Self
    where
        C: Clock + 'static,
    {
        Self {
            model,
            ctx,
            configuration: Configuration::empty(),
            event_queue: EventQueue::new(),
            policy: ActionFailurePolicy::Abort,
            conflict_policy: TransitionConflictPolicy::Child,
            terminated: false,
            history: HashMap::new(),
            deferred: VecDeque::new(),
            deferred_capacity: DEFAULT_DEFERRED_QUEUE_CAPACITY,
            clock: Box::new(clock),
            timers: Vec::new(),
            suspended_timers: Vec::new(),
            lifecycle: LifecycleState::Uninitialized,
            listeners: Vec::new(),
            interceptors: Vec::new(),
            revision: 0,
            persistence: None,
            authorizer: None,
            timer_policy: TimerPolicy::SkipMissed,
        }
    }

    pub fn lifecycle(&self) -> LifecycleState {
        self.lifecycle
    }

    pub fn is_running(&self) -> bool {
        self.lifecycle == LifecycleState::Running
    }

    pub fn is_stopped(&self) -> bool {
        self.lifecycle == LifecycleState::Stopped
    }

    /// Starts or resumes the machine.
    pub fn start(&mut self) -> Result<(), StartError> {
        match self.lifecycle {
            LifecycleState::Running => Err(StartError::AlreadyRunning),
            LifecycleState::Terminated => Err(StartError::Terminated),
            LifecycleState::Stopped => {
                for interceptor in &self.interceptors {
                    interceptor.before_start(&self.ctx);
                }
                self.lifecycle = LifecycleState::Running;
                self.terminated = false;
                self.resume_suspended_timers();
                for interceptor in &self.interceptors {
                    interceptor.after_start(&self.ctx);
                }
                let hooks = Hooks {
                    listeners: &self.listeners,
                    interceptors: &self.interceptors,
                };
                notify_machine_started(&hooks, &self.ctx, &mut self.event_queue);
                Ok(())
            }
            LifecycleState::Uninitialized => {
                let configuration = {
                    let hooks = Hooks {
                        listeners: &self.listeners,
                        interceptors: &self.interceptors,
                    };
                    for interceptor in hooks.interceptors {
                        interceptor.before_start(&self.ctx);
                    }
                    initialize_machine(&self.model, &mut self.ctx, &mut self.event_queue, &hooks)
                }
                .map_err(StartError::Action)?;

                self.configuration = configuration;
                self.terminated = false;
                self.lifecycle = LifecycleState::Running;
                self.rearm_all_timers();

                let join_results = {
                    let hooks = Hooks {
                        listeners: &self.listeners,
                        interceptors: &self.interceptors,
                    };
                    fire_joins(
                        &self.model,
                        &mut self.ctx,
                        &mut self.event_queue,
                        &mut self.configuration,
                        self.policy,
                        &mut self.terminated,
                        &mut self.history,
                        &mut self.timers,
                        self.clock.as_ref(),
                        &hooks,
                        &self.deferred,
                        &mut self.persistence,
                        &mut self.revision,
                        self.lifecycle,
                        self.authorizer.as_deref(),
                    )
                };
                if self.policy == ActionFailurePolicy::Abort
                    && let Some(error) =
                        join_results
                            .iter()
                            .find_map(|result| match &result.outcome {
                                EventOutcome::Failed { error } => Some(error.clone()),
                                _ => None,
                            })
                {
                    self.configuration = Configuration::empty();
                    self.history.clear();
                    self.deferred.clear();
                    self.event_queue.clear();
                    self.timers.clear();
                    self.suspended_timers.clear();
                    self.lifecycle = LifecycleState::Uninitialized;
                    self.terminated = false;
                    return Err(StartError::Action(error));
                }

                if self
                    .persistence
                    .as_ref()
                    .is_some_and(|persistence| persistence.mode == PersistenceMode::CommitHook)
                    && let Err(error) = self.save()
                {
                    self.configuration = Configuration::empty();
                    self.history.clear();
                    self.deferred.clear();
                    self.event_queue.clear();
                    self.timers.clear();
                    self.lifecycle = LifecycleState::Uninitialized;
                    self.terminated = false;
                    return Err(StartError::Action(persistence_action_error(error)));
                }

                for interceptor in &self.interceptors {
                    interceptor.after_start(&self.ctx);
                }
                let hooks = Hooks {
                    listeners: &self.listeners,
                    interceptors: &self.interceptors,
                };
                notify_machine_started(&hooks, &self.ctx, &mut self.event_queue);
                Ok(())
            }
        }
    }

    /// Stops event processing and cancels timers. Configuration and history
    /// are retained so `start` can resume.
    pub fn stop(&mut self) {
        if self.lifecycle == LifecycleState::Running {
            for interceptor in &self.interceptors {
                interceptor.before_stop(&self.ctx);
            }
            self.lifecycle = LifecycleState::Stopped;
            let now = self.clock.now();
            self.suspended_timers = active_timer_snapshots(&self.timers, now);
            self.timers.clear();
            for interceptor in &self.interceptors {
                interceptor.after_stop(&self.ctx);
            }
            let hooks = Hooks {
                listeners: &self.listeners,
                interceptors: &self.interceptors,
            };
            notify_machine_stopped(&hooks, &self.ctx, &mut self.event_queue);
        }
    }

    /// Returns the machine to `Uninitialized`, clearing runtime state but
    /// keeping the user context.
    pub fn reset(&mut self) {
        self.lifecycle = LifecycleState::Uninitialized;
        self.terminated = false;
        self.configuration = Configuration::empty();
        self.history.clear();
        self.deferred.clear();
        self.event_queue.clear();
        self.timers.clear();
        self.suspended_timers.clear();

        let hooks = Hooks {
            listeners: &self.listeners,
            interceptors: &self.interceptors,
        };
        notify_machine_reset(&hooks, &self.ctx, &mut self.event_queue);
    }

    /// Registers a listener that observes subsequent activity.
    pub fn add_listener<L>(&mut self, listener: L)
    where
        L: Listener<Ctx, S, E>,
    {
        self.listeners.push(Arc::new(listener));
    }

    /// Consumes the machine and registers a listener.
    pub fn with_listener<L>(mut self, listener: L) -> Self
    where
        L: Listener<Ctx, S, E>,
    {
        self.add_listener(listener);
        self
    }

    pub(crate) fn add_listener_arc(&mut self, listener: Arc<dyn Listener<Ctx, S, E>>) {
        self.listeners.push(listener);
    }

    pub(crate) fn add_interceptor_arc(&mut self, interceptor: Arc<dyn Interceptor<Ctx, S, E>>) {
        self.interceptors.push(interceptor);
    }

    /// Registers an interceptor that can observe and veto events.
    pub fn add_interceptor<I>(&mut self, interceptor: I)
    where
        I: Interceptor<Ctx, S, E>,
    {
        self.interceptors.push(Arc::new(interceptor));
    }

    /// Consumes the machine and registers an interceptor.
    pub fn with_interceptor<I>(mut self, interceptor: I) -> Self
    where
        I: Interceptor<Ctx, S, E>,
    {
        self.add_interceptor(interceptor);
        self
    }

    /// Replaces the follow-up event queue with one of the given capacity.
    pub fn with_event_queue_capacity(mut self, capacity: usize) -> Self {
        self.event_queue = EventQueue::with_capacity(capacity);
        if let Some(persistence) = &mut self.persistence {
            persistence.event_queue_capacity = capacity;
        }
        self
    }

    /// Sets the deferred-event queue capacity. Deferrals are rejected when the
    /// queue is full.
    pub fn with_deferred_queue_capacity(mut self, capacity: usize) -> Self {
        self.deferred_capacity = capacity;
        if let Some(persistence) = &mut self.persistence {
            persistence.deferred_queue_capacity = capacity;
        }
        self
    }

    /// Attaches an authorization policy for events and selected transitions.
    pub fn with_authorizer<A>(mut self, authorizer: A) -> Self
    where
        A: Authorizer<Ctx, S, E>,
    {
        self.authorizer = Some(Arc::new(authorizer));
        self
    }

    /// Attaches a persister and selects when snapshots are written.
    pub fn with_persistence<P>(
        mut self,
        machine_id: MachineId,
        persister: P,
        mode: PersistenceMode,
    ) -> Self
    where
        P: Persister<Ctx, S, E>,
        Ctx: Clone,
    {
        self.persistence = Some(PersistenceState {
            machine_id,
            persister: Box::new(persister),
            mode,
            clone_ctx: Arc::new(|ctx: &Ctx| ctx.clone()),
            event_queue_capacity: self.event_queue.capacity(),
            deferred_queue_capacity: self.deferred_capacity,
        });
        self
    }

    /// Saves the current state through the configured persister.
    pub fn save(&mut self) -> Result<u64, PersistError> {
        let event_queue_capacity = self.event_queue.capacity();
        let deferred_queue_capacity = self.deferred_capacity;
        let timers = self.timer_snapshots();
        let Some(persistence) = &mut self.persistence else {
            return Err(PersistError::NotConfigured);
        };
        let context = (persistence.clone_ctx)(&self.ctx);
        let snapshot = build_snapshot(
            &self.model,
            &self.configuration,
            &self.history,
            &self.deferred,
            timers,
            context,
            persistence.machine_id.clone(),
            self.revision,
            self.lifecycle,
            event_queue_capacity,
            deferred_queue_capacity,
        );
        let revision =
            persistence
                .persister
                .save(&persistence.machine_id, self.revision, snapshot)?;
        self.revision = revision;
        Ok(revision)
    }

    /// Resets the machine and replaces the user context.
    pub fn reset_with(&mut self, ctx: Ctx) {
        self.ctx = ctx;
        self.reset();
    }

    /// Replaces the clock and re-arms timers for the current configuration.
    pub fn with_clock<C>(mut self, clock: C) -> Self
    where
        C: Clock + 'static,
    {
        self.clock = Box::new(clock);
        match self.lifecycle {
            LifecycleState::Running => self.rearm_all_timers(),
            LifecycleState::Stopped => self.timers.clear(),
            LifecycleState::Uninitialized | LifecycleState::Terminated => {
                self.timers.clear();
            }
        }
        self
    }

    /// Captures the current lifecycle, configuration, history, deferred
    /// events, context, and remaining timer durations.
    pub fn snapshot(&self, machine_id: MachineId) -> MachineSnapshot<Ctx, S, E>
    where
        Ctx: Clone,
    {
        build_snapshot(
            &self.model,
            &self.configuration,
            &self.history,
            &self.deferred,
            self.timer_snapshots(),
            self.ctx.clone(),
            machine_id,
            self.revision,
            self.lifecycle,
            self.event_queue.capacity(),
            self.deferred_capacity,
        )
    }

    /// The last revision assigned by a persister, or zero.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Restores a machine from a snapshot using the standard clock.
    #[cfg(feature = "std")]
    pub fn restore(
        model: CompiledModel<Ctx, S, E>,
        snapshot: MachineSnapshot<Ctx, S, E>,
    ) -> Result<Self, RestoreError> {
        Self::restore_with_clock(model, snapshot, StdClock)
    }

    /// Restores a machine from a snapshot and re-arms timers on `clock`.
    pub fn restore_with_clock<C>(
        model: CompiledModel<Ctx, S, E>,
        snapshot: MachineSnapshot<Ctx, S, E>,
        clock: C,
    ) -> Result<Self, RestoreError>
    where
        C: Clock + 'static,
    {
        Self::restore_shared_with_clock(Arc::new(model), snapshot, clock)
    }

    /// Restores a machine from an already shared compiled model.
    pub fn restore_shared_with_clock<C>(
        model: Arc<CompiledModel<Ctx, S, E>>,
        snapshot: MachineSnapshot<Ctx, S, E>,
        clock: C,
    ) -> Result<Self, RestoreError>
    where
        C: Clock + 'static,
    {
        if snapshot.format_version != SNAPSHOT_FORMAT_VERSION {
            return Err(RestoreError::FormatVersion {
                expected: SNAPSHOT_FORMAT_VERSION,
                actual: snapshot.format_version,
            });
        }

        let expected = model.fingerprint();
        if snapshot.model_fingerprint != expected {
            return Err(RestoreError::ModelFingerprint {
                expected,
                actual: snapshot.model_fingerprint,
            });
        }

        let now = clock.now();
        let lifecycle = snapshot.lifecycle;
        let (timers, suspended_timers) = if lifecycle == LifecycleState::Stopped {
            (Vec::new(), snapshot.timers)
        } else {
            let timers = snapshot
                .timers
                .iter()
                .map(|timer| ActiveTimer {
                    transition: timer.transition.get(),
                    source: timer.source.clone(),
                    deadline: now + timer.remaining,
                    period: timer.period,
                })
                .collect();
            (timers, Vec::new())
        };
        let terminated = lifecycle == LifecycleState::Terminated;

        Ok(Self {
            model,
            ctx: snapshot.context,
            configuration: snapshot.configuration,
            event_queue: EventQueue::with_capacity(snapshot.event_queue_capacity),
            policy: ActionFailurePolicy::Abort,
            conflict_policy: TransitionConflictPolicy::Child,
            terminated,
            history: snapshot.history,
            deferred: snapshot.deferred.into(),
            deferred_capacity: snapshot.deferred_queue_capacity,
            clock: Box::new(clock),
            timers,
            suspended_timers,
            lifecycle,
            listeners: Vec::new(),
            interceptors: Vec::new(),
            revision: snapshot.revision,
            persistence: None,
            authorizer: None,
            timer_policy: TimerPolicy::SkipMissed,
        })
    }

    fn rearm_all_timers(&mut self) {
        self.timers.clear();
        let now = self.clock.now();
        let states: Vec<S> = self.configuration.active_states().cloned().collect();
        for state in states {
            arm_timers_for_state(&self.model, &mut self.timers, &state, now);
        }
    }

    fn resume_suspended_timers(&mut self) {
        let now = self.clock.now();
        self.timers = self
            .suspended_timers
            .drain(..)
            .map(|timer| ActiveTimer {
                transition: timer.transition.get(),
                source: timer.source.clone(),
                deadline: now + timer.remaining,
                period: timer.period,
            })
            .collect();
    }

    fn timer_snapshots(&self) -> Vec<TimerSnapshot<S>> {
        if self.lifecycle == LifecycleState::Stopped {
            self.suspended_timers.clone()
        } else {
            active_timer_snapshots(&self.timers, self.clock.now())
        }
    }

    /// The earliest armed timer deadline, if any.
    pub fn next_deadline(&self) -> Option<Instant> {
        self.timers.iter().map(|timer| timer.deadline).min()
    }

    /// Processes all timers whose deadline is due according to the clock.
    ///
    /// Timer actions can enqueue events, but this method processes only timers
    /// and joins; callers that enqueue events inside timer actions should drain
    /// the machine through a subsequent `send`.
    pub fn poll_timers(&mut self) -> Result<SendReport<S>, SendError> {
        match self.lifecycle {
            LifecycleState::Running => {}
            LifecycleState::Stopped | LifecycleState::Uninitialized => {
                return Err(SendError::NotRunning);
            }
            LifecycleState::Terminated => return Err(SendError::Terminated),
        }

        let now = self.clock.now();
        let timer_policy = self.timer_policy;
        let mut due = Vec::new();
        let mut index = 0;
        while index < self.timers.len() {
            if self.timers[index].deadline <= now {
                due.push(self.timers.remove(index));
            } else {
                index += 1;
            }
        }
        due.sort_by_key(|timer| (timer.deadline, timer.transition));

        let Self {
            model,
            ctx,
            configuration,
            event_queue,
            policy,
            terminated,
            history,
            deferred,
            clock,
            timers,
            lifecycle,
            listeners,
            interceptors,
            persistence,
            revision,
            authorizer,
            ..
        } = self;
        let hooks = Hooks {
            listeners,
            interceptors,
        };

        let mut results = SmallVec::new();

        for timer in due {
            if *terminated {
                timers.clear();
                break;
            }
            if !configuration.is_active(&timer.source) {
                continue;
            }

            let transition = &model.transitions()[timer.transition];
            let behavior = model.transition_behavior(timer.transition);
            let meta = TransitionMeta {
                event: None,
                headers: None,
                from: transition.source(),
                to: transition.target(),
                transition: Some(transition),
                trigger: TriggerKind::Timer,
            };
            let passes = match &behavior.guard {
                Some(guard) => guard.evaluate(ctx, &GuardCtx { meta }),
                None => true,
            };

            if passes {
                if let Some(result) = execute_transition(
                    model,
                    ctx,
                    event_queue,
                    configuration,
                    *policy,
                    terminated,
                    history,
                    timers,
                    clock.as_ref(),
                    timer.transition,
                    TriggerKind::Timer,
                    None,
                    None,
                    &hooks,
                    &*deferred,
                    persistence,
                    revision,
                    *lifecycle,
                    authorizer.as_deref(),
                ) {
                    results.push(result);
                }
            } else {
                let region = model
                    .state_region(&timer.source)
                    .cloned()
                    .unwrap_or(RegionKey::Root);
                results.push(RegionResult {
                    region,
                    outcome: EventOutcome::Denied {
                        reason: DeniedReason::GuardsRejected,
                    },
                });
            }

            if let Some(period) = timer.period
                && configuration.is_active(&timer.source)
                && !timers
                    .iter()
                    .any(|active| active.transition == timer.transition)
            {
                let deadline = match timer_policy {
                    TimerPolicy::SkipMissed => now + period,
                    TimerPolicy::CatchUp => timer.deadline + period,
                };
                timers.push(ActiveTimer {
                    transition: timer.transition,
                    source: timer.source,
                    deadline,
                    period: Some(period),
                });
            }
        }

        if !*terminated {
            results.extend(fire_joins(
                model,
                ctx,
                event_queue,
                configuration,
                *policy,
                terminated,
                history,
                timers,
                clock.as_ref(),
                &hooks,
                &*deferred,
                persistence,
                revision,
                *lifecycle,
                authorizer.as_deref(),
            ));
        }

        if *terminated {
            *lifecycle = LifecycleState::Terminated;
            notify_machine_terminated(&hooks, ctx, event_queue);
        }

        if event_queue.take_overflow() {
            event_queue.clear();
            return Err(SendError::EventQueueFull);
        }

        Ok(SendReport::new(results, SmallVec::new()))
    }

    /// Selects how action failures are handled.
    pub fn with_action_failure_policy(mut self, policy: ActionFailurePolicy) -> Self {
        self.policy = policy;
        self
    }

    /// Selects how parent/child transition conflicts are resolved.
    pub fn with_transition_conflict_policy(mut self, policy: TransitionConflictPolicy) -> Self {
        self.conflict_policy = policy;
        self
    }

    /// Sets how periodic timers recover from missed deadlines.
    ///
    /// The policy applies to future re-arms; existing timers keep their
    /// current deadlines.
    pub fn with_timer_policy(mut self, policy: TimerPolicy) -> Self {
        self.timer_policy = policy;
        self
    }

    /// Returns the active timer policy.
    pub fn timer_policy(&self) -> TimerPolicy {
        self.timer_policy
    }

    /// Atomically replaces the machine's compiled model.
    ///
    /// The new model must be able to represent every active region/state and
    /// every recorded history entry. Active timers are cancelled and re-armed
    /// from the new model when the machine is running. On error nothing is
    /// changed.
    pub fn replace_model(
        &mut self,
        model: CompiledModel<Ctx, S, E>,
    ) -> Result<(), ModelReplaceError<S>> {
        for (region, _) in self.configuration.regions() {
            if model.region(region).is_none() {
                return Err(ModelReplaceError::UnknownRegion(region.clone()));
            }
        }
        for (region, state) in self.configuration.regions() {
            if model.state_region(state) != Some(region) {
                return Err(ModelReplaceError::InactiveState(state.clone()));
            }
        }
        for region in self.history.keys() {
            if model.region(region).is_none() {
                return Err(ModelReplaceError::UnknownHistoryRegion(region.clone()));
            }
        }
        for state in self.history.values() {
            if model.state(state).is_none() {
                return Err(ModelReplaceError::UnknownHistoryState(state.clone()));
            }
        }

        self.model = Arc::new(model);
        self.timers.clear();
        self.suspended_timers.clear();
        match self.lifecycle {
            LifecycleState::Running => self.rearm_all_timers(),
            LifecycleState::Stopped => {
                self.rearm_all_timers();
                let now = self.clock.now();
                self.suspended_timers = active_timer_snapshots(&self.timers, now);
                self.timers.clear();
            }
            LifecycleState::Uninitialized | LifecycleState::Terminated => {}
        }
        Ok(())
    }

    /// Sends one event and processes the complete run-to-completion step.
    pub fn send(&mut self, event: impl Into<EventEnvelope<E>>) -> Result<SendReport<S>, SendError> {
        self.pump(Some(event.into()))
    }

    /// Processes events already queued by actions or timer callbacks.
    ///
    /// Results are reported as follow-ups because no new event is sent.
    pub fn drain(&mut self) -> Result<SendReport<S>, SendError> {
        self.pump(None)
    }

    fn pump(&mut self, primary: Option<EventEnvelope<E>>) -> Result<SendReport<S>, SendError> {
        match self.lifecycle {
            LifecycleState::Running => {}
            LifecycleState::Stopped | LifecycleState::Uninitialized => {
                return Err(SendError::NotRunning);
            }
            LifecycleState::Terminated => return Err(SendError::Terminated),
        }

        let Self {
            model,
            ctx,
            configuration,
            event_queue,
            policy,
            conflict_policy,
            terminated,
            history,
            deferred,
            deferred_capacity,
            clock,
            timers,
            lifecycle,
            listeners,
            interceptors,
            revision,
            persistence,
            authorizer,
            suspended_timers: _,
            timer_policy: _,
        } = self;
        let model: &CompiledModel<Ctx, S, E> = model;
        let hooks = Hooks {
            listeners,
            interceptors,
        };

        if event_queue.take_overflow() {
            event_queue.clear();
            return Err(SendError::EventQueueFull);
        }
        if event_queue.is_full() {
            return Err(SendError::EventQueueFull);
        }

        let mut is_primary = primary.is_some();
        if let Some(event) = primary {
            event_queue.push(event);
        }

        let mut results = SmallVec::new();
        let mut follow_ups = SmallVec::new();
        let mut stop = false;
        let mut recall_rounds = 0;

        loop {
            while let Some(envelope) = event_queue.pop() {
                notify_event_received(&hooks, ctx, event_queue, envelope.payload());

                let mut denial = None;
                for interceptor in hooks.interceptors {
                    if !interceptor.before_event(ctx, envelope.payload()) {
                        denial = Some(DeniedReason::InterceptorBlocked);
                        break;
                    }
                }
                if denial.is_none()
                    && let Some(authorizer) = authorizer.as_deref()
                    && !authorizer.authorize_event(ctx, envelope.payload())
                {
                    denial = Some(DeniedReason::AuthorizationDenied);
                }

                let event_results = if let Some(reason) = denial {
                    let denied: SmallVec<[RegionResult<S>; 8]> =
                        active_region_keys(model, configuration)
                            .into_iter()
                            .map(|region| RegionResult {
                                region,
                                outcome: EventOutcome::Denied { reason },
                            })
                            .collect();
                    notify_event_outcomes(&hooks, ctx, event_queue, envelope.payload(), &denied);
                    denied
                } else {
                    process_event(
                        model,
                        ctx,
                        event_queue,
                        configuration,
                        *policy,
                        *conflict_policy,
                        terminated,
                        history,
                        deferred,
                        *deferred_capacity,
                        timers,
                        clock.as_ref(),
                        &envelope,
                        &hooks,
                        persistence,
                        revision,
                        *lifecycle,
                        authorizer.as_deref(),
                    )
                };

                for interceptor in hooks.interceptors {
                    interceptor.after_event(ctx, envelope.payload(), &event_results);
                }

                if event_queue.take_overflow() {
                    event_queue.clear();
                    return Err(SendError::EventQueueFull);
                }

                let failed = event_results
                    .iter()
                    .any(|result| matches!(&result.outcome, EventOutcome::Failed { .. }));

                if is_primary {
                    results.extend(event_results);
                    is_primary = false;
                } else {
                    follow_ups.extend(event_results);
                }

                if failed || *terminated {
                    event_queue.clear();
                    stop = true;
                    break;
                }
            }

            if stop || recall_rounds >= 32 {
                break;
            }
            recall_rounds += 1;

            if !recall_deferred(model, configuration, deferred, event_queue) {
                break;
            }
            if event_queue.take_overflow() {
                event_queue.clear();
                return Err(SendError::EventQueueFull);
            }
        }

        if *terminated {
            *lifecycle = LifecycleState::Terminated;
            notify_machine_terminated(&hooks, ctx, event_queue);
        }

        Ok(SendReport::new(results, follow_ups))
    }

    pub fn is_terminated(&self) -> bool {
        self.terminated
    }

    pub fn configuration(&self) -> &Configuration<S> {
        &self.configuration
    }

    pub fn current_state(&self) -> Option<&S> {
        self.configuration.current_state()
    }

    /// Iterates over every active state, including composite ancestors.
    pub fn active_states(&self) -> impl Iterator<Item = &S> {
        self.configuration.active_states()
    }

    /// Returns whether a state is currently active.
    pub fn is_active(&self, state: &S) -> bool {
        self.configuration.is_active(state)
    }

    pub fn ctx(&self) -> &Ctx {
        &self.ctx
    }

    pub fn ctx_mut(&mut self) -> &mut Ctx {
        &mut self.ctx
    }

    pub fn model(&self) -> &CompiledModel<Ctx, S, E> {
        &self.model
    }

    pub fn action_failure_policy(&self) -> ActionFailurePolicy {
        self.policy
    }

    pub fn transition_conflict_policy(&self) -> TransitionConflictPolicy {
        self.conflict_policy
    }
}

struct Candidate<S> {
    index: usize,
    source_region: RegionKey<S>,
    depth: usize,
}

enum ResolvedTarget<S> {
    State {
        state: S,
        restore: Option<HashMap<RegionKey<S>, S>>,
    },
    Terminate,
}

fn resolve_target<Ctx, S, E>(
    model: &CompiledModel<Ctx, S, E>,
    ctx: &Ctx,
    history: &HashMap<RegionKey<S>, S>,
    event: Option<&E>,
    trigger: TriggerKind,
    transition: &TransitionDef<S, E::Key>,
    target: &S,
) -> ResolvedTarget<S>
where
    Ctx: Send + 'static,
    S: Clone + Eq + Hash + Debug + Send + Sync + 'static,
    E: Event,
{
    match model.pseudo_state(target) {
        None => ResolvedTarget::State {
            state: target.clone(),
            restore: None,
        },
        Some(PseudoStateDef::Terminate) => ResolvedTarget::Terminate,
        Some(PseudoStateDef::History(def)) => resolve_history(model, history, def),
        Some(PseudoStateDef::Fork(def)) => resolve_fork(model, &def.targets),
        Some(PseudoStateDef::Join(_)) => ResolvedTarget::State {
            state: target.clone(),
            restore: None,
        },
        Some(PseudoStateDef::Choice(def)) | Some(PseudoStateDef::Junction(def)) => {
            for branch in &def.branches {
                let meta = TransitionMeta {
                    event,
                    headers: None,
                    from: transition.source(),
                    to: Some(&branch.target),
                    transition: Some(transition),
                    trigger,
                };
                if branch.guard.evaluate(ctx, &GuardCtx { meta }) {
                    return resolve_target(
                        model,
                        ctx,
                        history,
                        event,
                        trigger,
                        transition,
                        &branch.target,
                    );
                }
            }
            match &def.else_target {
                Some(target) => {
                    resolve_target(model, ctx, history, event, trigger, transition, target)
                }
                None => unreachable!("validated choice/junction always has an else target"),
            }
        }
    }
}

fn resolve_fork<Ctx, S, E>(model: &CompiledModel<Ctx, S, E>, targets: &[S]) -> ResolvedTarget<S>
where
    Ctx: Send + 'static,
    S: Clone + Eq + Hash + Debug + Send + Sync + 'static,
    E: Event,
{
    let mut common = targets.first().cloned();
    for target in targets.iter().skip(1) {
        common = match common {
            Some(current) => model.lca(&current, target),
            None => None,
        };
    }
    let common = common.expect("validated fork targets share a common ancestor");

    let mut restore = HashMap::new();
    for target in targets {
        let mut current = target.clone();
        while current != common {
            let region = model
                .state_region(&current)
                .expect("fork targets are declared states")
                .clone();
            restore.insert(region, current.clone());
            current = model
                .parent_state(&current)
                .expect("fork target path reaches the common ancestor")
                .clone();
        }
    }

    ResolvedTarget::State {
        state: common,
        restore: Some(restore),
    }
}

fn resolve_history<Ctx, S, E>(
    model: &CompiledModel<Ctx, S, E>,
    history: &HashMap<RegionKey<S>, S>,
    def: &HistoryDef<S>,
) -> ResolvedTarget<S>
where
    Ctx: Send + 'static,
    S: Clone + Eq + Hash + Debug + Send + Sync + 'static,
    E: Event,
{
    let target = history
        .get(&def.region)
        .cloned()
        .unwrap_or_else(|| def.default.clone());

    match def.kind {
        HistoryKind::Shallow => ResolvedTarget::State {
            state: target,
            restore: None,
        },
        HistoryKind::Deep => {
            let mut restore = HashMap::new();
            for (region, state) in history {
                if model.region_is_ancestor(&def.region, region) {
                    restore.insert(region.clone(), state.clone());
                }
            }
            restore.insert(def.region.clone(), target.clone());
            ResolvedTarget::State {
                state: target,
                restore: Some(restore),
            }
        }
    }
}

fn plan_terminate<Ctx, S, E>(
    model: &CompiledModel<Ctx, S, E>,
    configuration: &Configuration<S>,
    source: &S,
) -> TransitionPlan<S>
where
    Ctx: Send + 'static,
    S: Clone + Eq + Hash + Debug + Send + Sync + 'static,
    E: Event,
{
    let mut planned = configuration.clone();
    let mut exits = SmallVec::new();
    let mut exit_root = source.clone();
    while let Some(parent) = model.parent_state(&exit_root) {
        exit_root = parent.clone();
    }
    exit_subtree(model, &mut planned, &exit_root, &mut exits);
    (planned, exits, SmallVec::new())
}

fn initialize_machine<Ctx, S, E>(
    model: &CompiledModel<Ctx, S, E>,
    ctx: &mut Ctx,
    queue: &mut EventQueue<E>,
    hooks: &Hooks<'_, Ctx, S, E>,
) -> Result<Configuration<S>, ActionError>
where
    Ctx: Send + 'static,
    S: Clone + Eq + Hash + Debug + Send + Sync + 'static,
    E: Event,
{
    let mut configuration = Configuration::empty();
    let initial = model.initial_state().clone();
    initialize_region(
        model,
        ctx,
        queue,
        hooks,
        &RegionKey::Root,
        &initial,
        &mut configuration,
    )?;
    Ok(configuration)
}

fn initialize_region<Ctx, S, E>(
    model: &CompiledModel<Ctx, S, E>,
    ctx: &mut Ctx,
    queue: &mut EventQueue<E>,
    hooks: &Hooks<'_, Ctx, S, E>,
    region: &RegionKey<S>,
    initial: &S,
    configuration: &mut Configuration<S>,
) -> Result<(), ActionError>
where
    Ctx: Send + 'static,
    S: Clone + Eq + Hash + Debug + Send + Sync + 'static,
    E: Event,
{
    if let Some(action) = model.region_initial_action(region) {
        let meta = TransitionMeta {
            event: None,
            headers: None,
            from: initial,
            to: Some(initial),
            transition: None,
            trigger: TriggerKind::Initial,
        };
        run_action(
            action,
            ctx,
            queue,
            meta,
            ActionPhase::Initial,
            TransitionId::new(usize::MAX),
        )?;
    }

    enter_initial_state(model, ctx, queue, hooks, initial, configuration)
}

fn enter_initial_state<Ctx, S, E>(
    model: &CompiledModel<Ctx, S, E>,
    ctx: &mut Ctx,
    queue: &mut EventQueue<E>,
    hooks: &Hooks<'_, Ctx, S, E>,
    state: &S,
    configuration: &mut Configuration<S>,
) -> Result<(), ActionError>
where
    Ctx: Send + 'static,
    S: Clone + Eq + Hash + Debug + Send + Sync + 'static,
    E: Event,
{
    let region = model
        .state_region(state)
        .expect("declared states always have a region")
        .clone();
    configuration.activate(region, state.clone());

    if let Some(action) = &model.state_behavior(state).entry {
        let meta = TransitionMeta {
            event: None,
            headers: None,
            from: state,
            to: Some(state),
            transition: None,
            trigger: TriggerKind::Initial,
        };
        run_action(
            action,
            ctx,
            queue,
            meta,
            ActionPhase::Entry,
            TransitionId::new(usize::MAX),
        )?;
    }

    notify_state_entered(hooks, &*ctx, queue, state);

    for region in model.child_regions(state) {
        let initial = model
            .region(region)
            .expect("child regions are always registered")
            .initial()
            .clone();
        initialize_region(model, ctx, queue, hooks, region, &initial, configuration)?;
    }

    Ok(())
}

fn active_timer_snapshots<S: Clone>(
    timers: &[ActiveTimer<S>],
    now: Instant,
) -> Vec<TimerSnapshot<S>> {
    timers
        .iter()
        .map(|timer| {
            TimerSnapshot::new(
                TransitionId::new(timer.transition),
                timer.source.clone(),
                timer.deadline.saturating_duration_since(now),
                timer.period,
            )
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn build_snapshot<Ctx, S, E: Event>(
    model: &CompiledModel<Ctx, S, E>,
    configuration: &Configuration<S>,
    history: &HashMap<RegionKey<S>, S>,
    deferred: &VecDeque<EventEnvelope<E>>,
    timers: Vec<TimerSnapshot<S>>,
    context: Ctx,
    machine_id: MachineId,
    revision: u64,
    lifecycle: LifecycleState,
    event_queue_capacity: usize,
    deferred_queue_capacity: usize,
) -> MachineSnapshot<Ctx, S, E>
where
    Ctx: Send + 'static,
    S: Clone + Eq + Hash + Debug + Send + Sync + 'static,
{
    MachineSnapshot::new(
        SNAPSHOT_FORMAT_VERSION,
        model.fingerprint(),
        machine_id,
        revision,
        lifecycle,
        configuration.clone(),
        history.clone(),
        deferred.iter().cloned().collect(),
        context,
        timers,
        event_queue_capacity,
        deferred_queue_capacity,
    )
}

fn active_region_keys<Ctx, S, E>(
    model: &CompiledModel<Ctx, S, E>,
    configuration: &Configuration<S>,
) -> SmallVec<[RegionKey<S>; 8]>
where
    Ctx: Send + 'static,
    S: Clone + Eq + Hash + Debug + Send + Sync + 'static,
    E: Event,
{
    model
        .regions()
        .iter()
        .filter(|region| configuration.active_in(region.key()).is_some())
        .map(|region| region.key().clone())
        .collect()
}

fn record_history<Ctx, S, E>(
    history: &mut HashMap<RegionKey<S>, S>,
    model: &CompiledModel<Ctx, S, E>,
    exit_states: &[S],
) where
    Ctx: Send + 'static,
    S: Clone + Eq + Hash + Debug + Send + Sync + 'static,
    E: Event,
{
    for state in exit_states {
        if let Some(region) = model.state_region(state) {
            history.insert(region.clone(), state.clone());
        }
    }
}

fn arm_timers_for_state<Ctx, S, E>(
    model: &CompiledModel<Ctx, S, E>,
    timers: &mut Vec<ActiveTimer<S>>,
    state: &S,
    now: Instant,
) where
    Ctx: Send + 'static,
    S: Clone + Eq + Hash + Debug + Send + Sync + 'static,
    E: Event,
{
    for (index, transition) in model.transitions().iter().enumerate() {
        if transition.source() != state {
            continue;
        }
        let Some(spec) = transition.timer() else {
            continue;
        };
        if timers.iter().any(|timer| timer.transition == index) {
            continue;
        }
        let period = match spec.kind() {
            TimerKind::After => None,
            TimerKind::Every => Some(spec.duration()),
        };
        timers.push(ActiveTimer {
            transition: index,
            source: state.clone(),
            deadline: now + spec.duration(),
            period,
        });
    }
}

fn update_timers<Ctx, S, E>(
    model: &CompiledModel<Ctx, S, E>,
    timers: &mut Vec<ActiveTimer<S>>,
    clock: &dyn Clock,
    exit_states: &[S],
    entry_states: &[S],
) where
    Ctx: Send + 'static,
    S: Clone + Eq + Hash + Debug + Send + Sync + 'static,
    E: Event,
{
    timers.retain(|timer| !exit_states.iter().any(|state| state == &timer.source));
    let now = clock.now();
    for state in entry_states {
        arm_timers_for_state(model, timers, state, now);
    }
}

fn event_deferred_below<Ctx, S, E>(
    model: &CompiledModel<Ctx, S, E>,
    configuration: &Configuration<S>,
    source: &S,
    key: &E::Key,
) -> bool
where
    Ctx: Send + 'static,
    S: Clone + Eq + Hash + Debug + Send + Sync + 'static,
    E: Event,
{
    configuration.active_states().any(|state| {
        model.is_ancestor(source, state)
            && model
                .state_behavior(state)
                .deferred
                .iter()
                .any(|deferred| deferred == key)
    })
}

fn region_defers<Ctx, S, E>(
    model: &CompiledModel<Ctx, S, E>,
    configuration: &Configuration<S>,
    region: &RegionKey<S>,
    key: &E::Key,
) -> bool
where
    Ctx: Send + 'static,
    S: Clone + Eq + Hash + Debug + Send + Sync + 'static,
    E: Event,
{
    configuration.active_states().any(|state| {
        model
            .state_region(state)
            .map(|state_region| model.regions_overlap(state_region, region))
            .unwrap_or(false)
            && model
                .state_behavior(state)
                .deferred
                .iter()
                .any(|deferred| deferred == key)
    })
}

fn event_is_deferred_anywhere<Ctx, S, E>(
    model: &CompiledModel<Ctx, S, E>,
    configuration: &Configuration<S>,
    key: &E::Key,
) -> bool
where
    Ctx: Send + 'static,
    S: Clone + Eq + Hash + Debug + Send + Sync + 'static,
    E: Event,
{
    configuration.active_states().any(|state| {
        model
            .state_behavior(state)
            .deferred
            .iter()
            .any(|deferred| deferred == key)
    })
}

fn recall_deferred<Ctx, S, E>(
    model: &CompiledModel<Ctx, S, E>,
    configuration: &Configuration<S>,
    deferred: &mut VecDeque<EventEnvelope<E>>,
    event_queue: &mut EventQueue<E>,
) -> bool
where
    Ctx: Send + 'static,
    S: Clone + Eq + Hash + Debug + Send + Sync + 'static,
    E: Event,
{
    let mut moved = false;
    let mut keep = VecDeque::new();

    while let Some(envelope) = deferred.pop_front() {
        let key = envelope.payload().key();
        if event_is_deferred_anywhere(model, configuration, &key) {
            keep.push_back(envelope);
        } else {
            event_queue.push(envelope);
            moved = true;
        }
    }

    *deferred = keep;
    moved
}

#[allow(clippy::too_many_arguments)]
fn process_event<Ctx, S, E>(
    model: &CompiledModel<Ctx, S, E>,
    ctx: &mut Ctx,
    queue: &mut EventQueue<E>,
    configuration: &mut Configuration<S>,
    policy: ActionFailurePolicy,
    conflict_policy: TransitionConflictPolicy,
    terminated: &mut bool,
    history: &mut HashMap<RegionKey<S>, S>,
    deferred: &mut VecDeque<EventEnvelope<E>>,
    deferred_capacity: usize,
    timers: &mut Vec<ActiveTimer<S>>,
    clock: &dyn Clock,
    envelope: &EventEnvelope<E>,
    hooks: &Hooks<'_, Ctx, S, E>,
    persistence: &mut Option<PersistenceState<Ctx, S, E>>,
    revision: &mut u64,
    lifecycle: LifecycleState,
    authorizer: Option<&dyn Authorizer<Ctx, S, E>>,
) -> SmallVec<[RegionResult<S>; 8]>
where
    Ctx: Send + 'static,
    S: Clone + Eq + Hash + Debug + Send + Sync + 'static,
    E: Event,
{
    let active_regions: SmallVec<[RegionKey<S>; 8]> = model
        .regions()
        .iter()
        .filter(|region| configuration.active_in(region.key()).is_some())
        .map(|region| region.key().clone())
        .collect();

    let key = envelope.payload().key();
    let mut candidates: SmallVec<[Candidate<S>; 8]> = SmallVec::new();

    for (index, transition) in model.transitions().iter().enumerate() {
        if transition.event_key() != Some(&key) {
            continue;
        }
        let source = transition.source();
        if !configuration.is_active(source) {
            continue;
        }
        if event_deferred_below(model, configuration, source, &key) {
            continue;
        }
        let source_region = model
            .state_region(source)
            .expect("declared states always have a region")
            .clone();
        let depth = model
            .depth(source)
            .expect("declared states always have a depth");
        candidates.push(Candidate {
            index,
            source_region,
            depth,
        });
    }

    candidates.sort_by(|left, right| match conflict_policy {
        TransitionConflictPolicy::Child => right
            .depth
            .cmp(&left.depth)
            .then(left.index.cmp(&right.index)),
        TransitionConflictPolicy::Parent => left
            .depth
            .cmp(&right.depth)
            .then(left.index.cmp(&right.index)),
    });

    let mut selected: SmallVec<[Candidate<S>; 8]> = SmallVec::new();
    let mut rejected_regions = HashSet::new();

    for candidate in candidates {
        if selected
            .iter()
            .any(|chosen| model.regions_overlap(&chosen.source_region, &candidate.source_region))
        {
            continue;
        }

        let transition = &model.transitions()[candidate.index];
        let behavior = model.transition_behavior(candidate.index);
        let meta = TransitionMeta {
            event: Some(envelope.payload()),
            headers: Some(envelope.headers()),
            from: transition.source(),
            to: transition.target(),
            transition: Some(transition),
            trigger: TriggerKind::Event,
        };
        let passes = match &behavior.guard {
            Some(guard) => guard.evaluate(ctx, &GuardCtx { meta }),
            None => true,
        };
        if passes {
            selected.push(candidate);
        } else {
            rejected_regions.insert(candidate.source_region.clone());
        }
    }

    if selected.is_empty() {
        let deferred_regions: HashSet<RegionKey<S>> = active_regions
            .iter()
            .filter(|region| region_defers(model, configuration, region, &key))
            .cloned()
            .collect();

        if !deferred_regions.is_empty() {
            if deferred.len() < deferred_capacity {
                let position = deferred.len();
                deferred.push_back(envelope.clone());
                let results: SmallVec<[RegionResult<S>; 8]> = active_regions
                    .into_iter()
                    .map(|region| {
                        let outcome = if deferred_regions.contains(&region) {
                            EventOutcome::Deferred { position }
                        } else {
                            let reason = if rejected_regions.contains(&region) {
                                DeniedReason::GuardsRejected
                            } else {
                                DeniedReason::NoMatchingTransition
                            };
                            EventOutcome::Denied { reason }
                        };
                        RegionResult { region, outcome }
                    })
                    .collect();
                notify_event_outcomes(hooks, &*ctx, queue, envelope.payload(), &results);
                return results;
            }

            let results: SmallVec<[RegionResult<S>; 8]> = active_regions
                .into_iter()
                .map(|region| {
                    let outcome = if deferred_regions.contains(&region) {
                        EventOutcome::Denied {
                            reason: DeniedReason::DeferredQueueFull,
                        }
                    } else {
                        let reason = if rejected_regions.contains(&region) {
                            DeniedReason::GuardsRejected
                        } else {
                            DeniedReason::NoMatchingTransition
                        };
                        EventOutcome::Denied { reason }
                    };
                    RegionResult { region, outcome }
                })
                .collect();
            notify_event_outcomes(hooks, &*ctx, queue, envelope.payload(), &results);
            return results;
        }

        let results: SmallVec<[RegionResult<S>; 8]> = active_regions
            .into_iter()
            .map(|region| {
                let reason = if rejected_regions.contains(&region) {
                    DeniedReason::GuardsRejected
                } else {
                    DeniedReason::NoMatchingTransition
                };
                RegionResult {
                    region,
                    outcome: EventOutcome::Denied { reason },
                }
            })
            .collect();
        notify_event_outcomes(hooks, &*ctx, queue, envelope.payload(), &results);
        return results;
    }

    selected.sort_by_key(|candidate| {
        (
            model
                .region_order(&candidate.source_region)
                .unwrap_or(usize::MAX),
            candidate.index,
        )
    });

    let mut outcomes: SmallVec<[(RegionKey<S>, EventOutcome<S>); 8]> = SmallVec::new();

    for candidate in selected {
        if let Some(result) = execute_transition(
            model,
            ctx,
            queue,
            configuration,
            policy,
            terminated,
            history,
            timers,
            clock,
            candidate.index,
            TriggerKind::Event,
            Some(envelope.payload()),
            Some(envelope.headers()),
            hooks,
            deferred,
            persistence,
            revision,
            lifecycle,
            authorizer,
        ) {
            outcomes.push((result.region, result.outcome));
        }

        if *terminated {
            break;
        }
    }

    let mut results: SmallVec<[RegionResult<S>; 8]> = active_regions
        .into_iter()
        .map(|region| {
            let outcome = match outcomes
                .iter()
                .position(|(outcome_region, _)| outcome_region == &region)
            {
                Some(index) => outcomes.remove(index).1,
                None => {
                    let reason = if rejected_regions.contains(&region) {
                        DeniedReason::GuardsRejected
                    } else {
                        DeniedReason::NoMatchingTransition
                    };
                    EventOutcome::Denied { reason }
                }
            };
            RegionResult { region, outcome }
        })
        .collect();

    notify_event_outcomes(hooks, &*ctx, queue, envelope.payload(), &results);

    results.extend(fire_joins(
        model,
        ctx,
        queue,
        configuration,
        policy,
        terminated,
        history,
        timers,
        clock,
        hooks,
        deferred,
        persistence,
        revision,
        lifecycle,
        authorizer,
    ));
    results
}

#[allow(clippy::too_many_arguments)]
fn execute_transition<Ctx, S, E>(
    model: &CompiledModel<Ctx, S, E>,
    ctx: &mut Ctx,
    queue: &mut EventQueue<E>,
    configuration: &mut Configuration<S>,
    policy: ActionFailurePolicy,
    terminated: &mut bool,
    history: &mut HashMap<RegionKey<S>, S>,
    timers: &mut Vec<ActiveTimer<S>>,
    clock: &dyn Clock,
    transition_index: usize,
    trigger: TriggerKind,
    event: Option<&E>,
    headers: Option<&HeaderMap>,
    hooks: &Hooks<'_, Ctx, S, E>,
    deferred: &VecDeque<EventEnvelope<E>>,
    persistence: &mut Option<PersistenceState<Ctx, S, E>>,
    revision: &mut u64,
    lifecycle: LifecycleState,
    authorizer: Option<&dyn Authorizer<Ctx, S, E>>,
) -> Option<RegionResult<S>>
where
    Ctx: Send + 'static,
    S: Clone + Eq + Hash + Debug + Send + Sync + 'static,
    E: Event,
{
    let transition = &model.transitions()[transition_index];
    if !configuration.is_active(transition.source()) {
        return None;
    }

    let source = transition.source().clone();
    let source_region = model
        .state_region(&source)
        .expect("declared states always have a region")
        .clone();
    let kind = transition.kind();
    let transition_id = TransitionId::new(transition_index);
    let behavior = model.transition_behavior(transition_index);

    let resolved = transition
        .target()
        .map(|target| resolve_target(model, &*ctx, &*history, event, trigger, transition, target));
    let resolved_state = match &resolved {
        Some(ResolvedTarget::State { state, .. }) => Some(state.clone()),
        _ => None,
    };
    let restore = match &resolved {
        Some(ResolvedTarget::State { restore, .. }) => restore.as_ref(),
        _ => None,
    };
    let terminates = matches!(resolved, Some(ResolvedTarget::Terminate));

    let meta = TransitionMeta {
        event,
        headers,
        from: &source,
        to: resolved_state.as_ref(),
        transition: Some(transition),
        trigger,
    };

    if let Some(authorizer) = authorizer
        && !authorizer.authorize_transition(&*ctx, &meta)
    {
        return Some(RegionResult {
            region: source_region,
            outcome: EventOutcome::Denied {
                reason: DeniedReason::AuthorizationDenied,
            },
        });
    }

    notify_transition_started(hooks, &*ctx, queue, &meta);

    let planned = if terminates {
        Some(plan_terminate(model, configuration, &source))
    } else {
        match kind {
            TransitionKind::Internal => {
                Some((configuration.clone(), SmallVec::new(), SmallVec::new()))
            }
            TransitionKind::External => {
                let target = resolved_state
                    .as_ref()
                    .expect("external transitions resolve to a state");
                Some(plan_external(
                    model,
                    configuration,
                    &source,
                    target,
                    restore,
                ))
            }
            TransitionKind::Local => {
                let target = resolved_state
                    .as_ref()
                    .expect("local transitions resolve to a state");
                plan_local(model, configuration, &source, target, restore).or_else(|| {
                    Some(plan_external(
                        model,
                        configuration,
                        &source,
                        target,
                        restore,
                    ))
                })
            }
        }
    };

    let (planned_configuration, exit_states, entry_states) = planned?;

    let mut failure = None;

    for state in &exit_states {
        if let Some(action) = &model.state_behavior(state).exit
            && let Err(error) =
                run_action(action, ctx, queue, meta, ActionPhase::Exit, transition_id)
        {
            failure = Some(run_state_on_error(
                model,
                state,
                ctx,
                queue,
                meta,
                error,
                transition_id,
            ));
            break;
        }
    }

    if failure.is_none()
        && let Some(action) = &behavior.action
        && let Err(error) = run_action(
            action,
            ctx,
            queue,
            meta,
            ActionPhase::Transition,
            transition_id,
        )
    {
        failure = Some(error);
    }

    if failure.is_none() {
        for state in &entry_states {
            if let Some(action) = &model.state_behavior(state).entry
                && let Err(error) =
                    run_action(action, ctx, queue, meta, ActionPhase::Entry, transition_id)
            {
                failure = Some(run_state_on_error(
                    model,
                    state,
                    ctx,
                    queue,
                    meta,
                    error,
                    transition_id,
                ));
                break;
            }
        }
    }

    let lifecycle_after = if terminates {
        LifecycleState::Terminated
    } else {
        lifecycle
    };

    let outcome = match failure {
        None => {
            match commit_transition(
                model,
                &*ctx,
                configuration,
                history,
                timers,
                clock,
                deferred,
                persistence,
                revision,
                planned_configuration,
                &exit_states,
                &entry_states,
                lifecycle_after,
            ) {
                Ok(()) => {
                    for state in &exit_states {
                        notify_state_exited(hooks, &*ctx, queue, state);
                    }
                    for state in &entry_states {
                        notify_state_entered(hooks, &*ctx, queue, state);
                    }
                    notify_transition_completed(hooks, &*ctx, queue, &meta);
                    if terminates {
                        *terminated = true;
                        timers.clear();
                    }
                    EventOutcome::Accepted {
                        transitions: smallvec![transition_id],
                        configuration: configuration.clone(),
                    }
                }
                Err(error) => EventOutcome::Failed { error },
            }
        }
        Some(error) => {
            let outcome = handle_failure(error, behavior, ctx, queue, meta, transition_id, hooks);
            if policy == ActionFailurePolicy::FailForward {
                match commit_transition(
                    model,
                    &*ctx,
                    configuration,
                    history,
                    timers,
                    clock,
                    deferred,
                    persistence,
                    revision,
                    planned_configuration,
                    &exit_states,
                    &entry_states,
                    lifecycle_after,
                ) {
                    Ok(()) => {
                        if terminates {
                            *terminated = true;
                            timers.clear();
                        }
                    }
                    Err(error) => {
                        return Some(RegionResult {
                            region: source_region,
                            outcome: EventOutcome::Failed { error },
                        });
                    }
                }
            }
            outcome
        }
    };

    Some(RegionResult {
        region: source_region,
        outcome,
    })
}

#[allow(clippy::too_many_arguments)]
fn commit_transition<Ctx, S, E>(
    model: &CompiledModel<Ctx, S, E>,
    ctx: &Ctx,
    configuration: &mut Configuration<S>,
    history: &mut HashMap<RegionKey<S>, S>,
    timers: &mut Vec<ActiveTimer<S>>,
    clock: &dyn Clock,
    deferred: &VecDeque<EventEnvelope<E>>,
    persistence: &mut Option<PersistenceState<Ctx, S, E>>,
    revision: &mut u64,
    planned_configuration: Configuration<S>,
    exit_states: &[S],
    entry_states: &[S],
    lifecycle: LifecycleState,
) -> Result<(), ActionError>
where
    Ctx: Send + 'static,
    S: Clone + Eq + Hash + Debug + Send + Sync + 'static,
    E: Event,
{
    if let Some(persistence) = persistence
        .as_mut()
        .filter(|persistence| persistence.mode == PersistenceMode::CommitHook)
    {
        let mut planned_history = history.clone();
        record_history(&mut planned_history, model, exit_states);
        let mut planned_timers = timers.clone();
        update_timers(model, &mut planned_timers, clock, exit_states, entry_states);

        let now = clock.now();
        let timer_snapshots = active_timer_snapshots(&planned_timers, now);
        let context = (persistence.clone_ctx)(ctx);
        let snapshot = build_snapshot(
            model,
            &planned_configuration,
            &planned_history,
            deferred,
            timer_snapshots,
            context,
            persistence.machine_id.clone(),
            *revision,
            lifecycle,
            persistence.event_queue_capacity,
            persistence.deferred_queue_capacity,
        );
        let next_revision = persistence
            .persister
            .save(&persistence.machine_id, *revision, snapshot)
            .map_err(persistence_action_error)?;
        *revision = next_revision;

        *configuration = planned_configuration;
        *history = planned_history;
        *timers = planned_timers;
    } else {
        record_history(history, model, exit_states);
        update_timers(model, timers, clock, exit_states, entry_states);
        *configuration = planned_configuration;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn fire_joins<Ctx, S, E>(
    model: &CompiledModel<Ctx, S, E>,
    ctx: &mut Ctx,
    queue: &mut EventQueue<E>,
    configuration: &mut Configuration<S>,
    policy: ActionFailurePolicy,
    terminated: &mut bool,
    history: &mut HashMap<RegionKey<S>, S>,
    timers: &mut Vec<ActiveTimer<S>>,
    clock: &dyn Clock,
    hooks: &Hooks<'_, Ctx, S, E>,
    deferred: &VecDeque<EventEnvelope<E>>,
    persistence: &mut Option<PersistenceState<Ctx, S, E>>,
    revision: &mut u64,
    lifecycle: LifecycleState,
    authorizer: Option<&dyn Authorizer<Ctx, S, E>>,
) -> Vec<RegionResult<S>>
where
    Ctx: Send + 'static,
    S: Clone + Eq + Hash + Debug + Send + Sync + 'static,
    E: Event,
{
    let mut results = Vec::new();
    if *terminated {
        return results;
    }

    for _ in 0..32 {
        let mut fired = false;
        for join in model.joins() {
            if !join
                .sources
                .iter()
                .all(|source| configuration.is_active(source))
            {
                continue;
            }

            let (planned, exits, entries) =
                plan_join(model, configuration, &join.sources, &join.target);
            let source = join
                .sources
                .first()
                .expect("validated joins always have sources")
                .clone();
            let region = model
                .state_region(&source)
                .cloned()
                .unwrap_or(RegionKey::Root);
            let meta = TransitionMeta {
                event: None,
                headers: None,
                from: &source,
                to: Some(&join.target),
                transition: None,
                trigger: TriggerKind::Completion,
            };

            if let Some(authorizer) = authorizer
                && !authorizer.authorize_transition(&*ctx, &meta)
            {
                results.push(RegionResult {
                    region,
                    outcome: EventOutcome::Denied {
                        reason: DeniedReason::AuthorizationDenied,
                    },
                });
                continue;
            }

            let transition_id = TransitionId::new(usize::MAX);

            notify_transition_started(hooks, &*ctx, queue, &meta);

            let mut failure = None;
            for state in &exits {
                if let Some(action) = &model.state_behavior(state).exit
                    && let Err(error) =
                        run_action(action, ctx, queue, meta, ActionPhase::Exit, transition_id)
                {
                    failure = Some(run_state_on_error(
                        model,
                        state,
                        ctx,
                        queue,
                        meta,
                        error,
                        transition_id,
                    ));
                    break;
                }
            }
            if failure.is_none() {
                for state in &entries {
                    if let Some(action) = &model.state_behavior(state).entry
                        && let Err(error) =
                            run_action(action, ctx, queue, meta, ActionPhase::Entry, transition_id)
                    {
                        failure = Some(run_state_on_error(
                            model,
                            state,
                            ctx,
                            queue,
                            meta,
                            error,
                            transition_id,
                        ));
                        break;
                    }
                }
            }

            match failure {
                None => {
                    if let Err(error) = commit_transition(
                        model,
                        &*ctx,
                        configuration,
                        history,
                        timers,
                        clock,
                        deferred,
                        persistence,
                        revision,
                        planned,
                        &exits,
                        &entries,
                        lifecycle,
                    ) {
                        results.push(RegionResult {
                            region,
                            outcome: EventOutcome::Failed { error },
                        });
                        return results;
                    }

                    for state in &exits {
                        notify_state_exited(hooks, &*ctx, queue, state);
                    }
                    for state in &entries {
                        notify_state_entered(hooks, &*ctx, queue, state);
                    }
                    notify_transition_completed(hooks, &*ctx, queue, &meta);
                    results.push(RegionResult {
                        region,
                        outcome: EventOutcome::Accepted {
                            transitions: SmallVec::new(),
                            configuration: configuration.clone(),
                        },
                    });
                }
                Some(error) => {
                    notify_action_failed(hooks, &*ctx, queue, &meta, &error);
                    if policy == ActionFailurePolicy::FailForward
                        && let Err(persistence_error) = commit_transition(
                            model,
                            &*ctx,
                            configuration,
                            history,
                            timers,
                            clock,
                            deferred,
                            persistence,
                            revision,
                            planned,
                            &exits,
                            &entries,
                            lifecycle,
                        )
                    {
                        results.push(RegionResult {
                            region,
                            outcome: EventOutcome::Failed {
                                error: persistence_error,
                            },
                        });
                        return results;
                    }
                    results.push(RegionResult {
                        region,
                        outcome: EventOutcome::Failed { error },
                    });
                    return results;
                }
            }

            fired = true;
            break;
        }

        if !fired {
            break;
        }
    }

    results
}

fn plan_join<Ctx, S, E>(
    model: &CompiledModel<Ctx, S, E>,
    configuration: &Configuration<S>,
    sources: &[S],
    target: &S,
) -> TransitionPlan<S>
where
    Ctx: Send + 'static,
    S: Clone + Eq + Hash + Debug + Send + Sync + 'static,
    E: Event,
{
    let mut planned = configuration.clone();
    let mut exits = SmallVec::new();

    let mut all = sources.to_vec();
    all.push(target.clone());
    let mut lca = all.first().cloned();
    for state in all.iter().skip(1) {
        lca = match lca {
            Some(current) => model.lca(&current, state),
            None => None,
        };
    }

    for source in sources {
        let mut exit_root = source.clone();
        let mut current = source.clone();
        while let Some(parent) = model.parent_state(&current) {
            if lca.as_ref() == Some(parent) {
                break;
            }
            exit_root = parent.clone();
            current = parent.clone();
        }
        if planned.is_active(&exit_root) {
            exit_subtree(model, &mut planned, &exit_root, &mut exits);
        }
    }

    let mut entries = SmallVec::new();
    enter_from(
        model,
        &mut planned,
        lca.as_ref(),
        target,
        None,
        &mut entries,
    );
    (planned, exits, entries)
}

fn plan_external<Ctx, S, E>(
    model: &CompiledModel<Ctx, S, E>,
    configuration: &Configuration<S>,
    source: &S,
    target: &S,
    restore: Option<&HashMap<RegionKey<S>, S>>,
) -> TransitionPlan<S>
where
    Ctx: Send + 'static,
    S: Clone + Eq + Hash + Debug + Send + Sync + 'static,
    E: Event,
{
    let mut planned = configuration.clone();
    let mut exits = SmallVec::new();
    let mut entries = SmallVec::new();

    let effective_lca = if target == source || model.is_strict_descendant(target, source) {
        model.parent_state(source).cloned()
    } else {
        model.lca(source, target)
    };

    let mut exit_root = source.clone();
    let mut current = source.clone();
    while let Some(parent) = model.parent_state(&current) {
        if effective_lca.as_ref() == Some(parent) {
            break;
        }
        exit_root = parent.clone();
        current = parent.clone();
    }

    exit_subtree(model, &mut planned, &exit_root, &mut exits);
    enter_from(
        model,
        &mut planned,
        effective_lca.as_ref(),
        target,
        restore,
        &mut entries,
    );
    (planned, exits, entries)
}

fn plan_local<Ctx, S, E>(
    model: &CompiledModel<Ctx, S, E>,
    configuration: &Configuration<S>,
    source: &S,
    target: &S,
    restore: Option<&HashMap<RegionKey<S>, S>>,
) -> Option<TransitionPlan<S>>
where
    Ctx: Send + 'static,
    S: Clone + Eq + Hash + Debug + Send + Sync + 'static,
    E: Event,
{
    if target == source {
        return Some((configuration.clone(), SmallVec::new(), SmallVec::new()));
    }
    if !model.is_strict_descendant(target, source) {
        return None;
    }

    let mut planned = configuration.clone();
    let target_region = model
        .state_region(target)
        .expect("declared states always have a region")
        .clone();

    let mut exit_candidates: Vec<S> = planned
        .active_states()
        .filter(|state| {
            let state = *state;
            state != source
                && model.is_strict_descendant(state, source)
                && model
                    .state_region(state)
                    .map(|region| model.region_is_ancestor(region, &target_region))
                    .unwrap_or(false)
                && !model.is_ancestor(state, target)
                && state != target
        })
        .cloned()
        .collect();

    exit_candidates.sort_by_key(|state| model.depth(state).unwrap_or(usize::MAX));

    let mut exits = SmallVec::new();
    for state in exit_candidates {
        if planned.is_active(&state) {
            exit_subtree(model, &mut planned, &state, &mut exits);
        }
    }

    let mut anchor = None;
    let mut current = Some(target.clone());
    while let Some(state) = current {
        if planned.is_active(&state) {
            anchor = Some(state);
            break;
        }
        current = model.parent_state(&state).cloned();
    }

    let mut entries = SmallVec::new();
    if let Some(anchor) = anchor
        && &anchor != target
    {
        enter_from(
            model,
            &mut planned,
            Some(&anchor),
            target,
            restore,
            &mut entries,
        );
    }

    Some((planned, exits, entries))
}

fn exit_subtree<Ctx, S, E>(
    model: &CompiledModel<Ctx, S, E>,
    configuration: &mut Configuration<S>,
    state: &S,
    exits: &mut SmallVec<[S; 8]>,
) where
    Ctx: Send + 'static,
    S: Clone + Eq + Hash + Debug + Send + Sync + 'static,
    E: Event,
{
    for region in model.child_regions(state).iter().rev() {
        if let Some(child) = configuration.active_in(region).cloned() {
            exit_subtree(model, configuration, &child, exits);
        }
    }

    let region = model
        .state_region(state)
        .expect("declared states always have a region")
        .clone();
    configuration.deactivate(&region, state);
    exits.push(state.clone());
}

fn enter_from<Ctx, S, E>(
    model: &CompiledModel<Ctx, S, E>,
    configuration: &mut Configuration<S>,
    lca: Option<&S>,
    target: &S,
    restore: Option<&HashMap<RegionKey<S>, S>>,
    entries: &mut SmallVec<[S; 8]>,
) where
    Ctx: Send + 'static,
    S: Clone + Eq + Hash + Debug + Send + Sync + 'static,
    E: Event,
{
    match lca {
        Some(lca) => {
            if target == lca {
                return;
            }
            if let Some(next) = next_child_on_path(model, lca, target) {
                enter_state(model, configuration, &next, Some(target), restore, entries);
            }
        }
        None => {
            let mut root = target.clone();
            while let Some(parent) = model.parent_state(&root) {
                root = parent.clone();
            }
            enter_state(model, configuration, &root, Some(target), restore, entries);
        }
    }
}

fn enter_state<Ctx, S, E>(
    model: &CompiledModel<Ctx, S, E>,
    configuration: &mut Configuration<S>,
    state: &S,
    target: Option<&S>,
    restore: Option<&HashMap<RegionKey<S>, S>>,
    entries: &mut SmallVec<[S; 8]>,
) where
    Ctx: Send + 'static,
    S: Clone + Eq + Hash + Debug + Send + Sync + 'static,
    E: Event,
{
    let region = model
        .state_region(state)
        .expect("declared states always have a region")
        .clone();
    configuration.activate(region, state.clone());
    entries.push(state.clone());

    let next = target.and_then(|target| next_child_on_path(model, state, target));

    for region in model.child_regions(state) {
        if let Some(restore_map) = restore
            && let Some(restored) = restore_map.get(region)
        {
            enter_state(
                model,
                configuration,
                restored,
                None,
                Some(restore_map),
                entries,
            );
        } else if let Some(next) = &next
            && model.state_region(next) == Some(region)
        {
            enter_state(model, configuration, next, target, restore, entries);
        } else {
            let initial = model
                .region(region)
                .expect("child regions are always registered")
                .initial()
                .clone();
            enter_state(model, configuration, &initial, None, restore, entries);
        }
    }
}

fn next_child_on_path<Ctx, S, E>(
    model: &CompiledModel<Ctx, S, E>,
    ancestor: &S,
    target: &S,
) -> Option<S>
where
    Ctx: Send + 'static,
    S: Clone + Eq + Hash + Debug + Send + Sync + 'static,
    E: Event,
{
    if ancestor == target {
        return None;
    }
    let mut current = target.clone();
    loop {
        let parent = model.parent_state(&current)?.clone();
        if &parent == ancestor {
            return Some(current);
        }
        current = parent;
    }
}

fn run_state_on_error<Ctx, S, E>(
    model: &CompiledModel<Ctx, S, E>,
    state: &S,
    ctx: &mut Ctx,
    queue: &mut EventQueue<E>,
    meta: TransitionMeta<'_, S, E>,
    error: ActionError,
    transition: TransitionId,
) -> ActionError
where
    Ctx: Send + 'static,
    S: Clone + Eq + Hash + Debug + Send + Sync + 'static,
    E: Event,
{
    let Some(action) = &model.state_behavior(state).on_error else {
        return error;
    };
    let mut action_ctx = ActionCtx::new(meta, ActionPhase::ErrorHandling, Some(&error), queue);
    match action.execute(ctx, &mut action_ctx) {
        Ok(()) => error,
        Err(mut second) => {
            second.annotate(ActionPhase::ErrorHandling, transition);
            second
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn handle_failure<Ctx, S, E>(
    mut error: ActionError,
    behavior: &TransitionBehavior<Ctx, S, E>,
    ctx: &mut Ctx,
    queue: &mut EventQueue<E>,
    meta: TransitionMeta<'_, S, E>,
    transition: TransitionId,
    hooks: &Hooks<'_, Ctx, S, E>,
) -> EventOutcome<S>
where
    Ctx: Send + 'static,
    S: Clone + Eq + Hash + Debug + Send + Sync + 'static,
    E: Event,
{
    if let Some(on_error) = &behavior.on_error {
        let handled = {
            let mut action_ctx =
                ActionCtx::new(meta, ActionPhase::ErrorHandling, Some(&error), queue);
            on_error.execute(ctx, &mut action_ctx)
        };
        if let Err(mut second) = handled {
            second.annotate(ActionPhase::ErrorHandling, transition);
            error = second;
        }
    }

    notify_action_failed(hooks, &*ctx, queue, &meta, &error);

    EventOutcome::Failed { error }
}

fn persistence_action_error(error: PersistError) -> ActionError {
    let mut action_error =
        ActionError::with_source(format!("persistence failed: {error}"), Arc::new(error));
    action_error.annotate(ActionPhase::Persistence, TransitionId::new(usize::MAX));
    action_error
}

fn run_action<Ctx, S, E>(
    action: &ActionRef<Ctx, S, E>,
    ctx: &mut Ctx,
    queue: &mut EventQueue<E>,
    meta: TransitionMeta<'_, S, E>,
    phase: ActionPhase,
    transition: TransitionId,
) -> Result<(), ActionError>
where
    Ctx: 'static,
    S: 'static,
    E: Event,
{
    let mut action_ctx = ActionCtx::new(meta, phase, None, queue);
    action.execute(ctx, &mut action_ctx).map_err(|mut error| {
        error.annotate(phase, transition);
        error
    })
}
