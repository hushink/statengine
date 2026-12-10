use core::fmt::{self, Debug};
use core::hash::Hash;

use crate::clock::Clock;
#[cfg(feature = "std")]
use crate::clock::StdClock;
use crate::compat::*;
use crate::event::Event;
use crate::lifecycle::StartError;
use crate::listener::{Interceptor, Listener};
use crate::model::CompiledModel;
use crate::persistence::RestoreError;
#[cfg(feature = "std")]
use crate::persistence::{MachineId, PersistenceMode, Persister};
use crate::runtime::StateMachine;
use crate::snapshot::MachineSnapshot;
use crate::timer::TimerPolicy;

/// A failure while building or restoring a persistent machine.
#[derive(Debug)]
#[non_exhaustive]
pub enum FactoryError {
    /// No default persister was configured on the factory.
    PersistenceNotConfigured,
    Restore(RestoreError),
    Start(StartError),
}

impl fmt::Display for FactoryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PersistenceNotConfigured => {
                f.write_str("factory has no default persistence configured")
            }
            Self::Restore(error) => write!(f, "factory restore failed: {error}"),
            Self::Start(error) => write!(f, "factory start failed: {error}"),
        }
    }
}

impl core::error::Error for FactoryError {}

#[cfg(feature = "std")]
type PersisterProvider<Ctx, S, E> = Arc<dyn Fn() -> Box<dyn Persister<Ctx, S, E>> + Send + Sync>;

#[cfg(feature = "std")]
struct DefaultPersistence<Ctx, S, E: Event> {
    provider: PersisterProvider<Ctx, S, E>,
    mode: PersistenceMode,
}

/// Builds and restores machines from one shared compiled model.
pub struct MachineFactory<Ctx: 'static, S, E: Event> {
    model: Arc<CompiledModel<Ctx, S, E>>,
    listeners: Vec<Arc<dyn Listener<Ctx, S, E>>>,
    interceptors: Vec<Arc<dyn Interceptor<Ctx, S, E>>>,
    default_clock: Option<Arc<dyn Clock>>,
    default_timer_policy: TimerPolicy,
    #[cfg(feature = "std")]
    default_persistence: Option<DefaultPersistence<Ctx, S, E>>,
}

