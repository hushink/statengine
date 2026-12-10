//! Cluster coordination primitives for `statengine`.
//!
//! [`Ensemble`] models lease-based leadership, shared snapshots, and event
//! broadcast. [`InMemoryEnsemble`] is a process-local implementation used for
//! tests and single-process deployments; etcd/Redis adapters can implement the
//! same trait later.

use core::fmt::{self, Debug};
use core::hash::Hash;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use statengine_core::{
    Clock, Event, EventEnvelope, LifecycleState, MachineFactory, MachineId, MachineSnapshot,
    PersistError, PersistenceMode, Persister, RestoreError, SendError, SendReport, StartError,
    StateMachine, StdClock,
};

#[cfg(feature = "etcd")]
mod etcd_backend;
#[cfg(feature = "etcd")]
pub use etcd_backend::EtcdEnsemble;
#[cfg(feature = "redis")]
mod redis_backend;
#[cfg(feature = "redis")]
pub use redis_backend::RedisEnsemble;

/// A stable cluster member identity.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct MemberId(Arc<str>);

impl MemberId {
    pub fn new(member: impl Into<Arc<str>>) -> Self {
        Self(member.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for MemberId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A time-bounded exclusive lease over a machine id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lease {
    machine: MachineId,
    owner: MemberId,
    expires_at: Instant,
    ttl: Duration,
}

impl Lease {
    pub fn new(machine: MachineId, owner: MemberId, expires_at: Instant, ttl: Duration) -> Self {
        Self {
            machine,
            owner,
            expires_at,
            ttl,
        }
    }

    pub fn machine(&self) -> &MachineId {
        &self.machine
    }

    pub fn owner(&self) -> &MemberId {
        &self.owner
    }

    pub fn expires_at(&self) -> Instant {
        self.expires_at
    }

    pub fn ttl(&self) -> Duration {
        self.ttl
    }
}

/// A coordination failure.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum EnsembleError {
    Backend(String),
    RevisionConflict { expected: u64, actual: u64 },
}

impl EnsembleError {
    pub fn backend(message: impl Into<String>) -> Self {
        Self::Backend(message.into())
    }

    pub fn revision_conflict(expected: u64, actual: u64) -> Self {
        Self::RevisionConflict { expected, actual }
    }
}

impl fmt::Display for EnsembleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Backend(message) => write!(f, "ensemble backend error: {message}"),
            Self::RevisionConflict { expected, actual } => write!(
                f,
                "ensemble revision conflict: expected {expected}, stored {actual}"
            ),
        }
    }
}

impl std::error::Error for EnsembleError {}

/// Cluster coordination operations used by distributed services.
pub trait Ensemble<Ctx, S, E: Event>: Send + 'static {
    fn member(&self) -> &MemberId;

    fn acquire(
        &mut self,
        machine: &MachineId,
        ttl: Duration,
    ) -> Result<Option<Lease>, EnsembleError>;

    fn renew(&mut self, lease: &Lease) -> Result<bool, EnsembleError>;

    /// Renews `lease` and returns a refreshed handle using the existing TTL.
    ///
    /// The default implementation reports the operation as unsupported;
    /// adapters that can refresh handles (such as [`InMemoryEnsemble`]) should
    /// override it so services can keep leadership across heartbeat intervals.
    fn renew_lease(&mut self, lease: &Lease) -> Result<Option<Lease>, EnsembleError> {
        let _ = lease;
        Err(EnsembleError::backend(
            "renew_lease is not supported by this ensemble",
        ))
    }

    fn release(&mut self, lease: Lease) -> Result<(), EnsembleError>;

    fn leader(&mut self, machine: &MachineId) -> Result<Option<MemberId>, EnsembleError>;

    fn save(
        &mut self,
        machine: &MachineId,
        expected_revision: u64,
        snapshot: MachineSnapshot<Ctx, S, E>,
    ) -> Result<u64, EnsembleError>;

    fn load(
        &mut self,
        machine: &MachineId,
    ) -> Result<Option<MachineSnapshot<Ctx, S, E>>, EnsembleError>;

    fn broadcast(
        &mut self,
        machine: &MachineId,
        event: EventEnvelope<E>,
    ) -> Result<(), EnsembleError>;

    fn receive(&mut self, machine: &MachineId) -> Result<Vec<EventEnvelope<E>>, EnsembleError>;
}

struct ClusterState<Ctx, S, E: Event> {
    leases: HashMap<MachineId, Lease>,
    snapshots: HashMap<MachineId, MachineSnapshot<Ctx, S, E>>,
    streams: HashMap<MachineId, Vec<EventEnvelope<E>>>,
    cursors: HashMap<(MachineId, MemberId), usize>,
}

