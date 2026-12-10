//! Runtime submachine composition for `statengine`.
//!
//! A [`SubmachineHost`] lives inside the parent machine's context. Parent
//! entry/exit actions call [`SubmachineHost::enter_shared`] and
//! [`SubmachineHost::exit`]; parent actions forward events through
//! [`SubmachineHost::forward`]. This is runtime composition: models are not
//! flattened and each machine keeps its own typed state/event parameters.
//!
//! Routing can be configured on the host:
//!
//! - [`SubmachineHost::entry_point`] maps a parent event to a child event;
//!   [`SubmachineHost::forward_parent`] applies the mapping automatically.
//! - [`SubmachineHost::exit_point`] maps a child state to a parent event. When
//!   the child arrives at the state, the event is queued; parent actions
//!   deliver queued events with [`SubmachineHost::flush`] or drain them with
//!   [`SubmachineHost::take_routed`].
//!
//! The output event type defaults to `()`, so hosts without routing keep the
//! original three-parameter form.

use core::fmt::{self, Debug};
use core::hash::Hash;
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::Instant;

use statengine_core::{
    ActionCtx, Clock, CompiledModel, Event, EventEnvelope, SendError, SendReport, StartError,
    StateMachine,
};

/// A runtime child machine hosted inside a parent context.
///
/// `Out` is the parent event type emitted by exit points.
pub struct SubmachineHost<Ctx: 'static, S: 'static, E: Event, Out = ()> {
    machine: Option<StateMachine<Ctx, S, E>>,
    entry_routes: Vec<(Out, E)>,
    exit_points: HashMap<S, Out>,
    routed: VecDeque<Out>,
    last_state: Option<S>,
}

impl<Ctx: 'static, S: 'static, E: Event, Out> Default for SubmachineHost<Ctx, S, E, Out> {
    fn default() -> Self {
        Self {
            machine: None,
            entry_routes: Vec::new(),
            exit_points: HashMap::new(),
            routed: VecDeque::new(),
            last_state: None,
        }
    }
}

