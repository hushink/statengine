use serde::{Deserialize, Serialize};
use statengine_core::{CompiledModel, Event, MachineId, PersistError, Persister, StateMachine};
use statengine_serde::{ExtendedState, FilePersister};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
enum State {
    A,
    B,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Ev {
    Go,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
enum Key {
    Go,
}

impl Event for Ev {
    type Key = Key;

    fn key(&self) -> Key {
        Key::Go
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Ctx {
    starts: usize,
}

fn model() -> CompiledModel<Ctx, State, Ev> {
    CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::A)
        .initial_action(|cx, _| {
            cx.starts += 1;
            Ok(())
        })
        .state(State::A, |s| {
            s.on(Key::Go).to(State::B);
        })
        .state(State::B, |_| {})
        .build()
        .expect("model is valid")
}

fn machine() -> StateMachine<Ctx, State, Ev> {
    let mut machine = StateMachine::uninitialized(model(), Ctx::default());
    machine.start().expect("start succeeds");
    machine.send(Ev::Go).expect("go succeeds");
    machine
}

#[test]
fn snapshot_json_round_trip_restores_machine() {
    let machine = machine();
    let snapshot = machine.snapshot(MachineId::new("order-1"));

    let json = serde_json::to_string(&snapshot).expect("serialize snapshot");
    let decoded = serde_json::from_str(&json).expect("deserialize snapshot");
    let restored = StateMachine::restore(model(), decoded).expect("restore succeeds");

    assert_eq!(restored.current_state(), Some(&State::B));
    assert_eq!(restored.ctx().starts, 1);
    assert_eq!(restored.revision(), 0);
}

#[test]
fn file_persister_round_trips_and_enforces_revisions() {
    let directory = tempfile::tempdir().expect("temp dir");
    let mut persister = FilePersister::new(directory.path()).expect("persister");
    let id = MachineId::new("order/1");
    let machine = machine();

    assert_eq!(
        persister
            .save(&id, 0, machine.snapshot(id.clone()))
            .expect("first save"),
        1
    );

    let loaded = <FilePersister as Persister<Ctx, State, Ev>>::load(&mut persister, &id)
        .expect("load succeeds")
        .expect("snapshot exists");
    assert_eq!(loaded.revision(), 1);
    assert_eq!(loaded.configuration().current_state(), Some(&State::B));
    assert_eq!(loaded.context().starts, 1);

    match persister.save(&id, 0, machine.snapshot(id.clone())) {
        Err(PersistError::RevisionConflict { expected, actual }) => {
            assert_eq!(expected, 0);
            assert_eq!(actual, 1);
        }
        _ => panic!("expected revision conflict"),
    }

    assert_eq!(
        persister
            .save(&id, 1, machine.snapshot(id.clone()))
            .expect("second save"),
        2
    );

    <FilePersister as Persister<Ctx, State, Ev>>::delete(&mut persister, &id)
        .expect("delete succeeds");
    let missing = <FilePersister as Persister<Ctx, State, Ev>>::load(&mut persister, &id)
        .expect("load succeeds");
    assert!(missing.is_none());
    <FilePersister as Persister<Ctx, State, Ev>>::delete(&mut persister, &id)
        .expect("delete is idempotent");
}

#[test]
fn extended_state_round_trips_json() {
    let mut state = ExtendedState::new();
    state.insert("order", serde_json::json!(42));
    state.insert("tenant", serde_json::json!("acme"));

    let json = serde_json::to_string(&state).expect("serialize extended state");
    let decoded: ExtendedState = serde_json::from_str(&json).expect("deserialize extended state");

    assert_eq!(decoded.get("order"), Some(&serde_json::json!(42)));
    assert_eq!(decoded.get("tenant"), Some(&serde_json::json!("acme")));
    assert_eq!(decoded.len(), 2);
}
