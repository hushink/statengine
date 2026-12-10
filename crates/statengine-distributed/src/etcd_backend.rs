//! etcd-backed [`Ensemble`] implementation.
//!
//! The adapter talks to etcd's v3 HTTP/JSON gateway, which is served on the
//! normal client port, so it stays synchronous like the rest of the core.
//! Leases are real etcd leases; renewal swaps the lease attached to the
//! ownership key inside a transaction. Snapshots use a revision key guarded by
//! a compare-and-swap transaction. Broadcasts use a per-machine sequence and
//! event keys; each instance keeps its own cursor in memory.

use core::fmt;
use core::hash::Hash;
use core::marker::PhantomData;
use core::time::Duration;
use std::collections::HashMap;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use statengine_core::{Clock, Event, EventEnvelope, MachineId, MachineSnapshot, StdClock};

use crate::{Ensemble, EnsembleError, Lease, MemberId};

type EnsembleTypes<Ctx, S, E> = fn() -> (Ctx, S, E);

struct HeldLease {
    etcd_id: String,
    lease: Lease,
}

/// An [`Ensemble`] backed by an etcd v3 server.
///
/// `endpoint` is the etcd client URL (for example `http://127.0.0.1:2379`).
/// Keys are namespaced by `prefix` plus the machine id. The adapter is
/// synchronous and uses one HTTP endpoint per instance.
pub struct EtcdEnsemble<Ctx: 'static, S: 'static, E: Event> {
    member: MemberId,
    endpoint: String,
    prefix: String,
    clock: Box<dyn Clock>,
    held: HashMap<MachineId, HeldLease>,
    cursors: HashMap<MachineId, u64>,
    _marker: PhantomData<EnsembleTypes<Ctx, S, E>>,
}

impl<Ctx: 'static, S: 'static, E: Event> EtcdEnsemble<Ctx, S, E> {
    /// Connects to `endpoint` using the standard clock.
    pub fn connect(
        member: MemberId,
        endpoint: &str,
        prefix: impl Into<String>,
    ) -> Result<Self, EnsembleError> {
        Self::with_clock(member, endpoint, prefix, StdClock)
    }

    /// Connects to `endpoint` with an injected clock.
    pub fn with_clock<C>(
        member: MemberId,
        endpoint: &str,
        prefix: impl Into<String>,
        clock: C,
    ) -> Result<Self, EnsembleError>
    where
        C: Clock + 'static,
    {
        Ok(Self {
            member,
            endpoint: endpoint.trim_end_matches('/').to_string(),
            prefix: prefix.into(),
            clock: Box::new(clock),
            held: HashMap::new(),
            cursors: HashMap::new(),
            _marker: PhantomData,
        })
    }

    fn key(&self, machine: &MachineId, suffix: &str) -> String {
        format!("{}/machine/{}/{}", self.prefix, machine.as_str(), suffix)
    }

    fn request(&self, path: &str, body: &Value) -> Result<Value, EnsembleError> {
        let url = format!("{}{path}", self.endpoint);
        match ureq::post(&url).send_json(body) {
            Ok(mut response) => response.body_mut().read_json::<Value>().map_err(backend),
            Err(ureq::Error::StatusCode(status)) => Err(EnsembleError::backend(format!(
                "etcd returned HTTP {status}"
            ))),
            Err(error) => Err(backend(error)),
        }
    }

    fn get(&self, key: &str) -> Result<Option<Value>, EnsembleError> {
        let response = self.request("/v3/kv/range", &json!({ "key": b64(key) }))?;
        Ok(response
            .get("kvs")
            .and_then(Value::as_array)
            .and_then(|values| values.first())
            .cloned())
    }

    fn txn(&self, compare: Value, success: Value) -> Result<bool, EnsembleError> {
        let response = self.request(
            "/v3/kv/txn",
            &json!({ "compare": compare, "success": success, "failure": [] }),
        )?;
        Ok(response
            .get("succeeded")
            .and_then(Value::as_bool)
            .unwrap_or(false))
    }

    fn grant(&self, ttl: Duration) -> Result<(String, Duration), EnsembleError> {
        let seconds = ttl_seconds(ttl);
        let response = self.request("/v3/lease/grant", &json!({ "TTL": seconds.to_string() }))?;
        let id = response
            .get("ID")
            .and_then(Value::as_str)
            .ok_or_else(|| EnsembleError::backend("etcd lease grant response is missing `ID`"))?
            .to_string();
        let granted = response_u64(&response, "TTL").unwrap_or(seconds).max(1);
        Ok((id, Duration::from_secs(granted)))
    }

    fn revoke(&self, id: &str) -> Result<(), EnsembleError> {
        match self.request("/v3/lease/revoke", &json!({ "ID": id })) {
            Ok(_) => Ok(()),
            Err(EnsembleError::Backend(message)) if message.contains("lease not found") => Ok(()),
            Err(error) => Err(error),
        }
    }