impl<Ctx, S, E, Out> SubmachineHost<Ctx, S, E, Out>
where
    Ctx: Send + 'static,
    S: Clone + Eq + Hash + Debug + Send + Sync + 'static,
    E: Event,
    Out: Clone,
{
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers an entry point: a parent event is translated into a child
    /// event by key. Re-registering the same parent key replaces the mapping.
    pub fn entry_point(&mut self, parent_event: Out, child_event: E)
    where
        Out: Event,
    {
        if let Some(existing) = self
            .entry_routes
            .iter_mut()
            .find(|(route, _)| route.key() == parent_event.key())
        {
            existing.1 = child_event;
        } else {
            self.entry_routes.push((parent_event, child_event));
        }
    }

    /// Registers an exit point: arriving at `state` queues `event` for the
    /// parent. Re-registering the same state replaces the mapping.
    pub fn exit_point(&mut self, state: S, event: Out) {
        self.exit_points.insert(state, event);
    }

    /// Forwards a parent event to the child through its entry point.
    ///
    /// Returns `Ok(None)` when no entry point matches; the event is ignored.
    /// When a mapping exists the child must be active, otherwise
    /// [`HostError::NotActive`] is returned.
    pub fn forward_parent(&mut self, event: &Out) -> Result<Option<SendReport<S>>, HostError>
    where
        Out: Event,
    {
        let child_event = self
            .entry_routes
            .iter()
            .rev()
            .find(|(route, _)| route.key() == event.key())
            .map(|(_, child)| child.clone());
        match child_event {
            Some(child_event) => self.forward(child_event).map(Some),
            None => Ok(None),
        }
    }

    /// Drains parent events queued by exit points.
    pub fn take_routed(&mut self) -> Vec<Out> {
        self.routed.drain(..).collect()
    }

    /// Enqueues all queued exit-point events into the parent's
    /// run-to-completion step.
    pub fn flush<PS>(&mut self, action: &mut ActionCtx<'_, PS, Out>)
    where
        Out: Event,
    {
        for event in self.routed.drain(..) {
            action.enqueue(event);
        }
    }

    /// Builds and starts a child machine.
    pub fn enter(&mut self, model: CompiledModel<Ctx, S, E>, ctx: Ctx) -> Result<(), HostError> {
        self.ensure_inactive()?;
        let mut machine = StateMachine::uninitialized(model, ctx);
        machine.start().map_err(HostError::Start)?;
        self.begin_session(machine);
        Ok(())
    }

    /// Enters an already shared child model.
    pub fn enter_shared(
        &mut self,
        model: Arc<CompiledModel<Ctx, S, E>>,
        ctx: Ctx,
    ) -> Result<(), HostError> {
        self.ensure_inactive()?;
        let mut machine = StateMachine::uninitialized_shared(model, ctx);
        machine.start().map_err(HostError::Start)?;
        self.begin_session(machine);
        Ok(())
    }

    /// Enters a child machine with an injected clock.
    pub fn enter_with_clock<C>(
        &mut self,
        model: CompiledModel<Ctx, S, E>,
        ctx: Ctx,
        clock: C,
    ) -> Result<(), HostError>
    where
        C: Clock + 'static,
    {
        self.ensure_inactive()?;
        let mut machine = StateMachine::uninitialized(model, ctx).with_clock(clock);
        machine.start().map_err(HostError::Start)?;
        self.begin_session(machine);
        Ok(())
    }

    /// Removes the child machine and returns it.
    ///
    /// Pending exit-point events belong to the ended child session and are
    /// discarded.
    pub fn exit(&mut self) -> Option<StateMachine<Ctx, S, E>> {
        self.routed.clear();
        self.last_state = None;
        self.machine.take()
    }

    /// Pauses the child without dropping it.
    pub fn stop(&mut self) {
        if let Some(machine) = &mut self.machine {
            machine.stop();
        }
    }

    pub fn is_active(&self) -> bool {
        self.machine.as_ref().is_some_and(StateMachine::is_running)
    }

    pub fn machine(&self) -> Option<&StateMachine<Ctx, S, E>> {
        self.machine.as_ref()
    }

    pub fn machine_mut(&mut self) -> Option<&mut StateMachine<Ctx, S, E>> {
        self.machine.as_mut()
    }

    pub fn current_state(&self) -> Option<&S> {
        self.machine.as_ref().and_then(StateMachine::current_state)
    }

    /// Sends an event to the child machine.
    pub fn forward(
        &mut self,
        event: impl Into<EventEnvelope<E>>,
    ) -> Result<SendReport<S>, HostError> {
        let report = {
            let machine = self.machine.as_mut().ok_or(HostError::NotActive)?;
            machine.send(event).map_err(HostError::Send)?
        };
        self.sync_exit_points();
        Ok(report)
    }

    pub fn poll_timers(&mut self) -> Result<SendReport<S>, HostError> {
        let report = {
            let machine = self.machine.as_mut().ok_or(HostError::NotActive)?;
            machine.poll_timers().map_err(HostError::Send)?
        };
        self.sync_exit_points();
        Ok(report)
    }

    pub fn drain(&mut self) -> Result<SendReport<S>, HostError> {
        let report = {
            let machine = self.machine.as_mut().ok_or(HostError::NotActive)?;
            machine.drain().map_err(HostError::Send)?
        };
        self.sync_exit_points();
        Ok(report)
    }

    pub fn next_deadline(&self) -> Option<Instant> {
        self.machine.as_ref().and_then(StateMachine::next_deadline)
    }

    fn ensure_inactive(&self) -> Result<(), HostError> {
        if self.machine.is_some() {
            Err(HostError::AlreadyActive)
        } else {
            Ok(())
        }
    }

    fn begin_session(&mut self, machine: StateMachine<Ctx, S, E>) {
        self.routed.clear();
        self.last_state = None;
        self.machine = Some(machine);
        self.sync_exit_points();
    }

    fn sync_exit_points(&mut self) {
        let current = self.current_state().cloned();
        if current == self.last_state {
            return;
        }
        self.last_state = current.clone();
        if let Some(state) = current
            && let Some(event) = self.exit_points.get(&state).cloned()
        {
            self.routed.push_back(event);
        }
    }
}

/// A composition failure.
#[derive(Debug)]
#[non_exhaustive]
pub enum HostError {
    NotActive,
    AlreadyActive,
    Start(StartError),
    Send(SendError),
}

impl fmt::Display for HostError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotActive => f.write_str("submachine is not active"),
            Self::AlreadyActive => f.write_str("submachine is already active"),
            Self::Start(error) => write!(f, "submachine start failed: {error}"),
            Self::Send(error) => write!(f, "submachine send failed: {error}"),
        }
    }
}

impl std::error::Error for HostError {}
