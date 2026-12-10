use core::fmt;
use core::fmt::Debug;
use core::hash::Hash;
use std::collections::HashMap;
use std::time::Duration;

use statengine_core::{CompiledModel, Event, SendError, SendReport};

use crate::clock::VirtualClock;
use crate::harness::{AdvanceReport, TestHarness};

/// One step of a [`TestPlan`].
pub enum PlanStep<E> {
    Send { machine: String, event: E },
    Advance(Duration),
}

impl<E> PlanStep<E> {
    pub fn send(machine: impl Into<String>, event: E) -> Self {
        Self::Send {
            machine: machine.into(),
            event,
        }
    }

    pub fn advance(duration: Duration) -> Self {
        Self::Advance(duration)
    }
}

/// What happened during one plan step.
pub struct PlanStepReport<S> {
    index: usize,
    machine: Option<String>,
    duration: Option<Duration>,
    send: Option<SendReport<S>>,
    advances: Vec<(String, AdvanceReport<S>)>,
}

impl<S> PlanStepReport<S> {
    pub fn index(&self) -> usize {
        self.index
    }

    /// The machine targeted by a send step.
    pub fn machine(&self) -> Option<&str> {
        self.machine.as_deref()
    }

    /// The duration of an advance step.
    pub fn duration(&self) -> Option<Duration> {
        self.duration
    }

    pub fn send(&self) -> Option<&SendReport<S>> {
        self.send.as_ref()
    }

    /// Per-machine reports produced by an advance step, sorted by machine name.
    pub fn advance_reports(&self) -> &[(String, AdvanceReport<S>)] {
        &self.advances
    }
}

/// The report of a completed plan run.
pub struct PlanReport<S> {
    steps: Vec<PlanStepReport<S>>,
}

impl<S> PlanReport<S> {
    pub fn steps(&self) -> &[PlanStepReport<S>] {
        &self.steps
    }

    pub fn step(&self, index: usize) -> Option<&PlanStepReport<S>> {
        self.steps.get(index)
    }

    pub fn len(&self) -> usize {
        self.steps.len()
    }

    pub fn is_empty(&self) -> bool {
        self.steps.is_empty()
    }
}

/// Why a plan failed to run.
#[derive(Debug)]
#[non_exhaustive]
pub enum PlanError {
    UnknownMachine(String),
    Send(SendError),
}

impl fmt::Display for PlanError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownMachine(name) => write!(f, "plan references unknown machine `{name}`"),
            Self::Send(error) => write!(f, "plan step failed: {error}"),
        }
    }
}

impl std::error::Error for PlanError {}

/// A multi-machine scenario driven by named steps.
///
/// Every machine added to the plan shares one virtual clock, so a single
/// `Advance` step moves all machines through the same point in time.
pub struct TestPlan<Ctx: 'static, S: 'static, E: Event> {
    clock: VirtualClock,
    machines: HashMap<String, TestHarness<Ctx, S, E>>,
}

impl<Ctx, S, E> Default for TestPlan<Ctx, S, E>
where
    Ctx: Send + 'static,
    S: Clone + Eq + Hash + Debug + Send + Sync + 'static,
    E: Event,
{
    fn default() -> Self {
        Self::new()
    }
}

impl<Ctx, S, E> TestPlan<Ctx, S, E>
where
    Ctx: Send + 'static,
    S: Clone + Eq + Hash + Debug + Send + Sync + 'static,
    E: Event,
{
    pub fn new() -> Self {
        Self::with_clock(VirtualClock::new())
    }

    pub fn with_clock(clock: VirtualClock) -> Self {
        Self {
            clock,
            machines: HashMap::new(),
        }
    }

    /// Adds a running machine that shares the plan clock.
    pub fn add(
        &mut self,
        name: impl Into<String>,
        model: CompiledModel<Ctx, S, E>,
        ctx: Ctx,
    ) -> &mut Self {
        let harness = TestHarness::with_clock(model, ctx, self.clock.clone());
        self.machines.insert(name.into(), harness);
        self
    }

    /// Adds an uninitialized machine that shares the plan clock.
    pub fn add_uninitialized(
        &mut self,
        name: impl Into<String>,
        model: CompiledModel<Ctx, S, E>,
        ctx: Ctx,
    ) -> &mut Self {
        let harness = TestHarness::uninitialized_with_clock(model, ctx, self.clock.clone());
        self.machines.insert(name.into(), harness);
        self
    }

    pub fn harness(&self, name: &str) -> Option<&TestHarness<Ctx, S, E>> {
        self.machines.get(name)
    }

    pub fn harness_mut(&mut self, name: &str) -> Option<&mut TestHarness<Ctx, S, E>> {
        self.machines.get_mut(name)
    }

    /// Runs steps in order and records one report per step.
    pub fn run<I>(&mut self, steps: I) -> Result<PlanReport<S>, PlanError>
    where
        I: IntoIterator<Item = PlanStep<E>>,
    {
        let mut reports = Vec::new();

        for (index, step) in steps.into_iter().enumerate() {
            match step {
                PlanStep::Send { machine, event } => {
                    let harness = self
                        .machines
                        .get_mut(&machine)
                        .ok_or_else(|| PlanError::UnknownMachine(machine.clone()))?;
                    let send = harness.send(event).map_err(PlanError::Send)?;
                    reports.push(PlanStepReport {
                        index,
                        machine: Some(machine),
                        duration: None,
                        send: Some(send),
                        advances: Vec::new(),
                    });
                }
                PlanStep::Advance(duration) => {
                    self.clock.advance(duration);

                    let mut names: Vec<String> = self.machines.keys().cloned().collect();
                    names.sort();
                    let mut advances = Vec::new();
                    for name in names {
                        let harness = self
                            .machines
                            .get_mut(&name)
                            .expect("name came from the machine map");
                        if harness.is_running() {
                            let report = harness.poll_due().map_err(PlanError::Send)?;
                            advances.push((name, report));
                        }
                    }

                    reports.push(PlanStepReport {
                        index,
                        machine: None,
                        duration: Some(duration),
                        send: None,
                        advances,
                    });
                }
            }
        }

        Ok(PlanReport { steps: reports })
    }
}