    fn lease_key(&self, machine: &MachineId) -> String {
        self.key(machine, "lease")
    }
}

impl<Ctx, S, E> Ensemble<Ctx, S, E> for EtcdEnsemble<Ctx, S, E>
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
        let (etcd_id, granted) = self.grant(ttl)?;
        let key = self.lease_key(machine);
        let owner = self.member.as_str();
        let acquired = self.txn(
            compare_version(&key),
            json!([put_request(&key, owner.as_bytes(), Some(&etcd_id))]),
        )?;
        if !acquired {
            self.revoke(&etcd_id)?;
            return Ok(None);
        }

        let lease = Lease::new(
            machine.clone(),
            self.member.clone(),
            self.clock.now() + granted,
            granted,
        );
        self.held.insert(
            machine.clone(),
            HeldLease {
                etcd_id,
                lease: lease.clone(),
            },
        );
        Ok(Some(lease))
    }

    fn renew(&mut self, lease: &Lease) -> Result<bool, EnsembleError> {
        let Some((old_id, ttl)) = self
            .held
            .get(lease.machine())
            .map(|held| (held.etcd_id.clone(), held.lease.ttl()))
        else {
            return Ok(false);
        };

        let (new_id, granted) = self.grant(ttl)?;
        let key = self.lease_key(lease.machine());
        let owner = self.member.as_str();
        let swapped = self.txn(
            compare_value(&key, owner.as_bytes()),
            json!([put_request(&key, owner.as_bytes(), Some(&new_id))]),
        )?;
        if !swapped {
            self.revoke(&new_id)?;
            return Ok(false);
        }
        self.revoke(&old_id)?;

        let renewed = Lease::new(
            lease.machine().clone(),
            lease.owner().clone(),
            self.clock.now() + granted,
            granted,
        );
        if let Some(held) = self.held.get_mut(lease.machine()) {
            held.etcd_id = new_id;
            held.lease = renewed;
        }
        Ok(true)
    }

    fn renew_lease(&mut self, lease: &Lease) -> Result<Option<Lease>, EnsembleError> {
        if !self.renew(lease)? {
            return Ok(None);
        }
        Ok(self
            .held
            .get(lease.machine())
            .map(|held| held.lease.clone()))
    }

    fn release(&mut self, lease: Lease) -> Result<(), EnsembleError> {
        let Some(held) = self.held.remove(lease.machine()) else {
            return Ok(());
        };
        self.revoke(&held.etcd_id)
    }

    fn leader(&mut self, machine: &MachineId) -> Result<Option<MemberId>, EnsembleError> {
        let Some(value) = self.get(&self.lease_key(machine))? else {
            return Ok(None);
        };
        let owner = String::from_utf8(decode_field(&value, "value")?)
            .map_err(|error| EnsembleError::backend(format!("invalid lease owner: {error}")))?;
        Ok(Some(MemberId::new(owner)))
    }

    fn save(
        &mut self,
        machine: &MachineId,
        expected_revision: u64,
        snapshot: MachineSnapshot<Ctx, S, E>,
    ) -> Result<u64, EnsembleError> {
        let revision_key = self.key(machine, "revision");
        let snapshot_key = self.key(machine, "snapshot");
        let current = self.get(&revision_key)?;
        let actual = match &current {
            Some(value) => decode_u64(&decode_field(value, "value")?)?,
            None => 0,
        };
        if actual != expected_revision {
            return Err(EnsembleError::revision_conflict(expected_revision, actual));
        }

        let next = expected_revision
            .checked_add(1)
            .ok_or_else(|| EnsembleError::backend("revision overflow"))?;
        let data = serde_json::to_vec(&snapshot.with_revision(next)).map_err(backend)?;
        let compare = match &current {
            Some(value) => compare_value(&revision_key, &decode_field(value, "value")?),
            None => compare_version(&revision_key),
        };
        let saved = self.txn(
            compare,
            json!([
                put_request(&revision_key, next.to_string().as_bytes(), None),
                put_request(&snapshot_key, &data, None),
            ]),
        )?;
        if saved {
            return Ok(next);
        }

        let actual = match self.get(&revision_key)? {
            Some(value) => decode_u64(&decode_field(&value, "value")?)?,
            None => 0,
        };
        Err(EnsembleError::revision_conflict(expected_revision, actual))
    }

    fn load(
        &mut self,
        machine: &MachineId,
    ) -> Result<Option<MachineSnapshot<Ctx, S, E>>, EnsembleError> {
        let Some(value) = self.get(&self.key(machine, "snapshot"))? else {
            return Ok(None);
        };
        let bytes = decode_field(&value, "value")?;
        Ok(Some(serde_json::from_slice(&bytes).map_err(backend)?))
    }

    fn broadcast(
        &mut self,
        machine: &MachineId,
        event: EventEnvelope<E>,
    ) -> Result<(), EnsembleError> {
        let sequence_key = self.key(machine, "event_seq");
        let event_prefix = self.key(machine, "event/");
        let payload = serde_json::to_vec(&event).map_err(backend)?;

        for _ in 0..16 {
            let current = self.get(&sequence_key)?;
            let sequence = match &current {
                Some(value) => decode_u64(&decode_field(value, "value")?)?,
                None => 0,
            };
            let next = sequence
                .checked_add(1)
                .ok_or_else(|| EnsembleError::backend("event sequence overflow"))?;
            let event_key = format!("{event_prefix}{next}");
            let compare = match &current {
                Some(value) => compare_value(&sequence_key, &decode_field(value, "value")?),
                None => compare_version(&sequence_key),
            };
            let stored = self.txn(
                compare,
                json!([
                    put_request(&sequence_key, next.to_string().as_bytes(), None),
                    put_request(&event_key, &payload, None),
                ]),
            )?;
            if stored {
                return Ok(());
            }
        }

        Err(EnsembleError::backend(
            "etcd broadcast sequence contended for too long",
        ))
    }

    fn receive(&mut self, machine: &MachineId) -> Result<Vec<EventEnvelope<E>>, EnsembleError> {
        let sequence_key = self.key(machine, "event_seq");
        let end = match self.get(&sequence_key)? {
            Some(value) => decode_u64(&decode_field(&value, "value")?)?,
            None => 0,
        };
        let cursor = self.cursors.get(machine).copied().unwrap_or(0);
        if end <= cursor {
            return Ok(Vec::new());
        }

        let event_prefix = self.key(machine, "event/");
        let response = self.request(
            "/v3/kv/range",
            &json!({
                "key": b64(&event_prefix),
                "range_end": b64(prefix_end(&event_prefix)),
            }),
        )?;
        let values = response
            .get("kvs")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();

        let mut events = Vec::new();
        for value in values {
            let event_key = decode_field(&value, "key")?;
            let event_key = String::from_utf8(event_key).map_err(backend)?;
            let Some(suffix) = event_key.strip_prefix(&event_prefix) else {
                continue;
            };
            let Ok(sequence) = suffix.parse::<u64>() else {
                continue;
            };
            if sequence <= cursor || sequence > end {
                continue;
            }
            let payload = decode_field(&value, "value")?;
            events.push((sequence, serde_json::from_slice(&payload).map_err(backend)?));
        }
        events.sort_by_key(|(sequence, _)| *sequence);
        self.cursors.insert(machine.clone(), end);
        Ok(events.into_iter().map(|(_, event)| event).collect())
    }
}

