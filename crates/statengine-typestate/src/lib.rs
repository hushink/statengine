//! Typestate facade for `statengine`.
//!
//! The runtime state enum remains the source of truth. [`TypedMachine`] wraps a
//! [`statengine_core::StateMachine`] and tracks its root state through a marker
//! type implementing [`StateTag`]. Transitions are checked at runtime, and a
//! mismatch returns the machine so callers can recover.
//!
//! ```ignore
//! state_tag!(Draft => OrderState, Draft);
//!
//! let machine: TypedMachine<_, OrderState, OrderEv, Draft> =
//!     TypedMachine::started(model, ctx)?;
//! let (machine, report) = machine.fire::<Paid>(OrderEv::Pay)?;
//! ```

use core::fmt::{self, Debug};
use core::hash::Hash;
use core::marker::PhantomData;

use statengine_core::{
    CompiledModel, Event, EventEnvelope, SendError, SendReport, StartError, StateMachine,
};

/// Maps a marker type to one runtime state.
pub trait StateTag<S> {
    /// The runtime state represented by this tag.
    fn state() -> S;
}

/// A machine whose current root state is tracked by the `Tag` marker type.
pub struct TypedMachine<Ctx: 'static, S: 'static, E: Event, Tag> {
    machine: StateMachine<Ctx, S, E>,
    _tag: PhantomData<fn() -> Tag>,
}

/// Return type of [`TypedMachine::fire`].
pub type FireResult<Ctx, S, E, Next> =
    Result<(TypedMachine<Ctx, S, E, Next>, SendReport<S>), FacadeError<Ctx, S, E>>;

impl<Ctx, S, E, Tag> TypedMachine<Ctx, S, E, Tag>
where
    Ctx: Send + 'static,
    S: Clone + Eq + Hash + Debug + Send + Sync + 'static,
    E: Event,
    Tag: StateTag<S>,
{
    /// Wraps an existing machine after checking its current root state.
    pub fn from_machine(machine: StateMachine<Ctx, S, E>) -> Result<Self, FacadeError<Ctx, S, E>> {
        Self::check(machine, Tag::state())
    }

    /// Builds an uninitialized machine and checks the tag against its state.
    pub fn uninitialized(
        model: CompiledModel<Ctx, S, E>,
        ctx: Ctx,
    ) -> Result<Self, FacadeError<Ctx, S, E>> {
        Self::check(StateMachine::uninitialized(model, ctx), Tag::state())
    }

    /// Builds a running machine with the legacy constructor and checks the tag.
    pub fn new(model: CompiledModel<Ctx, S, E>, ctx: Ctx) -> Result<Self, FacadeError<Ctx, S, E>> {
        Self::check(StateMachine::new(model, ctx), Tag::state())
    }

    /// Builds and starts a machine, then checks the tag.
    pub fn started(
        model: CompiledModel<Ctx, S, E>,
        ctx: Ctx,
    ) -> Result<Self, FacadeError<Ctx, S, E>> {
        let mut machine = StateMachine::uninitialized(model, ctx);
        if let Err(error) = machine.start() {
            return Err(FacadeError::Start {
                error,
                machine: Box::new(machine),
            });
        }
        Self::check(machine, Tag::state())
    }

    /// Sends an event and retags the machine as `Next`.
    ///
    /// When the runtime state does not become [`StateTag::state`] for `Next`,
    /// the machine and the send report are returned in
    /// [`FacadeError::StateMismatch`].
    pub fn fire<Next>(self, event: impl Into<EventEnvelope<E>>) -> FireResult<Ctx, S, E, Next>
    where
        Next: StateTag<S>,
    {
        let TypedMachine { mut machine, .. } = self;
        let report = match machine.send(event) {
            Ok(report) => report,
            Err(error) => {
                return Err(FacadeError::Send {
                    error,
                    machine: Box::new(machine),
                });
            }
        };
        let expected = Next::state();
        let actual = machine.current_state().cloned();
        if actual.as_ref() == Some(&expected) {
            Ok((
                TypedMachine {
                    machine,
                    _tag: PhantomData,
                },
                report,
            ))
        } else {
            Err(FacadeError::StateMismatch {
                expected,
                actual,
                machine: Box::new(machine),
                report: Some(Box::new(report)),
            })
        }
    }

    /// Sends an event that must keep the machine in the same tag.
    ///
    /// Internal and self transitions fit this method. When the event moves the
    /// machine to another state, [`FacadeError::StateMismatch`] returns it.
    pub fn send(
        self,
        event: impl Into<EventEnvelope<E>>,
    ) -> Result<(Self, SendReport<S>), FacadeError<Ctx, S, E>> {
        let TypedMachine { mut machine, .. } = self;
        let report = match machine.send(event) {
            Ok(report) => report,
            Err(error) => {
                return Err(FacadeError::Send {
                    error,
                    machine: Box::new(machine),
                });
            }
        };
        let expected = Tag::state();
        let actual = machine.current_state().cloned();
        if actual.as_ref() == Some(&expected) {
            Ok((
                TypedMachine {
                    machine,
                    _tag: PhantomData,
                },
                report,
            ))
        } else {
            Err(FacadeError::StateMismatch {
                expected,
                actual,
                machine: Box::new(machine),
                report: Some(Box::new(report)),
            })
        }
    }

    /// Consumes the facade and returns the runtime machine.
    pub fn into_inner(self) -> StateMachine<Ctx, S, E> {
        self.machine
    }

    pub fn machine(&self) -> &StateMachine<Ctx, S, E> {
        &self.machine
    }

    pub fn machine_mut(&mut self) -> &mut StateMachine<Ctx, S, E> {
        &mut self.machine
    }

    /// The current runtime root state.
    pub fn state(&self) -> Option<&S> {
        self.machine.current_state()
    }

    fn check(
        machine: StateMachine<Ctx, S, E>,
        expected: S,
    ) -> Result<Self, FacadeError<Ctx, S, E>> {
        let actual = machine.current_state().cloned();
        if actual.as_ref() == Some(&expected) {
            Ok(Self {
                machine,
                _tag: PhantomData,
            })
        } else {
            Err(FacadeError::StateMismatch {
                expected,
                actual,
                machine: Box::new(machine),
                report: None,
            })
        }
    }
}