impl<Ctx, S, E: Event> Default for ClusterState<Ctx, S, E> {
    fn default() -> Self {
        Self {
            leases: HashMap::new(),
            snapshots: HashMap::new(),
            streams: HashMap::new(),
            cursors: HashMap::new(),
        }
    }
}

/// A process-local ensemble sharing state between joined members.
pub struct InMemoryEnsemble<Ctx: 'static, S: 'static, E: Event> {
    member: MemberId,
    state: Arc<Mutex<ClusterState<Ctx, S, E>>>,
    clock: Arc<dyn Clock>,
}

impl<Ctx: 'static, S: 'static, E: Event> InMemoryEnsemble<Ctx, S, E> {
    pub fn new(member: impl Into<MemberId>) -> Self {
        Self::with_clock(member, StdClock)
    }

    pub fn with_clock<C>(member: impl Into<MemberId>, clock: C) -> Self
    where
        C: Clock + 'static,
    {
        Self {
            member: member.into(),
            state: Arc::new(Mutex::new(ClusterState::default())),
            clock: Arc::new(clock),
        }
    }

    /// Creates another member sharing this ensemble's state and clock.
    pub fn join(&self, member: impl Into<MemberId>) -> Self {
        Self {
            member: member.into(),
            state: self.state.clone(),
            clock: self.clock.clone(),
        }
    }

    fn lock(&self) -> Result<MutexGuard<'_, ClusterState<Ctx, S, E>>, EnsembleError> {
        self.state
            .lock()
            .map_err(|_| EnsembleError::backend("ensemble mutex poisoned"))
    }
}

impl<Ctx, S, E> Ensemble<Ctx, S, E> for InMemoryEnsemble<Ctx, S, E>
where
    Ctx: Clone + Send + 'static,
    S: Clone + Send + Sync + 'static,
    E: Event,
{
    fn member(&self) -> &MemberId {
        &self.member
    }

    fn acquire(
        &mut self,
        machine: &MachineId,
        ttl: Duration,
    ) -> Result<Option<Lease>, EnsembleError> {
        let now = self.clock.now();
        let mut state = self.lock()?;
        let active = state
            .leases
            .get(machine)
            .is_some_and(|lease| lease.expires_at > now);
        if active {
            return Ok(None);
        }

        let lease = Lease::new(machine.clone(), self.member.clone(), now + ttl, ttl);
        state.leases.insert(machine.clone(), lease.clone());
        Ok(Some(lease))
    }

    fn renew(&mut self, lease: &Lease) -> Result<bool, EnsembleError> {
        let now = self.clock.now();
        let mut state = self.lock()?;
        let Some(existing) = state.leases.get_mut(lease.machine()) else {
            return Ok(false);
        };
        if existing.owner != lease.owner
            || existing.expires_at != lease.expires_at
            || existing.expires_at <= now
        {
            return Ok(false);
        }

        let ttl = existing.ttl;
        *existing = Lease::new(lease.machine.clone(), lease.owner.clone(), now + ttl, ttl);
        Ok(true)
    }

    fn renew_lease(&mut self, lease: &Lease) -> Result<Option<Lease>, EnsembleError> {
        let now = self.clock.now();
        let mut state = self.lock()?;
        let Some(existing) = state.leases.get_mut(lease.machine()) else {
            return Ok(None);
        };
        if existing.owner != lease.owner
            || existing.expires_at != lease.expires_at
            || existing.expires_at <= now
        {
            return Ok(None);
        }

        let ttl = existing.ttl;
        let renewed = Lease::new(lease.machine.clone(), lease.owner.clone(), now + ttl, ttl);
        *existing = renewed.clone();
        Ok(Some(renewed))
    }

    fn release(&mut self, lease: Lease) -> Result<(), EnsembleError> {
        let mut state = self.lock()?;
        let matches = state.leases.get(lease.machine()).is_some_and(|stored| {
            stored.owner == lease.owner && stored.expires_at == lease.expires_at
        });
        if matches {
            state.leases.remove(lease.machine());
        }
        Ok(())
    }

    fn leader(&mut self, machine: &MachineId) -> Result<Option<MemberId>, EnsembleError> {
        let now = self.clock.now();
        let state = self.lock()?;
        match state.leases.get(machine) {
            Some(lease) if lease.expires_at > now => Ok(Some(lease.owner.clone())),
            _ => Ok(None),
        }
    }

    fn save(
        &mut self,
        machine: &MachineId,
        expected_revision: u64,
        snapshot: MachineSnapshot<Ctx, S, E>,
    ) -> Result<u64, EnsembleError> {
        let mut state = self.lock()?;
        let actual = state
            .snapshots
            .get(machine)
            .map(MachineSnapshot::revision)
            .unwrap_or(0);
        if actual != expected_revision {
            return Err(EnsembleError::revision_conflict(expected_revision, actual));
        }
        let next = expected_revision
            .checked_add(1)
            .ok_or_else(|| EnsembleError::backend("revision overflow"))?;
        state
            .snapshots
            .insert(machine.clone(), snapshot.with_revision(next));
        Ok(next)
    }

    fn load(
        &mut self,
        machine: &MachineId,
    ) -> Result<Option<MachineSnapshot<Ctx, S, E>>, EnsembleError> {
        let state = self.lock()?;
        Ok(state.snapshots.get(machine).cloned())
    }

    fn broadcast(
        &mut self,
        machine: &MachineId,
        event: EventEnvelope<E>,
    ) -> Result<(), EnsembleError> {
        let mut state = self.lock()?;
        state
            .streams
            .entry(machine.clone())
            .or_default()
            .push(event);
        Ok(())
    }

    fn receive(&mut self, machine: &MachineId) -> Result<Vec<EventEnvelope<E>>, EnsembleError> {
        let mut state = self.lock()?;
        let key = (machine.clone(), self.member.clone());
        let start = state.cursors.get(&key).copied().unwrap_or(0);
        let end = state.streams.get(machine).map(Vec::len).unwrap_or(0);
        let events = state
            .streams
            .get(machine)
            .map(|stream| stream[start.min(end)..].to_vec())
            .unwrap_or_default();
        state.cursors.insert(key, end);
        Ok(events)
    }
}

