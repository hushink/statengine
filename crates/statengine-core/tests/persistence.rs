use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use statengine_core::{
    Clock, CompiledModel, Event, HistoryKind, InMemoryPersister, LifecycleState, MachineId,
    PersistError, Persister, RestoreError, StateMachine,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum State {
    A,
    B,
    C,
    Outside,
    History,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Ev {
    Go,
    Ping,
    Enter,
    Next,
    Leave,
    Resume,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Key {
    Go,
    Ping,
    Enter,
    Next,
    Leave,
    Resume,
}

impl Event for Ev {
    type Key = Key;

    fn key(&self) -> Key {
        match self {
            Ev::Go => Key::Go,
            Ev::Ping => Key::Ping,
            Ev::Enter => Key::Enter,
            Ev::Next => Key::Next,
            Ev::Leave => Key::Leave,
            Ev::Resume => Key::Resume,
        }
    }
}

#[derive(Clone, Debug, Default)]
struct Ctx {
    starts: usize,
}

#[derive(Clone)]
struct ManualClock {
    now: Arc<Mutex<Instant>>,
}

impl ManualClock {
    fn new() -> Self {
        Self {
            now: Arc::new(Mutex::new(Instant::now())),
        }
    }

    fn advance(&self, duration: Duration) {
        *self.now.lock().expect("clock mutex") += duration;
    }
}

impl Clock for ManualClock {
    fn now(&self) -> Instant {
        *self.now.lock().expect("clock mutex")
    }
}

fn defer_model() -> CompiledModel<Ctx, State, Ev> {
    CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::A)
        .initial_action(|cx, _| {
            cx.starts += 1;
            Ok(())
        })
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

fn timer_model() -> CompiledModel<Ctx, State, Ev> {
    CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |s| {
            s.after(Duration::from_secs(10)).to(State::C);
        })
        .state(State::C, |_| {})
        .build()
        .expect("timer model is valid")
}

fn history_model() -> CompiledModel<Ctx, State, Ev> {
    CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::Outside)
        .state(State::Outside, |s| {
            s.on(Key::Enter).to(State::C);
            s.on(Key::Resume).to(State::History);
        })
        .composite(State::C, |c| {
            c.on(Key::Leave).to(State::Outside);
            c.region("r", |r| {
                r.initial(State::A);
                r.history(State::History, HistoryKind::Shallow, State::A);
                r.state(State::A, |s| {
                    s.on(Key::Next).to(State::B);
                });
                r.state(State::B, |_| {});
            });
        })
        .build()
        .expect("history model is valid")
}

fn transition_model(target: State) -> CompiledModel<Ctx, State, Ev> {
    CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |s| {
            s.on(Key::Go).to(target);
        })
        .state(State::B, |_| {})
        .state(State::C, |_| {})
        .build()
        .expect("transition model is valid")
}

#[test]
fn snapshot_round_trip_restores_state_context_and_deferred_events() {
    let mut machine = StateMachine::uninitialized(defer_model(), Ctx::default());
    machine.start().expect("start succeeds");
    machine.send(Ev::Ping).expect("ping is deferred");

    let snapshot = machine.snapshot(MachineId::new("order-1"));

    assert_eq!(snapshot.machine_id().as_str(), "order-1");
    assert_eq!(snapshot.revision(), 0);
    assert_eq!(snapshot.lifecycle(), LifecycleState::Running);
    assert_eq!(snapshot.configuration().current_state(), Some(&State::A));
    assert_eq!(snapshot.context().starts, 1);
    assert_eq!(snapshot.deferred().len(), 1);

    let mut restored = StateMachine::restore(defer_model(), snapshot).expect("restore succeeds");

    assert_eq!(restored.current_state(), Some(&State::A));
    assert_eq!(restored.ctx().starts, 1);

    restored.send(Ev::Go).expect("go succeeds");

    assert_eq!(restored.current_state(), Some(&State::C));
}

