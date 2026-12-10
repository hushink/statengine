//! Test harness and scenario plans for `statengine`.

pub mod clock;
pub mod harness;
pub mod plan;

#[cfg(feature = "proptest")]
pub mod prop;

#[cfg(feature = "trybuild")]
pub use trybuild;

pub use clock::VirtualClock;
pub use harness::{AdvanceReport, TestHarness};
pub use plan::{PlanError, PlanReport, PlanStep, PlanStepReport, TestPlan};