fn lock_ensemble<En>(ensemble: &Arc<Mutex<En>>) -> Result<MutexGuard<'_, En>, EnsembleError> {
    ensemble
        .lock()
        .map_err(|_| EnsembleError::backend("ensemble mutex poisoned"))
}

fn to_persist_error(error: EnsembleError) -> PersistError {
    match error {
        EnsembleError::RevisionConflict { expected, actual } => {
            PersistError::RevisionConflict { expected, actual }
        }
        EnsembleError::Backend(message) => PersistError::Backend(message),
    }
}

/// Adapts an [`Ensemble`] to the core [`Persister`] contract.
///
/// Snapshots are stored in the ensemble with optimistic revisions. `delete`
/// is not part of the ensemble contract and reports a backend error.
pub struct EnsemblePersister<En> {
    ensemble: Arc<Mutex<En>>,
}

impl<En> EnsemblePersister<En> {
    pub fn new(ensemble: Arc<Mutex<En>>) -> Self {
        Self { ensemble }
    }
}

impl<Ctx, S, E, En> Persister<Ctx, S, E> for EnsemblePersister<En>
where
    Ctx: Clone + Send + 'static,
    S: Clone + Send + Sync + 'static,
    E: Event,
    En: Ensemble<Ctx, S, E>,
{
    fn save(
        &mut self,
        id: &MachineId,
        expected_revision: u64,
        snapshot: MachineSnapshot<Ctx, S, E>,
    ) -> Result<u64, PersistError> {
        lock_ensemble(&self.ensemble)
            .map_err(to_persist_error)?
            .save(id, expected_revision, snapshot)
            .map_err(to_persist_error)
    }

    fn load(&mut self, id: &MachineId) -> Result<Option<MachineSnapshot<Ctx, S, E>>, PersistError> {
        lock_ensemble(&self.ensemble)
            .map_err(to_persist_error)?
            .load(id)
            .map_err(to_persist_error)
    }

    fn delete(&mut self, _id: &MachineId) -> Result<(), PersistError> {
        Err(PersistError::backend(
            "ensemble persisters do not support delete",
        ))
    }
}

/// Exclusive handle to a machine held under an ensemble lease.
pub struct DistributedLease<Ctx: 'static, S: 'static, E: Event> {
    id: MachineId,
    machine: Arc<Mutex<StateMachine<Ctx, S, E>>>,
}

impl<Ctx: 'static, S: 'static, E: Event> DistributedLease<Ctx, S, E> {
    pub fn id(&self) -> &MachineId {
        &self.id
    }

