//! MySQL-backed snapshot persistence for `statengine`.
//!
//! [`MysqlPersister`] stores each machine snapshot as JSON in a MySQL table and
//! implements the core [`statengine_core::Persister`] contract with optimistic
//! revisions. Revisions are enforced with a conditional `UPDATE`; the initial
//! insert relies on the primary key to detect races.

use core::fmt;
use core::hash::Hash;
use core::marker::PhantomData;

use mysql::prelude::Queryable;
use serde::Serialize;
use serde::de::DeserializeOwned;
use statengine_core::{Event, MachineId, MachineSnapshot, PersistError, Persister};

type PersistTypes<Ctx, S, E> = fn() -> (Ctx, S, E);

/// A MySQL-backed snapshot persister.
///
/// The constructor creates the table when it does not exist. Snapshots are
/// stored as JSON in a `LONGBLOB` column keyed by the machine id.
pub struct MysqlPersister<Ctx: 'static, S: 'static, E: Event> {
    connection: mysql::Conn,
    table: String,
    _marker: PhantomData<PersistTypes<Ctx, S, E>>,
}

impl<Ctx: 'static, S: 'static, E: Event> MysqlPersister<Ctx, S, E> {
    /// Connects to `url` and uses the default `statengine_snapshots` table.
    pub fn connect(url: &str) -> Result<Self, PersistError> {
        Self::with_table(url, "statengine_snapshots")
    }

    /// Connects to `url` and uses a custom table, creating it if needed.
    pub fn with_table(url: &str, table: impl Into<String>) -> Result<Self, PersistError> {
        let table = table.into();
        if table.is_empty()
            || !table
                .chars()
                .all(|character| character.is_ascii_alphanumeric() || character == '_')
        {
            return Err(PersistError::backend(
                "table name must contain only ASCII letters, digits, and `_`",
            ));
        }

        let mut connection = mysql::Conn::new(url).map_err(backend)?;
        let create = format!(
            "CREATE TABLE IF NOT EXISTS `{table}` (\
             id VARCHAR(255) NOT NULL PRIMARY KEY, \
             revision BIGINT UNSIGNED NOT NULL, \
             data LONGBLOB NOT NULL\
             )"
        );
        connection.exec_drop(create, ()).map_err(backend)?;

        Ok(Self {
            connection,
            table,
            _marker: PhantomData,
        })
    }
}

impl<Ctx, S, E> Persister<Ctx, S, E> for MysqlPersister<Ctx, S, E>
where
    Ctx: Send + Serialize + DeserializeOwned + 'static,
    S: Clone + Eq + Hash + Send + Sync + Serialize + DeserializeOwned + 'static,
    E: Event + Serialize + DeserializeOwned,
{
    fn save(
        &mut self,
        id: &MachineId,
        expected_revision: u64,
        snapshot: MachineSnapshot<Ctx, S, E>,
    ) -> Result<u64, PersistError> {
        let next = expected_revision
            .checked_add(1)
            .ok_or_else(|| PersistError::backend("revision overflow"))?;
        let data = serde_json::to_vec(&snapshot.with_revision(next))
            .map_err(|error| PersistError::backend(format!("encode snapshot: {error}")))?;
        let table = self.table.clone();

        let update =
            format!("UPDATE `{table}` SET revision = ?, data = ? WHERE id = ? AND revision = ?");
        self.connection
            .exec_drop(
                update,
                (next, data.as_slice(), id.as_str(), expected_revision),
            )
            .map_err(backend)?;
        if self.connection.affected_rows() == 1 {
            return Ok(next);
        }

        let actual: Option<u64> = self
            .connection
            .exec_first(
                format!("SELECT revision FROM `{table}` WHERE id = ?"),
                (id.as_str(),),
            )
            .map_err(backend)?;

        match actual {
            None if expected_revision == 0 => {
                let insert = format!("INSERT INTO `{table}` (id, revision, data) VALUES (?, ?, ?)");
                match self
                    .connection
                    .exec_drop(insert, (id.as_str(), next, data.as_slice()))
                {
                    Ok(()) => Ok(next),
                    Err(mysql::Error::MySqlError(error)) if error.code == 1062 => {
                        Err(PersistError::revision_conflict(0, 1))
                    }
                    Err(error) => Err(backend(error)),
                }
            }
            None => Err(PersistError::revision_conflict(expected_revision, 0)),
            Some(actual) => Err(PersistError::revision_conflict(expected_revision, actual)),
        }
    }

    fn load(&mut self, id: &MachineId) -> Result<Option<MachineSnapshot<Ctx, S, E>>, PersistError> {
        let table = self.table.clone();
        let data: Option<Vec<u8>> = self
            .connection
            .exec_first(
                format!("SELECT data FROM `{table}` WHERE id = ?"),
                (id.as_str(),),
            )
            .map_err(backend)?;
        match data {
            Some(bytes) => Ok(Some(serde_json::from_slice(&bytes).map_err(|error| {
                PersistError::backend(format!("decode snapshot: {error}"))
            })?)),
            None => Ok(None),
        }
    }

    fn delete(&mut self, id: &MachineId) -> Result<(), PersistError> {
        let table = self.table.clone();
        self.connection
            .exec_drop(
                format!("DELETE FROM `{table}` WHERE id = ?"),
                (id.as_str(),),
            )
            .map_err(backend)?;
        Ok(())
    }
}

fn backend(error: impl fmt::Display) -> PersistError {
    PersistError::backend(error.to_string())
}
