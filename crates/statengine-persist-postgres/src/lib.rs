//! PostgreSQL-backed snapshot persistence for `statengine`.
//!
//! [`PostgresPersister`] stores each machine snapshot as JSON in a PostgreSQL
//! table and implements the core [`statengine_core::Persister`] contract with
//! optimistic revisions. Revisions are enforced with a conditional `UPDATE`;
//! the initial insert relies on `ON CONFLICT DO NOTHING` to detect races.

use core::fmt;
use core::hash::Hash;
use core::marker::PhantomData;

use postgres::NoTls;
use serde::Serialize;
use serde::de::DeserializeOwned;
use statengine_core::{Event, MachineId, MachineSnapshot, PersistError, Persister};

type PersistTypes<Ctx, S, E> = fn() -> (Ctx, S, E);

/// A PostgreSQL-backed snapshot persister.
///
/// The constructor creates the table when it does not exist. Snapshots are
/// stored as JSON in a `BYTEA` column keyed by the machine id.
pub struct PostgresPersister<Ctx: 'static, S: 'static, E: Event> {
    client: postgres::Client,
    table: String,
    _marker: PhantomData<PersistTypes<Ctx, S, E>>,
}

impl<Ctx: 'static, S: 'static, E: Event> PostgresPersister<Ctx, S, E> {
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

        let mut client = postgres::Client::connect(url, NoTls).map_err(backend)?;
        let create = format!(
            "CREATE TABLE IF NOT EXISTS \"{table}\" (\
             id TEXT NOT NULL PRIMARY KEY, \
             revision BIGINT NOT NULL, \
             data BYTEA NOT NULL\
             )"
        );
        // `CREATE TABLE IF NOT EXISTS` still races on concurrent PostgreSQL
        // sessions (they may collide on the `pg_type` unique index). Serialize
        // creators with a transaction-scoped advisory lock keyed by the table.
        let mut transaction = client.transaction().map_err(backend)?;
        transaction
            .execute(
                "SELECT pg_advisory_xact_lock(hashtext($1)::bigint)",
                &[&table.as_str()],
            )
            .map_err(backend)?;
        transaction.batch_execute(&create).map_err(backend)?;
        transaction.commit().map_err(backend)?;

        Ok(Self {
            client,
            table,
            _marker: PhantomData,
        })
    }
}

impl<Ctx, S, E> Persister<Ctx, S, E> for PostgresPersister<Ctx, S, E>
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
        let next_db =
            i64::try_from(next).map_err(|_| PersistError::backend("revision exceeds i64::MAX"))?;
        let expected_db = i64::try_from(expected_revision)
            .map_err(|_| PersistError::backend("revision exceeds i64::MAX"))?;
        let data = serde_json::to_vec(&snapshot.with_revision(next))
            .map_err(|error| PersistError::backend(format!("encode snapshot: {error}")))?;
        let table = self.table.clone();

        let update = format!(
            "UPDATE \"{table}\" SET revision = $1, data = $2 WHERE id = $3 AND revision = $4"
        );
        let updated = self
            .client
            .execute(&update, &[&next_db, &data, &id.as_str(), &expected_db])
            .map_err(backend)?;
        if updated == 1 {
            return Ok(next);
        }

        let row = self
            .client
            .query_opt(
                &format!("SELECT revision FROM \"{table}\" WHERE id = $1"),
                &[&id.as_str()],
            )
            .map_err(backend)?;

        match row {
            None if expected_revision == 0 => {
                let insert = format!(
                    "INSERT INTO \"{table}\" (id, revision, data) VALUES ($1, $2, $3) \
                     ON CONFLICT (id) DO NOTHING"
                );
                let inserted = self
                    .client
                    .execute(&insert, &[&id.as_str(), &next_db, &data])
                    .map_err(backend)?;
                if inserted == 1 {
                    Ok(next)
                } else {
                    Err(PersistError::revision_conflict(0, 1))
                }
            }
            None => Err(PersistError::revision_conflict(expected_revision, 0)),
            Some(row) => {
                let actual: i64 = row.get(0);
                let actual = u64::try_from(actual)
                    .map_err(|_| PersistError::backend("stored revision is negative"))?;
                Err(PersistError::revision_conflict(expected_revision, actual))
            }
        }
    }

    fn load(&mut self, id: &MachineId) -> Result<Option<MachineSnapshot<Ctx, S, E>>, PersistError> {
        let table = self.table.clone();
        let row = self
            .client
            .query_opt(
                &format!("SELECT data FROM \"{table}\" WHERE id = $1"),
                &[&id.as_str()],
            )
            .map_err(backend)?;
        match row {
            Some(row) => {
                let bytes: Vec<u8> = row.get(0);
                Ok(Some(serde_json::from_slice(&bytes).map_err(|error| {
                    PersistError::backend(format!("decode snapshot: {error}"))
                })?))
            }
            None => Ok(None),
        }
    }

    fn delete(&mut self, id: &MachineId) -> Result<(), PersistError> {
        let table = self.table.clone();
        self.client
            .execute(
                &format!("DELETE FROM \"{table}\" WHERE id = $1"),
                &[&id.as_str()],
            )
            .map_err(backend)?;
        Ok(())
    }
}

fn backend(error: impl fmt::Display) -> PersistError {
    PersistError::backend(error.to_string())
}
