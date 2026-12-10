use core::fmt;

use crate::behavior::ActionError;

/// Lifecycle position of a state machine instance.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum LifecycleState {
    Uninitialized,
    Running,
    Stopped,
    Terminated,
}

/// Why a machine could not be started.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum StartError {
    AlreadyRunning,
    Terminated,
    Action(ActionError),
}

impl fmt::Display for StartError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AlreadyRunning => f.write_str("state machine is already running"),
            Self::Terminated => f.write_str("state machine is terminated"),
            Self::Action(error) => write!(f, "initial action failed: {error}"),
        }
    }
}

impl core::error::Error for StartError {}
