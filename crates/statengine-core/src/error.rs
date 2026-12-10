use core::fmt;

use crate::compat::*;
use crate::configuration::RegionKey;

/// Severity of a model validation issue.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Severity {
    /// The model cannot be built.
    Error,
    /// The model can be built, but the issue is worth reporting.
    Warning,
}

/// Stable code identifying a model validation issue.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum IssueCode {
    MissingInitial,
    DuplicateInitial,
    DuplicateState,
    UnknownTransitionSource,
    UnknownTransitionTarget,
    ExternalTransitionWithoutTarget,
    LocalTransitionWithoutTarget,
    MissingRegionInitial,
    DuplicateRegion,
    UnknownRegionInitial,
    CrossRegionTransition,
    CompositeWithoutRegions,
    PseudoStateAsInitial,
    ChoiceWithoutElse,
    UnknownPseudoTarget,
    UnsupportedPseudoTarget,
    PseudoTargetCycle,
    ForkTargetsMustDiverge,
    JoinSourcesMustDiverge,
    JoinWithoutTarget,
}

/// Where in the model an issue was found.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum IssueLocation<S> {
    State(S),
    Region(RegionKey<S>),
    Transition { source: S, target: Option<S> },
}

/// One problem found while validating a model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelIssue<S> {
    pub severity: Severity,
    pub code: IssueCode,
    pub location: Option<IssueLocation<S>>,
    pub message: String,
}

impl<S> ModelIssue<S> {
    pub(crate) fn error(
        code: IssueCode,
        location: Option<IssueLocation<S>>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            severity: Severity::Error,
            code,
            location,
            message: message.into(),
        }
    }
}

/// All issues collected while building a model.
///
/// A build fails only when it contains at least one [`Severity::Error`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildError<S> {
    issues: Vec<ModelIssue<S>>,
}

impl<S> BuildError<S> {
    pub(crate) fn new(issues: Vec<ModelIssue<S>>) -> Self {
        Self { issues }
    }

    /// Every issue found during the build, in discovery order.
    pub fn issues(&self) -> &[ModelIssue<S>] {
        &self.issues
    }

    pub fn is_empty(&self) -> bool {
        self.issues.is_empty()
    }

    pub fn into_issues(self) -> Vec<ModelIssue<S>> {
        self.issues
    }
}

impl<S: fmt::Debug> fmt::Display for BuildError<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "state machine model is invalid ({} issue(s))",
            self.issues.len()
        )?;
        for issue in &self.issues {
            writeln!(
                f,
                "- {:?} {:?}: {}",
                issue.severity, issue.code, issue.message
            )?;
        }
        Ok(())
    }
}

impl<S: fmt::Debug + 'static> core::error::Error for BuildError<S> {}