    /// Runs a closure with exclusive access to the leased machine.
    pub fn with_machine<R>(&self, action: impl FnOnce(&mut StateMachine<Ctx, S, E>) -> R) -> R {
        let mut machine = self.machine.lock().expect("machine mutex poisoned");
        action(&mut machine)
    }

    /// Sends one event to the leased machine.
    pub fn send(&self, event: impl Into<EventEnvelope<E>>) -> Result<SendReport<S>, SendError>
    where
        Ctx: Send + 'static,
        S: Clone + Eq + Hash + Debug + Send + Sync + 'static,
    {
        self.with_machine(|machine| machine.send(event))
    }
}

struct HeldMachine<Ctx: 'static, S: 'static, E: Event> {
    machine: Arc<Mutex<StateMachine<Ctx, S, E>>>,
    lease: Lease,
}

/// A distributed service that drives machines under ensemble leases.
///
/// Only the member that holds the ensemble lease can acquire a machine.
/// Acquired machines attach an [`EnsemblePersister`] in `CommitHook` mode, so
/// every committed transition is written back to the ensemble and is visible
/// to the next lease holder.
///
/// When no snapshot exists, `acquire` creates the machine from `ctx` and
/// starts it. When a snapshot exists it is restored, including its context,
/// and `ctx` is ignored.
pub struct DistributedService<Ctx: 'static, S: 'static, E: Event, En: Ensemble<Ctx, S, E>> {
    factory: MachineFactory<Ctx, S, E>,
    ensemble: Arc<Mutex<En>>,
    ttl: Duration,
    held: HashMap<MachineId, HeldMachine<Ctx, S, E>>,
}

