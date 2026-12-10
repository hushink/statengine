//! redb-backed snapshot persistence for `statengine`.
//!
//! [`RedbPersister`] stores each machine snapshot as JSON in an embedded
//! [redb](https://docs.rs/redb) database and implements the core
//! [`statengine_core::Persister`] contract with optimistic revisions.

use core::fmt;
use core::hash::Hash;
use core::marker::PhantomData;
use std::path::Path;

use redb::{Database, ReadableDatabase, ReadableTable, TableDefinition};
use serde::Serialize;
use serde::de::DeserializeOwned;
use statengine_core::{Event, MachineId, MachineSnapshot, PersistError, Persister};

const SNAPSHOTS: TableDefinition<'static, &str, &[u8]> = TableDefinition::new("snapshots");

type SnapshotTypes<Ctx, S, E> = fn() -> (Ctx, S, E);

/// A redb-backed snapshot persister.
///
/// The database file is created on [`RedbPersister::open`]. Snapshots are
/// stored as JSON under the machine id; revisions follow the core
/// optimistic-concurrency contract.
pub struct RedbPersister<Ctx: 'static, S: 'static, E: Event> {
    database: Database,
    _marker: PhantomData<SnapshotTypes<Ctx, S, E>>,
}

impl<Ctx: 'static, S: 'static, E: Event> RedbPersister<Ctx, S, E> {
    /// Opens or creates a database at `path` and ensures the table exists.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, PersistError> {
        let database = Database::create(path).map_err(backend)?;
        let write = database.begin_write().map_err(backend)?;
        {
            let _table = write.open_table(SNAPSHOTS).map_err(backend)?;
        }
        write.commit().map_err(backend)?;
        Ok(Self {
            database,
            _marker: PhantomData,
        })
    }
}

impl<Ctx, S, E> Persister<Ctx, S, E> for RedbPersister<Ctx, S, E>
where
    Ctx: Clone + Send + Serialize + DeserializeOwned + 'static,
    S: Clone + Eq + Hash + Send + Sync + Serialize + DeserializeOwned + 'static,
    E: Event + Serialize + DeserializeOwned,
{
    fn save(
        &mut self,
        id: &MachineId,
        expected_revision: u64,
        snapshot: MachineSnapshot<Ctx, S, E>,
    ) -> Result<u64, PersistError> {
        let write = self.database.begin_write().map_err(backend)?;
        let next = {
            let mut table = write.open_table(SNAPSHOTS).map_err(backend)?;
            let actual = match table.get(id.as_str()).map_err(backend)? {
                Some(value) => decode::<Ctx, S, E>(value.value())?.revision(),
                None => 0,
            };
            if actual != expected_revision {
                return Err(PersistError::revision_conflict(expected_revision, actual));
            }

            let next = expected_revision
                .checked_add(1)
                .ok_or_else(|| PersistError::backend("revision overflow"))?;
            let stamped = snapshot.with_revision(next);
            let bytes = serde_json::to_vec(&stamped)
                .map_err(|error| PersistError::backend(format!("encode snapshot: {error}")))?;
            table
                .insert(id.as_str(), bytes.as_slice())
                .map_err(backend)?;
            next
        };
        write.commit().map_err(backend)?;
        Ok(next)
    }

    fn load(&mut self, id: &MachineId) -> Result<Option<MachineSnapshot<Ctx, S, E>>, PersistError> {
        let read = self.database.begin_read().map_err(backend)?;
        let table = read.open_table(SNAPSHOTS).map_err(backend)?;
        match table.get(id.as_str()).map_err(backend)? {
            Some(value) => Ok(Some(decode(value.value())?)),
            None => Ok(None),
        }
    }

    fn delete(&mut self, id: &MachineId) -> Result<(), PersistError> {
        let write = self.database.begin_write().map_err(backend)?;
        {
            let mut table = write.open_table(SNAPSHOTS).map_err(backend)?;
            table.remove(id.as_str()).map_err(backend)?;
        }
        write.commit().map_err(backend)?;
        Ok(())
    }
}

fn decode<Ctx, S, E>(bytes: &[u8]) -> Result<MachineSnapshot<Ctx, S, E>, PersistError>
where
    Ctx: DeserializeOwned,
    S: DeserializeOwned + Eq + Hash,
    E: Event + DeserializeOwned,
{
    serde_json::from_slice(bytes)
        .map_err(|error| PersistError::backend(format!("decode snapshot: {error}")))
}

fn backend(error: impl fmt::Display) -> PersistError {
    PersistError::backend(error.to_string())
}
