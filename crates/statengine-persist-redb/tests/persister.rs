use statengine_core::{CompiledModel, Event, MachineId, PersistError, Persister, StateMachine};
use statengine_persist_redb::RedbPersister;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
enum State {
    A,
    B,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
enum Ev {
    Go,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Key {
    Go,
}

impl Event for Ev {
    type Key = Key;

    fn key(&self) -> Key {
        Key::Go
    }
}

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
struct Ctx {
    visits: u32,
}

fn model() -> CompiledModel<Ctx, State, Ev> {
    CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |s| {
            s.on(Key::Go).to(State::B);
        })
        .state(State::B, |_| {})
        .build()
        .expect("model is valid")
}

type Store = RedbPersister<Ctx, State, Ev>;

#[test]
fn saves_and_loads_snapshots() {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = directory.path().join("machines.redb");
    let mut store = Store::open(&path).expect("open");

    let mut machine = StateMachine::new(model(), Ctx { visits: 3 });
    let id = MachineId::new("m-1");
    machine.send(Ev::Go).expect("send succeeds");

    assert_eq!(
        store
            .save(&id, 0, machine.snapshot(id.clone()))
            .expect("save"),
        1
    );

    let loaded = store.load(&id).expect("load").expect("snapshot exists");
    assert_eq!(loaded.revision(), 1);
    assert_eq!(loaded.machine_id(), &id);
    assert_eq!(loaded.configuration().current_state(), Some(&State::B));
    assert_eq!(loaded.context().visits, 3);
}

#[test]
fn rejects_stale_revisions() {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = directory.path().join("machines.redb");
    let mut store = Store::open(&path).expect("open");
    let machine = StateMachine::new(model(), Ctx::default());
    let id = MachineId::new("m-2");

    assert_eq!(
        store
            .save(&id, 0, machine.snapshot(id.clone()))
            .expect("save"),
        1
    );

    match store.save(&id, 0, machine.snapshot(id.clone())) {
        Err(PersistError::RevisionConflict { expected, actual }) => {
            assert_eq!(expected, 0);
            assert_eq!(actual, 1);
        }
        other => panic!("expected revision conflict, got {other:?}"),
    }
}

#[test]
fn delete_removes_snapshots_idempotently() {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = directory.path().join("machines.redb");
    let mut store = Store::open(&path).expect("open");
    let machine = StateMachine::new(model(), Ctx::default());
    let id = MachineId::new("m-3");

    store
        .save(&id, 0, machine.snapshot(id.clone()))
        .expect("save");
    store.delete(&id).expect("delete");
    assert!(store.load(&id).expect("load").is_none());

    store.delete(&id).expect("delete is idempotent");
}

#[test]
fn reopens_existing_databases() {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = directory.path().join("machines.redb");
    let id = MachineId::new("m-4");
    let machine = StateMachine::new(model(), Ctx { visits: 7 });

    {
        let mut store = Store::open(&path).expect("open");
        store
            .save(&id, 0, machine.snapshot(id.clone()))
            .expect("save");
    }

    let mut reopened = Store::open(&path).expect("reopen");
    let loaded = reopened
        .load(&id)
        .expect("load")
        .expect("snapshot survives reopen");
    assert_eq!(loaded.revision(), 1);
    assert_eq!(loaded.context().visits, 7);
}

#[test]
fn restores_machines_from_stored_snapshots() {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = directory.path().join("machines.redb");
    let mut store = Store::open(&path).expect("open");
    let id = MachineId::new("m-5");
    let mut machine = StateMachine::new(model(), Ctx { visits: 1 });
    machine.send(Ev::Go).expect("send succeeds");

    store
        .save(&id, 0, machine.snapshot(id.clone()))
        .expect("save");
    let snapshot = store.load(&id).expect("load").expect("snapshot exists");

    let restored = StateMachine::restore(model(), snapshot).expect("restore succeeds");
    assert_eq!(restored.current_state(), Some(&State::B));
    assert_eq!(restored.ctx().visits, 1);
}