impl<Ctx, S, E, En> DistributedService<Ctx, S, E, En>
where
    Ctx: Clone + Send + 'static,
    S: Clone + Eq + Hash + Debug + Send + Sync + 'static,
    E: Event,
    En: Ensemble<Ctx, S, E>,
{
    pub fn new(factory: MachineFactory<Ctx, S, E>, ensemble: En, ttl: Duration) -> Self {
        Self {
            factory,
            ensemble: Arc::new(Mutex::new(ensemble)),
            ttl,
            held: HashMap::new(),
        }
    }

    pub fn member(&self) -> Result<MemberId, DistributedError> {
        Ok(lock_ensemble(&self.ensemble)
            .map_err(DistributedError::Ensemble)?
            .member()
            .clone())
    }

    /// Acquires the ensemble lease for `id` and returns a lease handle.
    ///
    /// A machine already held by this service is returned directly. Machines
    /// not yet held are restored from the ensemble snapshot or, when none
    /// exists, built from `ctx` and started.
    pub fn acquire(
        &mut self,
        id: MachineId,
        ctx: Ctx,
    ) -> Result<DistributedLease<Ctx, S, E>, DistributedError> {
        if let Some(held) = self.held.get(&id) {
            return Ok(DistributedLease {
                id,
                machine: held.machine.clone(),
            });
        }

        let acquired = lock_ensemble(&self.ensemble)
            .map_err(DistributedError::Ensemble)?
            .acquire(&id, self.ttl)
            .map_err(DistributedError::Ensemble)?;
        let Some(lease) = acquired else {
            return Err(DistributedError::LeaseDenied(id));
        };

        let snapshot = lock_ensemble(&self.ensemble)
            .map_err(DistributedError::Ensemble)?
            .load(&id)
            .map_err(DistributedError::Ensemble);
        let snapshot = match snapshot {
            Ok(snapshot) => snapshot,
            Err(error) => {
                self.abandon_lease(lease);
                return Err(error);
            }
        };

        let mut machine = match snapshot {
            Some(snapshot) => match self.factory.restore(snapshot) {
                Ok(machine) => machine,
                Err(error) => {
                    self.abandon_lease(lease);
                    return Err(DistributedError::Restore(error));
                }
            },
            None => self.factory.build_uninitialized(ctx),
        };

        machine = machine.with_persistence(
            id.clone(),
            EnsemblePersister::new(self.ensemble.clone()),
            PersistenceMode::CommitHook,
        );

        if machine.lifecycle() == LifecycleState::Uninitialized
            && let Err(error) = machine.start()
        {
            self.abandon_lease(lease);
            return Err(DistributedError::Start(error));
        }

        let machine = Arc::new(Mutex::new(machine));
        self.held.insert(
            id.clone(),
            HeldMachine {
                machine: machine.clone(),
                lease,
            },
        );
        Ok(DistributedLease { id, machine })
    }

    /// Sends one event to a machine held by this service.
    pub fn send(
        &mut self,
        id: &MachineId,
        event: impl Into<EventEnvelope<E>>,
    ) -> Result<SendReport<S>, DistributedError> {
        let held = self
            .held
            .get(id)
            .ok_or_else(|| DistributedError::NotHeld(id.clone()))?;
        let mut machine = held
            .machine
            .lock()
            .map_err(|_| DistributedError::Backend("machine mutex poisoned".to_string()))?;
        machine.send(event).map_err(DistributedError::Send)
    }

    /// Renews the ensemble lease for a held machine.
    ///
    /// Returns `false` when the lease has expired; the machine is dropped from
    /// this service and must be acquired again.
    pub fn renew(&mut self, id: &MachineId) -> Result<bool, DistributedError> {
        let renewed = {
            let mut ensemble = lock_ensemble(&self.ensemble).map_err(DistributedError::Ensemble)?;
            let held = self
                .held
                .get(id)
                .ok_or_else(|| DistributedError::NotHeld(id.clone()))?;
            ensemble
                .renew_lease(&held.lease)
                .map_err(DistributedError::Ensemble)?
        };
        match renewed {
            Some(lease) => {
                if let Some(held) = self.held.get_mut(id) {
                    held.lease = lease;
                }
                Ok(true)
            }
            None => {
                self.held.remove(id);
                Ok(false)
            }
        }
    }

    /// Saves the machine (optionally) and releases its ensemble lease.
    ///
    /// The lease is released even when the final save fails.
    pub fn release(&mut self, id: &MachineId, save: bool) -> Result<(), DistributedError> {
        let held = self
            .held
            .remove(id)
            .ok_or_else(|| DistributedError::NotHeld(id.clone()))?;
        let save_result = if save {
            held.machine
                .lock()
                .map_err(|_| DistributedError::Backend("machine mutex poisoned".to_string()))?
                .save()
                .map(|_| ())
                .map_err(DistributedError::Persist)
        } else {
            Ok(())
        };
        let release_result = lock_ensemble(&self.ensemble)
            .map_err(DistributedError::Ensemble)?
            .release(held.lease)
            .map_err(DistributedError::Ensemble);
        save_result?;
        release_result
    }

    /// Returns the current ensemble leader for `id`.
    pub fn leader(&mut self, id: &MachineId) -> Result<Option<MemberId>, DistributedError> {
        lock_ensemble(&self.ensemble)
            .map_err(DistributedError::Ensemble)?
            .leader(id)
            .map_err(DistributedError::Ensemble)
    }

    /// Broadcasts an event to every ensemble member.
    pub fn broadcast(
        &mut self,
        id: &MachineId,
        event: impl Into<EventEnvelope<E>>,
    ) -> Result<(), DistributedError> {
        lock_ensemble(&self.ensemble)
            .map_err(DistributedError::Ensemble)?
            .broadcast(id, event.into())
            .map_err(DistributedError::Ensemble)
    }

    /// Receives events broadcast for `id` since the last call.
    pub fn receive(&mut self, id: &MachineId) -> Result<Vec<EventEnvelope<E>>, DistributedError> {
        lock_ensemble(&self.ensemble)
            .map_err(DistributedError::Ensemble)?
            .receive(id)
            .map_err(DistributedError::Ensemble)
    }

    fn abandon_lease(&self, lease: Lease) {
        if let Ok(mut ensemble) = lock_ensemble(&self.ensemble) {
            let _ = ensemble.release(lease);
        }
    }
}

/// A distributed service failure.
#[derive(Debug)]
#[non_exhaustive]
pub enum DistributedError {
    /// Another member holds the ensemble lease.
    LeaseDenied(MachineId),
    /// The machine is not held by this service.
    NotHeld(MachineId),
    Ensemble(EnsembleError),
    Persist(PersistError),
    Restore(RestoreError),
    Start(StartError),
    Send(SendError),
    Backend(String),
}

impl fmt::Display for DistributedError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::LeaseDenied(id) => {
                write!(f, "lease for machine `{id}` is held by another member")
            }
            Self::NotHeld(id) => write!(f, "machine `{id}` is not held by this service"),
            Self::Ensemble(error) => write!(f, "ensemble error: {error}"),
            Self::Persist(error) => write!(f, "persistence failed: {error}"),
            Self::Restore(error) => write!(f, "restore failed: {error}"),
            Self::Start(error) => write!(f, "start failed: {error}"),
            Self::Send(error) => write!(f, "send failed: {error}"),
            Self::Backend(message) => write!(f, "distributed service error: {message}"),
        }
    }
}

impl std::error::Error for DistributedError {}
