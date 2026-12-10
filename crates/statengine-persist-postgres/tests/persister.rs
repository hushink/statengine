#![cfg(feature = "integration")]

use statengine_core::{CompiledModel, Event, MachineId, PersistError, Persister, StateMachine};
use statengine_persist_postgres::PostgresPersister;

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

fn url() -> String {
    std::env::var("STATENGINE_POSTGRES_URL").unwrap_or_else(|_| {
        "postgres://statengine:statengine@127.0.0.1:5433/statengine".to_string()
    })
}

fn machine_id(test: &str) -> MachineId {
    MachineId::new(format!("postgres-test-{}-{test}", std::process::id()))
}

type Store = PostgresPersister<Ctx, State, Ev>;

fn store() -> Store {
    Store::connect(&url()).expect("connect to postgres")
}

#[test]
fn saves_and_loads_snapshots() {
    let mut store = store();
    let mut machine = StateMachine::new(model(), Ctx { visits: 3 });
    let id = machine_id("snapshots");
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

    store.delete(&id).expect("cleanup");
}

#[test]
fn rejects_stale_revisions() {
    let mut store = store();
    let machine = StateMachine::new(model(), Ctx::default());
    let id = machine_id("revisions");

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

    store.delete(&id).expect("cleanup");
}

#[test]
fn delete_removes_snapshots_idempotently() {
    let mut store = store();
    let machine = StateMachine::new(model(), Ctx::default());
    let id = machine_id("deletes");

    store
        .save(&id, 0, machine.snapshot(id.clone()))
        .expect("save");
    store.delete(&id).expect("delete");
    assert!(store.load(&id).expect("load").is_none());
    store.delete(&id).expect("delete is idempotent");
}

#[test]
fn shares_snapshots_between_connections() {
    let mut writer = store();
    let mut reader = store();
    let machine = StateMachine::new(model(), Ctx { visits: 9 });
    let id = machine_id("shared");

    writer
        .save(&id, 0, machine.snapshot(id.clone()))
        .expect("save");
    let loaded = reader.load(&id).expect("load").expect("snapshot exists");
    assert_eq!(loaded.context().visits, 9);

    writer.delete(&id).expect("cleanup");
}

#[test]
fn restores_machines_from_stored_snapshots() {
    let mut store = store();
    let id = machine_id("restores");
    let mut machine = StateMachine::new(model(), Ctx { visits: 1 });
    machine.send(Ev::Go).expect("send succeeds");

    store
        .save(&id, 0, machine.snapshot(id.clone()))
        .expect("save");
    let snapshot = store.load(&id).expect("load").expect("snapshot exists");

    let restored = StateMachine::restore(model(), snapshot).expect("restore succeeds");
    assert_eq!(restored.current_state(), Some(&State::B));
    assert_eq!(restored.ctx().visits, 1);

    store.delete(&id).expect("cleanup");
}
