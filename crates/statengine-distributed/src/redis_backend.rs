//! Redis-backed [`Ensemble`] implementation.
//!
//! Leases use `SET NX PX` plus compare-and-swap Lua scripts; snapshots use an
//! optimistic-revision Lua script; broadcasts use a per-machine sequence and
//! hash so each member tracks its own cursor.

use core::fmt;
use core::hash::Hash;
use core::marker::PhantomData;
use core::time::Duration;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::Serialize;
use serde::de::DeserializeOwned;
use statengine_core::{Clock, Event, EventEnvelope, MachineId, MachineSnapshot, StdClock};

use crate::{Ensemble, EnsembleError, Lease, MemberId};

const RENEW_SCRIPT: &str = r"
if redis.call('GET', KEYS[1]) == ARGV[1] then
  return redis.call('PEXPIRE', KEYS[1], ARGV[2])
else
  return 0
end
";

const RELEASE_SCRIPT: &str = r"
if redis.call('GET', KEYS[1]) == ARGV[1] then
  return redis.call('DEL', KEYS[1])
else
  return 0
end
";

const SAVE_SCRIPT: &str = r"
local rev = tonumber(redis.call('GET', KEYS[1]) or '0')
if rev ~= tonumber(ARGV[1]) then
  return {0, rev}
end
redis.call('SET', KEYS[1], tostring(rev + 1))
redis.call('SET', KEYS[2], ARGV[2])
return {1, rev + 1}
";

type EnsembleTypes<Ctx, S, E> = fn() -> (Ctx, S, E);

#[derive(serde::Serialize, serde::Deserialize)]
struct LeaseValue {
    owner: String,
    token: String,
}

struct HeldLease {
    value: String,
    lease: Lease,
}

/// An [`Ensemble`] backed by a Redis server.
///
/// The adapter is synchronous and uses one Redis connection per instance.
/// Keys are namespaced by `prefix` plus the machine id. Broadcasts are kept in
/// a per-machine hash indexed by a monotonic sequence; each instance keeps its
/// own cursor in memory.
pub struct RedisEnsemble<Ctx: 'static, S: 'static, E: Event> {
    member: MemberId,
    prefix: String,
    connection: redis::Connection,
    clock: Box<dyn Clock>,
    held: HashMap<MachineId, HeldLease>,
    cursors: HashMap<MachineId, u64>,
    _marker: PhantomData<EnsembleTypes<Ctx, S, E>>,
}

impl<Ctx: 'static, S: 'static, E: Event> RedisEnsemble<Ctx, S, E> {
    /// Connects to `url` using the standard clock.
    pub fn connect(
        member: MemberId,
        url: &str,
        prefix: impl Into<String>,
    ) -> Result<Self, EnsembleError> {
        Self::with_clock(member, url, prefix, StdClock)
    }

    /// Connects to `url` with an injected clock.
    pub fn with_clock<C>(
        member: MemberId,
        url: &str,
        prefix: impl Into<String>,
        clock: C,
    ) -> Result<Self, EnsembleError>
    where
        C: Clock + 'static,
    {
        let client = redis::Client::open(url).map_err(backend)?;
        let connection = client.get_connection().map_err(backend)?;
        Ok(Self {
            member,
            prefix: prefix.into(),
            connection,
            clock: Box::new(clock),
            held: HashMap::new(),
            cursors: HashMap::new(),
            _marker: PhantomData,
        })
    }

    fn key(&self, machine: &MachineId, suffix: &str) -> String {
        format!("{}:{}:{suffix}", self.prefix, machine.as_str())
    }
}

