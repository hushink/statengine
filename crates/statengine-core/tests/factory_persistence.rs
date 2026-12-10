use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use statengine_core::{
    CompiledModel, Event, FactoryError, MachineFactory, MachineId, MachineSnapshot, PersistError,
    PersistenceMode, Persister, StateMachine,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum State {
    A,
    B,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Ev {
    Go,
    Back,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Key {
    Go,
    Back,
}

impl Event for Ev {
    type Key = Key;

    fn key(&self) -> Key {
        match self {
            Self::Go => Key::Go,
            Self::Back => Key::Back,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Ctx {
    visits: u32,
}

fn model() -> CompiledModel<Ctx, State, Ev> {
    CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |state| {
            state.on(Key::Go).to(State::B);
        })
        .state(State::B, |state| {
            state.on(Key::Back).to(State::A);
        })
        .build()
        .expect("model is valid")
}

type SnapshotStore = Arc<Mutex<HashMap<MachineId, MachineSnapshot<Ctx, State, Ev>>>>;

#[derive(Clone, Default)]
struct SharedPersister {
    snapshots: SnapshotStore,
}

impl SharedPersister {
    fn snapshot(&self, id: &MachineId) -> Option<MachineSnapshot<Ctx, State, Ev>> {
        self.snapshots
            .lock()
            .expect("persister mutex")
            .get(id)
            .cloned()
    }
}

impl Persister<Ctx, State, Ev> for SharedPersister {
    fn save(
        &mut self,
        id: &MachineId,
        expected_revision: u64,
        snapshot: MachineSnapshot<Ctx, State, Ev>,
    ) -> Result<u64, PersistError> {
        let mut snapshots = self.snapshots.lock().expect("persister mutex");
        let actual = snapshots
            .get(id)
            .map(MachineSnapshot::revision)
            .unwrap_or(0);
        if actual != expected_revision {
            return Err(PersistError::RevisionConflict {
                expected: expected_revision,
                actual,
            });
        }
        let next = expected_revision + 1;
        snapshots.insert(id.clone(), snapshot.with_revision(next));
        Ok(next)
    }

    fn load(
        &mut self,
        id: &MachineId,
    ) -> Result<Option<MachineSnapshot<Ctx, State, Ev>>, PersistError> {
        Ok(self
            .snapshots
            .lock()
            .expect("persister mutex")
            .get(id)
            .cloned())
    }

    fn delete(&mut self, id: &MachineId) -> Result<(), PersistError> {
        self.snapshots.lock().expect("persister mutex").remove(id);
        Ok(())
    }
}

#[test]
fn default_persistence_is_attached_by_persistent_builds() {
    let store = SharedPersister::default();
    let provider_store = store.clone();
    let factory = MachineFactory::new(model())
        .with_default_persistence(move || provider_store.clone(), PersistenceMode::CommitHook);
    let id = MachineId::new("factory-persist-build");

    let mut machine = factory
        .build_started_persistent(Ctx { visits: 0 }, id.clone())
        .expect("persistent build succeeds");
    assert_eq!(store.snapshot(&id).expect("initial snapshot").revision(), 1);

    machine.send(Ev::Go).expect("send succeeds");
    let saved = store.snapshot(&id).expect("committed snapshot");
    assert_eq!(saved.revision(), 2);
    assert_eq!(saved.configuration().current_state(), Some(&State::B));
}

#[test]
fn default_persistence_provider_creates_one_per_machine() {
    let calls = Arc::new(AtomicUsize::new(0));
    let store = SharedPersister::default();
    let provider_store = store.clone();
    let provider_calls = calls.clone();
    let factory = MachineFactory::new(model()).with_default_persistence(
        move || {
            provider_calls.fetch_add(1, Ordering::SeqCst);
            provider_store.clone()
        },
        PersistenceMode::Manual,
    );

    let _first = factory
        .build_uninitialized_persistent(Ctx { visits: 0 }, MachineId::new("factory-persist-a"))
        .expect("first build");
    let _second = factory
        .build_uninitialized_persistent(Ctx { visits: 0 }, MachineId::new("factory-persist-b"))
        .expect("second build");
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}

#[test]
fn persistent_build_requires_default_persistence() {
    let factory = MachineFactory::new(model());
    match factory
        .build_uninitialized_persistent(Ctx { visits: 0 }, MachineId::new("factory-persist-none"))
    {
        Err(FactoryError::PersistenceNotConfigured) => {}
        Ok(_) => panic!("expected PersistenceNotConfigured, built a machine"),
        Err(other) => panic!("expected PersistenceNotConfigured, got {other:?}"),
    }
}

#[test]
fn restore_persistent_attaches_default_persistence() {
    let mut store = SharedPersister::default();
    let id = MachineId::new("factory-persist-restore");
    let mut machine = StateMachine::new(model(), Ctx { visits: 2 });
    machine.send(Ev::Go).expect("send succeeds");
    let snapshot = machine.snapshot(id.clone());
    store.save(&id, 0, snapshot).expect("seed snapshot");
    let saved = store.snapshot(&id).expect("stored snapshot");

    let provider_store = store.clone();
    let factory = MachineFactory::new(model())
        .with_default_persistence(move || provider_store.clone(), PersistenceMode::CommitHook);
    let mut restored = factory
        .restore_persistent(saved)
        .expect("persistent restore succeeds");
    restored.send(Ev::Back).expect("send succeeds");

    let saved = store.snapshot(&id).expect("committed snapshot");
    assert_eq!(saved.revision(), 2);
    assert_eq!(saved.configuration().current_state(), Some(&State::A));
}
