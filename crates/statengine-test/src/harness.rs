use core::fmt::Debug;
use core::hash::Hash;
use std::time::{Duration, Instant};

use statengine_core::{
    CompiledModel, Event, EventEnvelope, LifecycleState, MachineId, MachineSnapshot, SendError,
    SendReport, StartError, StateMachine,
};

use crate::clock::VirtualClock;

/// What one `advance` call processed.
pub struct AdvanceReport<S> {
    timers: SendReport<S>,
    follow_ups: SendReport<S>,
}

impl<S> AdvanceReport<S> {
    pub fn timers(&self) -> &SendReport<S> {
        &self.timers
    }

    pub fn follow_ups(&self) -> &SendReport<S> {
        &self.follow_ups
    }
}

/// A state machine paired with a [`VirtualClock`] and assertion helpers.
pub struct TestHarness<Ctx: 'static, S: 'static, E: Event> {
    clock: VirtualClock,
    machine: StateMachine<Ctx, S, E>,
}

impl<Ctx, S, E> TestHarness<Ctx, S, E>
where
    Ctx: Send + 'static,
    S: Clone + Eq + Hash + Debug + Send + Sync + 'static,
    E: Event,
{
    /// Builds a running machine without running initial actions.
    pub fn new(model: CompiledModel<Ctx, S, E>, ctx: Ctx) -> Self {
        Self::with_clock(model, ctx, VirtualClock::new())
    }

    /// Builds a running machine on a caller-provided virtual clock.
    pub fn with_clock(model: CompiledModel<Ctx, S, E>, ctx: Ctx, clock: VirtualClock) -> Self {
        let machine = StateMachine::new(model, ctx).with_clock(clock.clone());
        Self { clock, machine }
    }

    /// Builds an uninitialized machine. Call [`Self::start`] to enter it.
    pub fn uninitialized(model: CompiledModel<Ctx, S, E>, ctx: Ctx) -> Self {
        Self::uninitialized_with_clock(model, ctx, VirtualClock::new())
    }

    /// Builds an uninitialized machine on a caller-provided virtual clock.
    pub fn uninitialized_with_clock(
        model: CompiledModel<Ctx, S, E>,
        ctx: Ctx,
        clock: VirtualClock,
    ) -> Self {
        let machine = StateMachine::uninitialized(model, ctx).with_clock(clock.clone());
        Self { clock, machine }
    }

    pub fn start(&mut self) -> Result<(), StartError> {
        self.machine.start()
    }

    pub fn stop(&mut self) {
        self.machine.stop();
    }

    pub fn reset(&mut self) {
        self.machine.reset();
    }

    pub fn send(&mut self, event: impl Into<EventEnvelope<E>>) -> Result<SendReport<S>, SendError> {
        self.machine.send(event)
    }

    /// Advances virtual time, then polls timers and drains queued follow-ups.
    pub fn advance(&mut self, duration: Duration) -> Result<AdvanceReport<S>, SendError> {
        self.clock.advance(duration);
        self.poll_due()
    }

    pub(crate) fn poll_due(&mut self) -> Result<AdvanceReport<S>, SendError> {
        let timers = self.machine.poll_timers()?;
        let follow_ups = self.machine.drain()?;
        Ok(AdvanceReport { timers, follow_ups })
    }

    pub fn machine(&self) -> &StateMachine<Ctx, S, E> {
        &self.machine
    }

    pub fn machine_mut(&mut self) -> &mut StateMachine<Ctx, S, E> {
        &mut self.machine
    }

    pub fn ctx(&self) -> &Ctx {
        self.machine.ctx()
    }

    pub fn ctx_mut(&mut self) -> &mut Ctx {
        self.machine.ctx_mut()
    }

    pub fn current_state(&self) -> Option<&S> {
        self.machine.current_state()
    }

    pub fn lifecycle(&self) -> LifecycleState {
        self.machine.lifecycle()
    }

    pub fn is_running(&self) -> bool {
        self.machine.is_running()
    }

    pub fn is_stopped(&self) -> bool {
        self.machine.is_stopped()
    }

    pub fn is_terminated(&self) -> bool {
        self.machine.is_terminated()
    }

    pub fn next_deadline(&self) -> Option<Instant> {
        self.machine.next_deadline()
    }

    pub fn snapshot(&self, id: MachineId) -> MachineSnapshot<Ctx, S, E>
    where
        Ctx: Clone,
    {
        self.machine.snapshot(id)
    }

    pub fn assert_state(&self, expected: &S) {
        assert_eq!(
            self.machine.current_state(),
            Some(expected),
            "expected current state {expected:?}"
        );
    }

    pub fn assert_active(&self, state: &S) {
        assert!(
            self.machine.is_active(state),
            "expected state {state:?} to be active"
        );
    }

    pub fn assert_inactive(&self, state: &S) {
        assert!(
            !self.machine.is_active(state),
            "expected state {state:?} to be inactive"
        );
    }

    pub fn assert_lifecycle(&self, expected: LifecycleState) {
        assert_eq!(
            self.machine.lifecycle(),
            expected,
            "expected lifecycle {expected:?}"
        );
    }

    /// Captures a snapshot and runs assertions against it.
    pub fn assert_snapshot<F>(&self, id: MachineId, check: F)
    where
        Ctx: Clone,
        F: FnOnce(&MachineSnapshot<Ctx, S, E>),
    {
        let snapshot = self.machine.snapshot(id);
        check(&snapshot);
    }
}
