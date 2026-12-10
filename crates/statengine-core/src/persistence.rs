use core::fmt;

use crate::compat::*;
use crate::event::Event;
use crate::model::ModelFingerprint;
use crate::snapshot::MachineSnapshot;

/// Stable identity of one machine instance.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct MachineId(Arc<str>);

impl MachineId {
    pub fn new(id: impl Into<Arc<str>>) -> Self {
        Self(id.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for MachineId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Storage backend for machine snapshots.
///
/// `save` must assign revision `expected_revision + 1`, stamp the snapshot with
/// it via [`MachineSnapshot::with_revision`], and reject saves whose expected
/// revision does not match the stored one.
pub trait Persister<Ctx, S, E: Event>: Send + 'static {
    fn save(
        &mut self,
        id: &MachineId,
        expected_revision: u64,
        snapshot: MachineSnapshot<Ctx, S, E>,
    ) -> Result<u64, PersistError>;

    fn load(&mut self, id: &MachineId) -> Result<Option<MachineSnapshot<Ctx, S, E>>, PersistError>;

    fn delete(&mut self, id: &MachineId) -> Result<(), PersistError>;
}

impl<Ctx: 'static, S: 'static, E: Event + 'static> Persister<Ctx, S, E>
    for Box<dyn Persister<Ctx, S, E>>
{
    fn save(
        &mut self,
        id: &MachineId,
        expected_revision: u64,
        snapshot: MachineSnapshot<Ctx, S, E>,
    ) -> Result<u64, PersistError> {
        self.as_mut().save(id, expected_revision, snapshot)
    }

    fn load(&mut self, id: &MachineId) -> Result<Option<MachineSnapshot<Ctx, S, E>>, PersistError> {
        self.as_mut().load(id)
    }

    fn delete(&mut self, id: &MachineId) -> Result<(), PersistError> {
        self.as_mut().delete(id)
    }
}

/// When machine state is persisted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum PersistenceMode {
    /// The caller saves snapshots explicitly.
    #[default]
    Manual,
    /// Successful transitions save before the configuration is committed.
    CommitHook,
}

/// A persistence backend failure.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum PersistError {
    /// The stored revision did not match the caller's expectation.
    RevisionConflict { expected: u64, actual: u64 },
    /// No persistence backend is configured.
    NotConfigured,
    /// The backend failed for an implementation-specific reason.
    Backend(String),
}

impl fmt::Display for PersistError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::RevisionConflict { expected, actual } => {
                write!(f, "revision conflict: expected {expected}, stored {actual}")
            }
            Self::NotConfigured => f.write_str("persistence is not configured"),
            Self::Backend(message) => write!(f, "persistence backend error: {message}"),
        }
    }
}

impl PersistError {
    /// Creates a backend error for adapter crates.
    pub fn backend(message: impl Into<String>) -> Self {
        Self::Backend(message.into())
    }

    /// Creates a revision conflict for adapter crates.
    pub fn revision_conflict(expected: u64, actual: u64) -> Self {
        Self::RevisionConflict { expected, actual }
    }
}

impl core::error::Error for PersistError {}

/// Why a snapshot could not be restored.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum RestoreError {
    FormatVersion {
        expected: u32,
        actual: u32,
    },
    ModelFingerprint {
        expected: ModelFingerprint,
        actual: ModelFingerprint,
    },
}

impl fmt::Display for RestoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::FormatVersion { expected, actual } => {
                write!(
                    f,
                    "snapshot format version mismatch: expected {expected}, got {actual}"
                )
            }
            Self::ModelFingerprint { expected, actual } => write!(
                f,
                "snapshot model fingerprint mismatch: expected {}, got {}",
                expected.get(),
                actual.get()
            ),
        }
    }
}

impl core::error::Error for RestoreError {}

/// A process-local persister used for tests and single-process services.
pub struct InMemoryPersister<Ctx, S, E: Event> {
    snapshots: HashMap<MachineId, MachineSnapshot<Ctx, S, E>>,
}

impl<Ctx, S, E: Event> InMemoryPersister<Ctx, S, E> {
    pub fn new() -> Self {
        Self {
            snapshots: HashMap::new(),
        }
    }
}

impl<Ctx, S, E: Event> Default for InMemoryPersister<Ctx, S, E> {
    fn default() -> Self {
        Self::new()
    }
}

impl<Ctx, S, E> Persister<Ctx, S, E> for InMemoryPersister<Ctx, S, E>
where
    Ctx: Clone + Send + 'static,
    S: Clone + Send + Sync + 'static,
    E: Event,
{
    fn save(
        &mut self,
        id: &MachineId,
        expected_revision: u64,
        snapshot: MachineSnapshot<Ctx, S, E>,
    ) -> Result<u64, PersistError> {
        let actual = self.snapshots.get(id).map(MachineSnapshot::revision);
        match actual {
            None if expected_revision != 0 => {
                return Err(PersistError::RevisionConflict {
                    expected: expected_revision,
                    actual: 0,
                });
            }
            Some(actual) if actual != expected_revision => {
                return Err(PersistError::RevisionConflict {
                    expected: expected_revision,
                    actual,
                });
            }
            _ => {}
        }

        let next = expected_revision
            .checked_add(1)
            .ok_or_else(|| PersistError::Backend("revision overflow".to_string()))?;
        self.snapshots
            .insert(id.clone(), snapshot.with_revision(next));
        Ok(next)
    }

    fn load(&mut self, id: &MachineId) -> Result<Option<MachineSnapshot<Ctx, S, E>>, PersistError> {
        Ok(self.snapshots.get(id).cloned())
    }

    fn delete(&mut self, id: &MachineId) -> Result<(), PersistError> {
        self.snapshots.remove(id);
        Ok(())
    }
}