#[test]
fn snapshot_round_trip_restores_timer_remaining() {
    let clock = ManualClock::new();
    let mut machine =
        StateMachine::uninitialized(timer_model(), Ctx::default()).with_clock(clock.clone());
    machine.start().expect("start succeeds");
    clock.advance(Duration::from_secs(4));

    let snapshot = machine.snapshot(MachineId::new("timer-1"));

    assert_eq!(snapshot.timers().len(), 1);
    assert_eq!(snapshot.timers()[0].remaining(), Duration::from_secs(6));

    let mut restored = StateMachine::restore_with_clock(timer_model(), snapshot, clock.clone())
        .expect("restore succeeds");

    assert_eq!(
        restored.next_deadline(),
        Some(clock.now() + Duration::from_secs(6))
    );

    clock.advance(Duration::from_secs(6));
    restored.poll_timers().expect("timers poll");

    assert_eq!(restored.current_state(), Some(&State::C));
}

#[test]
fn snapshot_round_trip_restores_history() {
    let mut machine = StateMachine::uninitialized(history_model(), Ctx::default());
    machine.start().expect("start succeeds");
    machine.send(Ev::Enter).expect("enter succeeds");
    machine.send(Ev::Next).expect("next succeeds");
    machine.send(Ev::Leave).expect("leave succeeds");

    let region = machine
        .model()
        .regions()
        .iter()
        .find(|region| region.parent() == Some(&State::C))
        .expect("nested region exists")
        .key()
        .clone();

    let snapshot = machine.snapshot(MachineId::new("history-1"));

    assert_eq!(snapshot.history().get(&region), Some(&State::B));

    let mut restored = StateMachine::restore(history_model(), snapshot).expect("restore succeeds");
    restored.send(Ev::Resume).expect("resume succeeds");

    assert_eq!(restored.configuration().active_in(&region), Some(&State::B));
}

#[test]
fn restore_rejects_format_version_mismatch() {
    let mut machine = StateMachine::uninitialized(defer_model(), Ctx::default());
    machine.start().expect("start succeeds");

    let snapshot = machine
        .snapshot(MachineId::new("format-1"))
        .with_format_version(99);

    match StateMachine::restore(defer_model(), snapshot) {
        Err(RestoreError::FormatVersion { expected, actual }) => {
            assert_eq!(expected, 1);
            assert_eq!(actual, 99);
        }
        _ => panic!("expected format version error"),
    }
}

#[test]
fn restore_rejects_model_fingerprint_mismatch() {
    let mut machine = StateMachine::uninitialized(defer_model(), Ctx::default());
    machine.start().expect("start succeeds");

    let snapshot = machine.snapshot(MachineId::new("mismatch-1"));

    match StateMachine::restore(transition_model(State::B), snapshot) {
        Err(RestoreError::ModelFingerprint { .. }) => {}
        _ => panic!("expected fingerprint error"),
    }
}

#[test]
fn model_fingerprint_reflects_structure_and_model_version() {
    let base = transition_model(State::B).fingerprint();
    let same = transition_model(State::B).fingerprint();
    let different = transition_model(State::C).fingerprint();
    let versioned = CompiledModel::<Ctx, State, Ev>::builder()
        .model_version("v2")
        .initial(State::A)
        .state(State::A, |s| {
            s.on(Key::Go).to(State::B);
        })
        .state(State::B, |_| {})
        .state(State::C, |_| {})
        .build()
        .expect("versioned model is valid")
        .fingerprint();

    assert_eq!(base, same);
    assert_ne!(base, different);
    assert_ne!(base, versioned);
}

#[test]
fn in_memory_persister_round_trips_and_enforces_revisions() {
    let mut machine = StateMachine::uninitialized(defer_model(), Ctx::default());
    machine.start().expect("start succeeds");

    let id = MachineId::new("persist-1");
    let mut persister = InMemoryPersister::<Ctx, State, Ev>::new();

    assert_eq!(
        persister
            .save(&id, 0, machine.snapshot(id.clone()))
            .expect("first save"),
        1
    );

    let saved = persister
        .load(&id)
        .expect("load succeeds")
        .expect("snapshot is stored");
    assert_eq!(saved.revision(), 1);
    assert_eq!(saved.configuration().current_state(), Some(&State::A));

    match persister.save(&id, 0, machine.snapshot(id.clone())) {
        Err(PersistError::RevisionConflict { expected, actual }) => {
            assert_eq!(expected, 0);
            assert_eq!(actual, 1);
        }
        other => panic!("expected revision conflict, got {other:?}"),
    }

    assert_eq!(
        persister
            .save(&id, 1, machine.snapshot(id.clone()))
            .expect("second save"),
        2
    );

    persister.delete(&id).expect("delete succeeds");
    assert!(persister.load(&id).expect("load succeeds").is_none());
}