/// A typestate facade failure.
///
/// Variants carry the runtime machine whenever it exists so callers can
/// recover instead of losing the machine.
pub enum FacadeError<Ctx: 'static, S: 'static, E: Event> {
    /// Starting the machine failed.
    Start {
        error: StartError,
        machine: Box<StateMachine<Ctx, S, E>>,
    },
    /// The machine rejected the event fatally.
    Send {
        error: SendError,
        machine: Box<StateMachine<Ctx, S, E>>,
    },
    /// The runtime state did not match the tag.
    StateMismatch {
        expected: S,
        actual: Option<S>,
        machine: Box<StateMachine<Ctx, S, E>>,
        report: Option<Box<SendReport<S>>>,
    },
}

impl<Ctx: 'static, S: Debug + 'static, E: Event> fmt::Debug for FacadeError<Ctx, S, E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Start { error, .. } => f
                .debug_struct("Start")
                .field("error", error)
                .finish_non_exhaustive(),
            Self::Send { error, .. } => f
                .debug_struct("Send")
                .field("error", error)
                .finish_non_exhaustive(),
            Self::StateMismatch {
                expected, actual, ..
            } => f
                .debug_struct("StateMismatch")
                .field("expected", expected)
                .field("actual", actual)
                .finish_non_exhaustive(),
        }
    }
}

impl<Ctx: 'static, S: Debug + 'static, E: Event> fmt::Display for FacadeError<Ctx, S, E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Start { error, .. } => write!(f, "start failed: {error}"),
            Self::Send { error, .. } => write!(f, "send failed: {error}"),
            Self::StateMismatch {
                expected, actual, ..
            } => write!(f, "expected state {expected:?}, machine is in {actual:?}"),
        }
    }
}

impl<Ctx: 'static, S: Debug + 'static, E: Event> std::error::Error for FacadeError<Ctx, S, E> {}

/// Declares a [`StateTag`] marker for a unit state variant.
///
/// ```ignore
/// state_tag!(Draft => OrderState, Draft);
/// ```
#[macro_export]
macro_rules! state_tag {
    ($vis:vis $tag:ident => $state:ty, $variant:ident) => {
        $vis struct $tag;

        impl $crate::StateTag<$state> for $tag {
            fn state() -> $state {
                <$state>::$variant
            }
        }
    };
}
