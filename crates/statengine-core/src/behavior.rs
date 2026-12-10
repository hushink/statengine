use core::fmt;

use crate::compat::*;
use crate::configuration::TransitionId;
use crate::context::{ActionCtx, GuardCtx};
use crate::event::Event;

pub(crate) type GuardRef<Ctx, S, E> = Arc<dyn Guard<Ctx, S, E>>;
pub(crate) type ActionRef<Ctx, S, E> = Arc<dyn Action<Ctx, S, E>>;

/// A pure predicate attached to a transition.
///
/// Guards must not mutate the context. Closures with the matching signature
/// implement this trait automatically.
pub trait Guard<Ctx, S, E: Event>: Send + Sync + 'static {
    fn evaluate(&self, cx: &Ctx, ctx: &GuardCtx<S, E>) -> bool;
}

impl<Ctx, S, E, F> Guard<Ctx, S, E> for F
where
    E: Event,
    F: Fn(&Ctx, &GuardCtx<S, E>) -> bool + Send + Sync + 'static,
{
    fn evaluate(&self, cx: &Ctx, ctx: &GuardCtx<S, E>) -> bool {
        self(cx, ctx)
    }
}

/// A fallible side effect attached to a transition or state.
pub trait Action<Ctx, S, E: Event>: Send + Sync + 'static {
    fn execute(&self, cx: &mut Ctx, ctx: &mut ActionCtx<S, E>) -> Result<(), ActionError>;
}

impl<Ctx, S, E, F> Action<Ctx, S, E> for F
where
    E: Event,
    F: Fn(&mut Ctx, &mut ActionCtx<S, E>) -> Result<(), ActionError> + Send + Sync + 'static,
{
    fn execute(&self, cx: &mut Ctx, ctx: &mut ActionCtx<S, E>) -> Result<(), ActionError> {
        self(cx, ctx)
    }
}

/// Where in a transition an action ran.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ActionPhase {
    Initial,
    Exit,
    Transition,
    Entry,
    ErrorHandling,
    Persistence,
}

/// A failure returned by a user action.
#[derive(Debug, Clone)]
pub struct ActionError {
    phase: ActionPhase,
    transition: Option<TransitionId>,
    message: String,
    source: Option<Arc<dyn core::error::Error + Send + Sync>>,
}

impl ActionError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            phase: ActionPhase::Transition,
            transition: None,
            message: message.into(),
            source: None,
        }
    }

    pub fn with_source(
        message: impl Into<String>,
        source: Arc<dyn core::error::Error + Send + Sync>,
    ) -> Self {
        Self {
            phase: ActionPhase::Transition,
            transition: None,
            message: message.into(),
            source: Some(source),
        }
    }

    pub fn phase(&self) -> ActionPhase {
        self.phase
    }

    pub fn transition(&self) -> Option<TransitionId> {
        self.transition
    }

    pub fn message(&self) -> &str {
        &self.message
    }

    pub fn source_error(&self) -> Option<&(dyn core::error::Error + Send + Sync)> {
        self.source.as_deref()
    }

    pub(crate) fn annotate(&mut self, phase: ActionPhase, transition: TransitionId) {
        self.phase = phase;
        self.transition = Some(transition);
    }
}

impl fmt::Display for ActionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl core::error::Error for ActionError {}

pub(crate) struct StateBehavior<Ctx, S, E: Event> {
    pub(crate) entry: Option<ActionRef<Ctx, S, E>>,
    pub(crate) exit: Option<ActionRef<Ctx, S, E>>,
    pub(crate) on_error: Option<ActionRef<Ctx, S, E>>,
    pub(crate) deferred: Vec<E::Key>,
}

pub(crate) struct TransitionBehavior<Ctx, S, E: Event> {
    pub(crate) guard: Option<GuardRef<Ctx, S, E>>,
    pub(crate) action: Option<ActionRef<Ctx, S, E>>,
    pub(crate) on_error: Option<ActionRef<Ctx, S, E>>,
}