impl<Ctx, S, E> MachineFactory<Ctx, S, E>
where
    Ctx: Send + 'static,
    S: Clone + Eq + Hash + Debug + Send + Sync + 'static,
    E: Event,
{
    pub fn new(model: CompiledModel<Ctx, S, E>) -> Self {
        Self::from_shared(Arc::new(model))
    }

    pub fn from_shared(model: Arc<CompiledModel<Ctx, S, E>>) -> Self {
        Self {
            model,
            listeners: Vec::new(),
            interceptors: Vec::new(),
            default_clock: None,
            default_timer_policy: TimerPolicy::SkipMissed,
            #[cfg(feature = "std")]
            default_persistence: None,
        }
    }

    pub fn model(&self) -> &CompiledModel<Ctx, S, E> {
        &self.model
    }

    /// Sets the clock used by builds that do not pass an explicit clock.
    pub fn with_default_clock<C>(mut self, clock: C) -> Self
    where
        C: Clock + 'static,
    {
        self.default_clock = Some(Arc::new(clock));
        self
    }

    /// Sets the persister provider and mode used by persistent builds.
    #[cfg(feature = "std")]
    pub fn with_default_persistence<F, P>(mut self, provider: F, mode: PersistenceMode) -> Self
    where
        F: Fn() -> P + Send + Sync + 'static,
        P: Persister<Ctx, S, E> + 'static,
    {
        self.default_persistence = Some(DefaultPersistence {
            provider: Arc::new(move || Box::new(provider())),
            mode,
        });
        self
    }

    /// Sets the timer policy applied to every machine built by this factory.
    pub fn with_default_timer_policy(mut self, policy: TimerPolicy) -> Self {
        self.default_timer_policy = policy;
        self
    }

    /// Adds a listener attached to every machine built by this factory.
    pub fn with_listener<L>(mut self, listener: L) -> Self
    where
        L: Listener<Ctx, S, E>,
    {
        self.listeners.push(Arc::new(listener));
        self
    }

    /// Adds an interceptor attached to every machine built by this factory.
    pub fn with_interceptor<I>(mut self, interceptor: I) -> Self
    where
        I: Interceptor<Ctx, S, E>,
    {
        self.interceptors.push(Arc::new(interceptor));
        self
    }

    /// Builds a running machine without running initial actions.
    #[cfg(feature = "std")]
    pub fn build(&self, ctx: Ctx) -> StateMachine<Ctx, S, E> {
        match &self.default_clock {
            Some(clock) => self.build_with_clock(ctx, clock.clone()),
            None => self.build_with_clock(ctx, StdClock),
        }
    }

    /// Builds a running machine with an injected clock.
    pub fn build_with_clock<C>(&self, ctx: Ctx, clock: C) -> StateMachine<Ctx, S, E>
    where
        C: Clock + 'static,
    {
        self.attach(StateMachine::new_shared_with_clock(
            self.model.clone(),
            ctx,
            clock,
        ))
    }

    /// Builds an uninitialized machine.
    #[cfg(feature = "std")]
    pub fn build_uninitialized(&self, ctx: Ctx) -> StateMachine<Ctx, S, E> {
        match &self.default_clock {
            Some(clock) => self.build_uninitialized_with_clock(ctx, clock.clone()),
            None => self.build_uninitialized_with_clock(ctx, StdClock),
        }
    }

    /// Builds an uninitialized machine with an injected clock.
    pub fn build_uninitialized_with_clock<C>(&self, ctx: Ctx, clock: C) -> StateMachine<Ctx, S, E>
    where
        C: Clock + 'static,
    {
        self.attach(StateMachine::uninitialized_shared_with_clock(
            self.model.clone(),
            ctx,
            clock,
        ))
    }

    /// Builds an uninitialized machine and starts it.
    #[cfg(feature = "std")]
    pub fn build_started(&self, ctx: Ctx) -> Result<StateMachine<Ctx, S, E>, StartError> {
        match &self.default_clock {
            Some(clock) => self.build_started_with_clock(ctx, clock.clone()),
            None => self.build_started_with_clock(ctx, StdClock),
        }
    }

    /// Builds an uninitialized machine with a clock and starts it.
    pub fn build_started_with_clock<C>(
        &self,
        ctx: Ctx,
        clock: C,
    ) -> Result<StateMachine<Ctx, S, E>, StartError>
    where
        C: Clock + 'static,
    {
        let mut machine = self.build_uninitialized_with_clock(ctx, clock);
        machine.start()?;
        Ok(machine)
    }

    /// Restores a machine using the standard clock.
    #[cfg(feature = "std")]
    pub fn restore(
        &self,
        snapshot: MachineSnapshot<Ctx, S, E>,
    ) -> Result<StateMachine<Ctx, S, E>, RestoreError> {
        match &self.default_clock {
            Some(clock) => self.restore_with_clock(snapshot, clock.clone()),
            None => self.restore_with_clock(snapshot, StdClock),
        }
    }

    /// Restores a machine and re-arms its timers on `clock`.
    pub fn restore_with_clock<C>(
        &self,
        snapshot: MachineSnapshot<Ctx, S, E>,
        clock: C,
    ) -> Result<StateMachine<Ctx, S, E>, RestoreError>
    where
        C: Clock + 'static,
    {
        let machine = StateMachine::restore_shared_with_clock(self.model.clone(), snapshot, clock)?;
        let machine = self.attach(machine);
        for interceptor in &self.interceptors {
            interceptor.on_restore(machine.ctx());
        }
        Ok(machine)
    }

    /// Builds a running machine and attaches the default persister.
    #[cfg(feature = "std")]
    pub fn build_persistent(
        &self,
        ctx: Ctx,
        machine_id: MachineId,
    ) -> Result<StateMachine<Ctx, S, E>, FactoryError>
    where
        Ctx: Clone,
    {
        let machine = self.build(ctx);
        self.attach_default_persistence(machine, machine_id)
    }

    /// Builds an uninitialized machine and attaches the default persister.
    #[cfg(feature = "std")]
    pub fn build_uninitialized_persistent(
        &self,
        ctx: Ctx,
        machine_id: MachineId,
    ) -> Result<StateMachine<Ctx, S, E>, FactoryError>
    where
        Ctx: Clone,
    {
        let machine = self.build_uninitialized(ctx);
        self.attach_default_persistence(machine, machine_id)
    }

    /// Builds, attaches the default persister, and starts a machine.
    #[cfg(feature = "std")]
    pub fn build_started_persistent(
        &self,
        ctx: Ctx,
        machine_id: MachineId,
    ) -> Result<StateMachine<Ctx, S, E>, FactoryError>
    where
        Ctx: Clone,
    {
        let mut machine = self.build_uninitialized_persistent(ctx, machine_id)?;
        machine.start().map_err(FactoryError::Start)?;
        Ok(machine)
    }

    /// Restores a machine and attaches the default persister.
    ///
    /// The machine id is taken from the snapshot.
    #[cfg(feature = "std")]
    pub fn restore_persistent(
        &self,
        snapshot: MachineSnapshot<Ctx, S, E>,
    ) -> Result<StateMachine<Ctx, S, E>, FactoryError>
    where
        Ctx: Clone,
    {
        let machine_id = snapshot.machine_id().clone();
        let machine = self.restore(snapshot).map_err(FactoryError::Restore)?;
        self.attach_default_persistence(machine, machine_id)
    }

    #[cfg(feature = "std")]
    fn attach_default_persistence(
        &self,
        machine: StateMachine<Ctx, S, E>,
        machine_id: MachineId,
    ) -> Result<StateMachine<Ctx, S, E>, FactoryError>
    where
        Ctx: Clone,
    {
        let Some(default) = &self.default_persistence else {
            return Err(FactoryError::PersistenceNotConfigured);
        };
        Ok(machine.with_persistence(machine_id, (default.provider)(), default.mode))
    }

    fn attach(&self, mut machine: StateMachine<Ctx, S, E>) -> StateMachine<Ctx, S, E> {
        machine = machine.with_timer_policy(self.default_timer_policy);
        for listener in &self.listeners {
            machine.add_listener_arc(listener.clone());
        }
        for interceptor in &self.interceptors {
            machine.add_interceptor_arc(interceptor.clone());
        }
        machine
    }
}
