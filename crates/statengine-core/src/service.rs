use core::fmt;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use crate::event::{Event, EventEnvelope};
use crate::factory::MachineFactory;
use crate::lifecycle::{LifecycleState, StartError};
use crate::persistence::{MachineId, PersistError, PersistenceMode, Persister, RestoreError};
use crate::result::{SendError, SendReport};
use crate::runtime::StateMachine;
use crate::snapshot::MachineSnapshot;

type SharedPersisterHandle<Ctx, S, E> = Arc<Mutex<Box<dyn Persister<Ctx, S, E>>>>;
type SharedMachine<Ctx, S, E> = Arc<Mutex<StateMachine<Ctx, S, E>>>;

/// A shared persister handle used by machines built inside the service.
struct SharedPersister<Ctx: 'static, S: 'static, E: Event> {
    inner: SharedPersisterHandle<Ctx, S, E>,
}

impl<Ctx: 'static, S: 'static, E: Event> Persister<Ctx, S, E> for SharedPersister<Ctx, S, E> {
    fn save(
        &mut self,
        id: &MachineId,
        expected_revision: u64,
        snapshot: MachineSnapshot<Ctx, S, E>,
    ) -> Result<u64, PersistError> {
        self.inner
            .lock()
            .expect("persister mutex poisoned")
            .save(id, expected_revision, snapshot)
    }

    fn load(&mut self, id: &MachineId) -> Result<Option<MachineSnapshot<Ctx, S, E>>, PersistError> {
        self.inner
            .lock()
            .expect("persister mutex poisoned")
            .load(id)
    }

    fn delete(&mut self, id: &MachineId) -> Result<(), PersistError> {
        self.inner
            .lock()
            .expect("persister mutex poisoned")
            .delete(id)
    }
}

/// Exclusive handle to one machine owned by a [`StateMachineService`].
pub struct MachineLease<Ctx: 'static, S: 'static, E: Event> {
    id: MachineId,
    machine: Arc<Mutex<StateMachine<Ctx, S, E>>>,
}

impl<Ctx: 'static, S: 'static, E: Event> MachineLease<Ctx, S, E> {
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
        S: Clone + Eq + core::hash::Hash + core::fmt::Debug + Send + Sync + 'static,
    {
        self.with_machine(|machine| machine.send(event))
    }
}

/// A service-level failure.
#[derive(Debug)]
#[non_exhaustive]
pub enum ServiceError {
    NotFound(MachineId),
    AlreadyExists(MachineId),
    Persist(PersistError),
    Restore(RestoreError),
    Start(StartError),
}

impl fmt::Display for ServiceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound(id) => write!(f, "machine `{id}` was not found"),
            Self::AlreadyExists(id) => write!(f, "machine `{id}` already exists"),
            Self::Persist(error) => write!(f, "persistence failed: {error}"),
            Self::Restore(error) => write!(f, "restore failed: {error}"),
            Self::Start(error) => write!(f, "start failed: {error}"),
        }
    }
}

impl std::error::Error for ServiceError {}

/// Creates, caches, persists, and restores machines by id.
pub struct StateMachineService<Ctx: 'static, S: 'static, E: Event> {
    factory: MachineFactory<Ctx, S, E>,
    persister: SharedPersisterHandle<Ctx, S, E>,
    machines: HashMap<MachineId, SharedMachine<Ctx, S, E>>,
}

impl<Ctx, S, E> StateMachineService<Ctx, S, E>
where
    Ctx: Clone + Send + 'static,
    S: Clone + Eq + core::hash::Hash + core::fmt::Debug + Send + Sync + 'static,
    E: Event,
{
    pub fn new<P>(factory: MachineFactory<Ctx, S, E>, persister: P) -> Self
    where
        P: Persister<Ctx, S, E>,
    {
        let persister: Box<dyn Persister<Ctx, S, E>> = Box::new(persister);
        Self {
            factory,
            persister: Arc::new(Mutex::new(persister)),
            machines: HashMap::new(),
        }
    }

    /// Creates a new running machine, persists it, and returns a lease.
    pub fn create(
        &mut self,
        id: MachineId,
        ctx: Ctx,
    ) -> Result<MachineLease<Ctx, S, E>, ServiceError> {
        let exists = self.machines.contains_key(&id)
            || self
                .persister
                .lock()
                .expect("persister mutex poisoned")
                .load(&id)
                .map_err(ServiceError::Persist)?
                .is_some();
        if exists {
            return Err(ServiceError::AlreadyExists(id));
        }

        let mut machine = self.factory.build_uninitialized(ctx);
        machine = machine.with_persistence(
            id.clone(),
            SharedPersister {
                inner: self.persister.clone(),
            },
            PersistenceMode::CommitHook,
        );
        machine.start().map_err(ServiceError::Start)?;

        let machine = Arc::new(Mutex::new(machine));
        self.machines.insert(id.clone(), machine.clone());
        Ok(MachineLease { id, machine })
    }

    /// Returns a cached lease or restores the machine from storage.
    ///
    /// Restored machines keep their snapshot lifecycle; only `Uninitialized`
    /// snapshots are started automatically.
    pub fn acquire(&mut self, id: MachineId) -> Result<MachineLease<Ctx, S, E>, ServiceError> {
        if let Some(machine) = self.machines.get(&id) {
            return Ok(MachineLease {
                id,
                machine: machine.clone(),
            });
        }

        let snapshot = self
            .persister
            .lock()
            .expect("persister mutex poisoned")
            .load(&id)
            .map_err(ServiceError::Persist)?;
        let Some(snapshot) = snapshot else {
            return Err(ServiceError::NotFound(id));
        };

        let mut machine = self
            .factory
            .restore(snapshot)
            .map_err(ServiceError::Restore)?;
        machine = machine.with_persistence(
            id.clone(),
            SharedPersister {
                inner: self.persister.clone(),
            },
            PersistenceMode::CommitHook,
        );
        if machine.lifecycle() == LifecycleState::Uninitialized {
            machine.start().map_err(ServiceError::Start)?;
        }

        let machine = Arc::new(Mutex::new(machine));
        self.machines.insert(id.clone(), machine.clone());
        Ok(MachineLease { id, machine })
    }

    /// Releases a lease, optionally saving the machine first.
    pub fn release(
        &mut self,
        lease: MachineLease<Ctx, S, E>,
        save: bool,
    ) -> Result<(), ServiceError> {
        if save {
            let mut machine = lease.machine.lock().expect("machine mutex poisoned");
            machine.save().map_err(ServiceError::Persist)?;
        }
        Ok(())
    }

    /// Removes the machine from memory and deletes its stored snapshot.
    pub fn delete(&mut self, id: &MachineId) -> Result<(), ServiceError> {
        self.machines.remove(id);
        self.persister
            .lock()
            .expect("persister mutex poisoned")
            .delete(id)
            .map_err(ServiceError::Persist)
    }
}
