use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use statengine_core::{
    CompiledModel, DeniedReason, Event, EventOutcome, MachineId, MachineSnapshot, PersistError,
    PersistenceMode, Persister, SendError, StateMachine,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum State {
    A,
    B,
    C,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Ev {
    Go,
    Ping,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Key {
    Go,
    Ping,
}

impl Event for Ev {
    type Key = Key;

    fn key(&self) -> Key {
        match self {
            Ev::Go => Key::Go,
            Ev::Ping => Key::Ping,
        }
    }
}

#[derive(Clone, Debug, Default)]
struct Ctx;

fn queue_model() -> CompiledModel<Ctx, State, Ev> {
    CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |s| {
            s.on(Key::Go).to(State::B).action(|_, ctx| {
                ctx.enqueue(Ev::Ping);
                ctx.enqueue(Ev::Ping);
                ctx.enqueue(Ev::Ping);
                Ok(())
            });
        })
        .state(State::B, |_| {})
        .build()
        .expect("queue model is valid")
}

fn defer_model() -> CompiledModel<Ctx, State, Ev> {
    CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |s| {
            s.defer(Key::Ping);
            s.on(Key::Go).to(State::B);
        })
        .state(State::B, |s| {
            s.on(Key::Ping).to(State::C);
        })
        .state(State::C, |_| {})
        .build()
        .expect("defer model is valid")
}

fn plain_model() -> CompiledModel<Ctx, State, Ev> {
    CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |s| {
            s.on(Key::Go).to(State::B);
        })
        .state(State::B, |_| {})
        .build()
        .expect("plain model is valid")
}

type SnapshotMap = HashMap<MachineId, MachineSnapshot<Ctx, State, Ev>>;

#[derive(Clone, Default)]
struct SharedStore {
    snapshots: Arc<Mutex<SnapshotMap>>,
}

impl Persister<Ctx, State, Ev> for SharedStore {
    fn save(
        &mut self,
        id: &MachineId,
        expected_revision: u64,
        snapshot: MachineSnapshot<Ctx, State, Ev>,
    ) -> Result<u64, PersistError> {
        let mut snapshots = self.snapshots.lock().expect("store mutex");
        let actual = snapshots
            .get(id)
            .map(MachineSnapshot::revision)
            .unwrap_or(0);
        if actual != expected_revision {
            return Err(PersistError::revision_conflict(expected_revision, actual));
        }
        let next = expected_revision + 1;
        snapshots.insert(id.clone(), snapshot.with_revision(next));
        Ok(next)
    }

    fn load(
        &mut self,
        id: &MachineId,
    ) -> Result<Option<MachineSnapshot<Ctx, State, Ev>>, PersistError> {
        Ok(self.snapshots.lock().expect("store mutex").get(id).cloned())
    }

    fn delete(&mut self, id: &MachineId) -> Result<(), PersistError> {
        self.snapshots.lock().expect("store mutex").remove(id);
        Ok(())
    }
}

#[test]
fn event_queue_capacity_survives_restore() {
    let machine = StateMachine::new(queue_model(), Ctx).with_event_queue_capacity(2);
    let id = MachineId::new("capacity-1");
    let snapshot = machine.snapshot(id.clone());
    assert_eq!(snapshot.event_queue_capacity(), 2);

    let mut restored = StateMachine::restore(queue_model(), snapshot).expect("restore succeeds");
    let error = restored
        .send(Ev::Go)
        .expect_err("restored capacity still overflows");

    assert_eq!(error, SendError::EventQueueFull);
    assert_eq!(restored.current_state(), Some(&State::B));
}

#[test]
fn deferred_capacity_survives_restore() {
    let machine = StateMachine::new(defer_model(), Ctx).with_deferred_queue_capacity(0);
    let id = MachineId::new("capacity-2");
    let snapshot = machine.snapshot(id.clone());
    assert_eq!(snapshot.deferred_queue_capacity(), 0);

    let mut restored = StateMachine::restore(defer_model(), snapshot).expect("restore succeeds");
    let report = restored.send(Ev::Ping).expect("send succeeds");

    assert!(matches!(
        report.outcome(),
        Some(EventOutcome::Denied {
            reason: DeniedReason::DeferredQueueFull
        })
    ));
}

#[test]
fn commit_hook_snapshots_capture_capacities() {
    let store = SharedStore::default();
    let id = MachineId::new("capacity-3");
    let mut machine = StateMachine::new(plain_model(), Ctx)
        .with_persistence(id.clone(), store.clone(), PersistenceMode::CommitHook)
        .with_event_queue_capacity(2)
        .with_deferred_queue_capacity(7);

    machine.send(Ev::Go).expect("send succeeds");

    let mut reader = store.clone();
    let saved = reader.load(&id).expect("load").expect("snapshot saved");
    assert_eq!(saved.event_queue_capacity(), 2);
    assert_eq!(saved.deferred_queue_capacity(), 7);
}
