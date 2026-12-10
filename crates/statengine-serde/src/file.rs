use std::fmt::Write as _;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde::de::DeserializeOwned;
use statengine_core::{Event, MachineId, MachineSnapshot, PersistError, Persister};

/// A persister that stores JSON snapshots as one file per machine.
pub struct FilePersister {
    root: PathBuf,
}

impl FilePersister {
    /// Opens (and creates) a snapshot directory.
    pub fn new(root: impl Into<PathBuf>) -> Result<Self, PersistError> {
        let root = root.into();
        fs::create_dir_all(&root).map_err(backend)?;
        Ok(Self { root })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn path(&self, id: &MachineId) -> PathBuf {
        self.root.join(file_name(id))
    }
}

impl<Ctx, S, E> Persister<Ctx, S, E> for FilePersister
where
    Ctx: Serialize + DeserializeOwned + Send + 'static,
    S: Serialize + DeserializeOwned + Eq + std::hash::Hash + Send + Sync + 'static,
    E: Event + Serialize + DeserializeOwned,
{
    fn save(
        &mut self,
        id: &MachineId,
        expected_revision: u64,
        snapshot: MachineSnapshot<Ctx, S, E>,
    ) -> Result<u64, PersistError> {
        let path = self.path(id);
        let actual = match fs::read_to_string(&path) {
            Ok(encoded) => serde_json::from_str::<MachineSnapshot<Ctx, S, E>>(&encoded)
                .map_err(backend)?
                .revision(),
            Err(error) if error.kind() == ErrorKind::NotFound => 0,
            Err(error) => return Err(backend(error)),
        };
        if actual != expected_revision {
            return Err(PersistError::revision_conflict(expected_revision, actual));
        }

        let next = expected_revision
            .checked_add(1)
            .ok_or_else(|| PersistError::backend("revision overflow"))?;
        let encoded = serde_json::to_string(&snapshot.with_revision(next)).map_err(backend)?;
        fs::write(&path, encoded).map_err(backend)?;
        Ok(next)
    }

    fn load(&mut self, id: &MachineId) -> Result<Option<MachineSnapshot<Ctx, S, E>>, PersistError> {
        match fs::read_to_string(self.path(id)) {
            Ok(encoded) => Ok(Some(serde_json::from_str(&encoded).map_err(backend)?)),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(error) => Err(backend(error)),
        }
    }

    fn delete(&mut self, id: &MachineId) -> Result<(), PersistError> {
        match fs::remove_file(self.path(id)) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
            Err(error) => Err(backend(error)),
        }
    }
}

fn file_name(id: &MachineId) -> String {
    let mut name = String::with_capacity(id.as_str().len() * 2 + 5);
    for byte in id.as_str().as_bytes() {
        let _ = write!(name, "{byte:02x}");
    }
    name.push_str(".json");
    name
}

fn backend(error: impl std::fmt::Display) -> PersistError {
    PersistError::backend(error.to_string())
}