fn ttl_seconds(ttl: Duration) -> u64 {
    u64::try_from(ttl.as_millis().div_ceil(1000))
        .unwrap_or(u64::MAX)
        .max(1)
}

fn b64(value: impl AsRef<[u8]>) -> String {
    BASE64.encode(value)
}

fn decode_field(value: &Value, field: &str) -> Result<Vec<u8>, EnsembleError> {
    let encoded = value
        .get(field)
        .and_then(Value::as_str)
        .ok_or_else(|| EnsembleError::backend(format!("etcd response is missing `{field}`")))?;
    BASE64.decode(encoded).map_err(backend)
}

fn decode_u64(bytes: &[u8]) -> Result<u64, EnsembleError> {
    std::str::from_utf8(bytes)
        .map_err(backend)?
        .parse::<u64>()
        .map_err(backend)
}

fn response_u64(value: &Value, field: &str) -> Option<u64> {
    match value.get(field)? {
        Value::String(text) => text.parse().ok(),
        Value::Number(number) => number.as_u64(),
        _ => None,
    }
}

fn compare_version(key: &str) -> Value {
    json!([{
        "result": "EQUAL",
        "target": "VERSION",
        "key": b64(key),
        "version": "0",
    }])
}

fn compare_value(key: &str, value: &[u8]) -> Value {
    json!([{
        "result": "EQUAL",
        "target": "VALUE",
        "key": b64(key),
        "value": b64(value),
    }])
}

fn put_request(key: &str, value: &[u8], lease: Option<&str>) -> Value {
    let mut put = json!({ "key": b64(key), "value": b64(value) });
    if let Some(lease) = lease {
        put["lease"] = Value::String(lease.to_string());
    }
    json!({ "request_put": put })
}

fn prefix_end(prefix: &str) -> Vec<u8> {
    let mut bytes = prefix.as_bytes().to_vec();
    while let Some(last) = bytes.pop() {
        if last < 0xff {
            bytes.push(last + 1);
            return bytes;
        }
    }
    Vec::new()
}

fn backend(error: impl fmt::Display) -> EnsembleError {
    EnsembleError::backend(error.to_string())
}
