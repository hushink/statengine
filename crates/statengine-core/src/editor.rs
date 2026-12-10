//! Runtime model replacement.
//!
//! [`ModelEditor`] rebuilds the compiled model and swaps it into a machine
//! atomically: if the new model cannot represent the current active
//! configuration or recorded history, the machine is left unchanged.

use core::fmt::{self, Debug};
use core::hash::Hash;

use crate::configuration::RegionKey;
use crate::event::Event;
use crate::model::CompiledModel;
use crate::runtime::StateMachine;

/// Why a model replacement was rejected.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ModelReplaceError<S> {
    /// An active state is not a direct child of its active region in the new model.
    InactiveState(S),
    /// An active region is not declared in the new model.
    UnknownRegion(RegionKey<S>),
    /// A recorded history state is not declared in the new model.
    UnknownHistoryState(S),
    /// A recorded history region is not declared in the new model.
    UnknownHistoryRegion(RegionKey<S>),
}

impl<S: Debug> fmt::Display for ModelReplaceError<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InactiveState(state) => write!(
                f,
                "active state {state:?} is not valid in its region in the new model"
            ),
            Self::UnknownRegion(region) => {
                write!(
                    f,
                    "active region {region:?} is not declared in the new model"
                )
            }
            Self::UnknownHistoryState(state) => {
                write!(
                    f,
                    "history state {state:?} is not declared in the new model"
                )
            }
            Self::UnknownHistoryRegion(region) => {
                write!(
                    f,
                    "history region {region:?} is not declared in the new model"
                )
            }
        }
    }
}

impl<S: Debug> core::error::Error for ModelReplaceError<S> {}

/// Applies a rebuilt model to an existing machine.
pub struct ModelEditor<Ctx: 'static, S: 'static, E: Event> {
    model: CompiledModel<Ctx, S, E>,
}

impl<Ctx: 'static, S: 'static, E: Event> ModelEditor<Ctx, S, E> {
    pub fn new(model: CompiledModel<Ctx, S, E>) -> Self {
        Self { model }
    }

    /// Atomically replaces `machine`'s model.
    ///
    /// Active timers are cancelled and re-armed from the new model. When the
    /// machine is stopped, the re-armed timers stay suspended until `start`.
    /// On error the machine keeps its previous model, configuration, history,
    /// and timers.
    pub fn apply(self, machine: &mut StateMachine<Ctx, S, E>) -> Result<(), ModelReplaceError<S>>
    where
        Ctx: Send + 'static,
        S: Clone + Eq + Hash + Debug + Send + Sync + 'static,
    {
        machine.replace_model(self.model)
    }
}