impl<Ctx, S, E> Ensemble<Ctx, S, E> for RedisEnsemble<Ctx, S, E>
where
    Ctx: Clone + Send + Serialize + DeserializeOwned + 'static,
    S: Clone + Eq + Hash + Send + Sync + Serialize + DeserializeOwned + 'static,
    E: Event + Serialize + DeserializeOwned,
{
    fn member(&self) -> &MemberId {
        &self.member
    }

    fn acquire(
        &mut self,
        machine: &MachineId,
        ttl: Duration,
    ) -> Result<Option<Lease>, EnsembleError> {
        let key = self.key(machine, "lease");
        let value = serde_json::to_string(&LeaseValue {
            owner: self.member.as_str().to_string(),
            token: next_token(),
        })
        .map_err(backend)?;

        let acquired: Option<String> = redis::cmd("SET")
            .arg(&key)
            .arg(&value)
            .arg("NX")
            .arg("PX")
            .arg(ttl_millis(ttl))
            .query(&mut self.connection)
            .map_err(backend)?;
        if acquired.is_none() {
            return Ok(None);
        }

        let lease = Lease::new(
            machine.clone(),
            self.member.clone(),
            self.clock.now() + ttl,
            ttl,
        );
        self.held.insert(
            machine.clone(),
            HeldLease {
                value,
                lease: lease.clone(),
            },
        );
        Ok(Some(lease))
    }

    fn renew(&mut self, lease: &Lease) -> Result<bool, EnsembleError> {
        let Some(held) = self.held.get(lease.machine()) else {
            return Ok(false);
        };
        let key = self.key(lease.machine(), "lease");
        let value = held.value.clone();
        let renewed: i64 = redis::Script::new(RENEW_SCRIPT)
            .key(key)
            .arg(value)
            .arg(ttl_millis(lease.ttl()))
            .invoke(&mut self.connection)
            .map_err(backend)?;
        Ok(renewed == 1)
    }

    fn renew_lease(&mut self, lease: &Lease) -> Result<Option<Lease>, EnsembleError> {
        if !self.renew(lease)? {
            return Ok(None);
        }
        let ttl = lease.ttl();
        let renewed = Lease::new(
            lease.machine().clone(),
            lease.owner().clone(),
            self.clock.now() + ttl,
            ttl,
        );
        if let Some(held) = self.held.get_mut(lease.machine()) {
            held.lease = renewed.clone();
        }
        Ok(Some(renewed))
    }

    fn release(&mut self, lease: Lease) -> Result<(), EnsembleError> {
        let Some(held) = self.held.remove(lease.machine()) else {
            return Ok(());
        };
        let key = self.key(lease.machine(), "lease");
        let _: i64 = redis::Script::new(RELEASE_SCRIPT)
            .key(key)
            .arg(held.value)
            .invoke(&mut self.connection)
            .map_err(backend)?;
        Ok(())
    }

    fn leader(&mut self, machine: &MachineId) -> Result<Option<MemberId>, EnsembleError> {
        let key = self.key(machine, "lease");
        let value: Option<String> = redis::cmd("GET")
            .arg(key)
            .query(&mut self.connection)
            .map_err(backend)?;
        match value {
            Some(raw) => {
                let value: LeaseValue = serde_json::from_str(&raw).map_err(backend)?;
                Ok(Some(MemberId::new(value.owner)))
            }
            None => Ok(None),
        }
    }

    fn save(
        &mut self,
        machine: &MachineId,
        expected_revision: u64,
        snapshot: MachineSnapshot<Ctx, S, E>,
    ) -> Result<u64, EnsembleError> {
        let revision_key = self.key(machine, "revision");
        let snapshot_key = self.key(machine, "snapshot");
        let next = expected_revision
            .checked_add(1)
            .ok_or_else(|| EnsembleError::backend("revision overflow"))?;
        let data = serde_json::to_string(&snapshot.with_revision(next)).map_err(backend)?;

        let result: Vec<i64> = redis::Script::new(SAVE_SCRIPT)
            .key(revision_key)
            .key(snapshot_key)
            .arg(expected_revision)
            .arg(data)
            .invoke(&mut self.connection)
            .map_err(backend)?;

        match result.as_slice() {
            [1, next] => Ok(*next as u64),
            [0, actual] => Err(EnsembleError::revision_conflict(
                expected_revision,
                *actual as u64,
            )),
            _ => Err(EnsembleError::backend("unexpected save script result")),
        }
    }

    fn load(
        &mut self,
        machine: &MachineId,
    ) -> Result<Option<MachineSnapshot<Ctx, S, E>>, EnsembleError> {
        let key = self.key(machine, "snapshot");
        let data: Option<String> = redis::cmd("GET")
            .arg(key)
            .query(&mut self.connection)
            .map_err(backend)?;
        match data {
            Some(json) => Ok(Some(serde_json::from_str(&json).map_err(backend)?)),
            None => Ok(None),
        }
    }

    fn broadcast(
        &mut self,
        machine: &MachineId,
        event: EventEnvelope<E>,
    ) -> Result<(), EnsembleError> {
        let sequence: i64 = redis::cmd("INCR")
            .arg(self.key(machine, "event_seq"))
            .query(&mut self.connection)
            .map_err(backend)?;
        let payload = serde_json::to_string(&event).map_err(backend)?;
        let _: i64 = redis::cmd("HSET")
            .arg(self.key(machine, "events"))
            .arg(sequence.max(0))
            .arg(payload)
            .query(&mut self.connection)
            .map_err(backend)?;
        Ok(())
    }

    fn receive(&mut self, machine: &MachineId) -> Result<Vec<EventEnvelope<E>>, EnsembleError> {
        let cursor = self.cursors.get(machine).copied().unwrap_or(0);
        let sequence: u64 = redis::cmd("GET")
            .arg(self.key(machine, "event_seq"))
            .query::<Option<u64>>(&mut self.connection)
            .map_err(backend)?
            .unwrap_or(0);
        if sequence <= cursor {
            return Ok(Vec::new());
        }

        let fields: Vec<String> = (cursor + 1..=sequence).map(|n| n.to_string()).collect();
        let values: Vec<Option<String>> = redis::cmd("HMGET")
            .arg(self.key(machine, "events"))
            .arg(fields)
            .query(&mut self.connection)
            .map_err(backend)?;

        let mut events = Vec::new();
        for value in values.into_iter().flatten() {
            events.push(serde_json::from_str(&value).map_err(backend)?);
        }
        self.cursors.insert(machine.clone(), sequence);
        Ok(events)
    }
}

fn ttl_millis(ttl: Duration) -> u64 {
    u64::try_from(ttl.as_millis()).unwrap_or(u64::MAX).max(1)
}

fn next_token() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    format!(
        "{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

fn backend(error: impl fmt::Display) -> EnsembleError {
    EnsembleError::backend(error.to_string())
}
