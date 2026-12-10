//! Redis-backed snapshot persistence for `statengine`.
//!
//! [`RedisPersister`] stores each machine snapshot as JSON in Redis and
//! implements the core [`statengine_core::Persister`] contract with optimistic
//! revisions. Revision checks and writes happen atomically in a Lua script.

use core::fmt;
use core::hash::Hash;
use core::marker::PhantomData;

use serde::Serialize;
use serde::de::DeserializeOwned;
use statengine_core::{Event, MachineId, MachineSnapshot, PersistError, Persister};

const SAVE_SCRIPT: &str = r"
local rev = tonumber(redis.call('GET', KEYS[1]) or '0')
if rev ~= tonumber(ARGV[1]) then
  return {0, rev}
end
redis.call('SET', KEYS[1], tostring(rev + 1))
redis.call('SET', KEYS[2], ARGV[2])
return {1, rev + 1}
";

type PersistTypes<Ctx, S, E> = fn() -> (Ctx, S, E);

/// A Redis-backed snapshot persister.
///
/// Keys are namespaced by `prefix` plus the machine id. The adapter is
/// synchronous and uses one connection per instance.
pub struct RedisPersister<Ctx: 'static, S: 'static, E: Event> {
    connection: redis::Connection,
    prefix: String,
    _marker: PhantomData<PersistTypes<Ctx, S, E>>,
}

impl<Ctx: 'static, S: 'static, E: Event> RedisPersister<Ctx, S, E> {
    /// Connects to `url` and namespaces keys under `prefix`.
    pub fn connect(url: &str, prefix: impl Into<String>) -> Result<Self, PersistError> {
        let client = redis::Client::open(url).map_err(backend)?;
        let connection = client.get_connection().map_err(backend)?;
        Ok(Self {
            connection,
            prefix: prefix.into(),
            _marker: PhantomData,
        })
    }

    fn key(&self, id: &MachineId, suffix: &str) -> String {
        format!("{}:{}:{suffix}", self.prefix, id.as_str())
    }
}

impl<Ctx, S, E> Persister<Ctx, S, E> for RedisPersister<Ctx, S, E>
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
        let revision_key = self.key(id, "revision");
        let snapshot_key = self.key(id, "snapshot");
        let next = expected_revision
            .checked_add(1)
            .ok_or_else(|| PersistError::backend("revision overflow"))?;
        let data = serde_json::to_string(&snapshot.with_revision(next))
            .map_err(|error| PersistError::backend(format!("encode snapshot: {error}")))?;

        let result: Vec<i64> = redis::Script::new(SAVE_SCRIPT)
            .key(revision_key)
            .key(snapshot_key)
            .arg(expected_revision)
            .arg(data)
            .invoke(&mut self.connection)
            .map_err(backend)?;

        match result.as_slice() {
            [1, next] => Ok(*next as u64),
            [0, actual] => Err(PersistError::revision_conflict(
                expected_revision,
                *actual as u64,
            )),
            _ => Err(PersistError::backend("unexpected save script result")),
        }
    }

    fn load(&mut self, id: &MachineId) -> Result<Option<MachineSnapshot<Ctx, S, E>>, PersistError> {
        let data: Option<String> = redis::cmd("GET")
            .arg(self.key(id, "snapshot"))
            .query(&mut self.connection)
            .map_err(backend)?;
        match data {
            Some(json) => Ok(Some(serde_json::from_str(&json).map_err(|error| {
                PersistError::backend(format!("decode snapshot: {error}"))
            })?)),
            None => Ok(None),
        }
    }

    fn delete(&mut self, id: &MachineId) -> Result<(), PersistError> {
        let _: i64 = redis::cmd("DEL")
            .arg(self.key(id, "revision"))
            .arg(self.key(id, "snapshot"))
            .query(&mut self.connection)
            .map_err(backend)?;
        Ok(())
    }
}

fn backend(error: impl fmt::Display) -> PersistError {
    PersistError::backend(error.to_string())
}
