use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use statengine_core::{
    Clock, CompiledModel, Event, HistoryKind, ModelEditor, ModelReplaceError, RegionKey,
    StateMachine,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum State {
    Idle,
    A,
    B,
    C,
    H,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Ev {
    Enter,
    Leave,
    Go,
    Back,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Key {
    Enter,
    Leave,
    Go,
    Back,
    Next,
}

impl Event for Ev {
    type Key = Key;

    fn key(&self) -> Key {
        match self {
            Self::Enter => Key::Enter,
            Self::Leave => Key::Leave,
            Self::Go => Key::Go,
            Self::Back => Key::Back,
        }
    }
}

#[derive(Clone, Debug, Default)]
struct Ctx;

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

fn old_flat_model() -> CompiledModel<Ctx, State, Ev> {
    CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::Idle)
        .state(State::Idle, |state| {
            state.on(Key::Go).to(State::A);
        })
        .state(State::A, |_| {})
        .build()
        .expect("old model is valid")
}

fn new_flat_model() -> CompiledModel<Ctx, State, Ev> {
    CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::Idle)
        .state(State::Idle, |state| {
            state.on(Key::Go).to(State::A);
        })
        .state(State::A, |state| {
            state.on(Key::Back).to(State::Idle);
        })
        .build()
        .expect("new model is valid")
}

#[test]
fn editor_adds_a_transition_and_preserves_the_active_state() {
    let mut machine = StateMachine::new(old_flat_model(), Ctx);
    machine.send(Ev::Go).expect("go succeeds");
    let before = machine.model().fingerprint();

    ModelEditor::new(new_flat_model())
        .apply(&mut machine)
        .expect("replacement succeeds");

    assert_ne!(machine.model().fingerprint(), before);
    assert_eq!(machine.current_state(), Some(&State::A));
    machine.send(Ev::Back).expect("new transition succeeds");
    assert_eq!(machine.current_state(), Some(&State::Idle));
}

#[test]
fn editor_rejects_models_without_the_active_state_and_keeps_the_old_model() {
    let mut machine = StateMachine::new(old_flat_model(), Ctx);
    machine.send(Ev::Go).expect("go succeeds");
    let before = machine.model().fingerprint();

    let invalid = CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::Idle)
        .state(State::Idle, |_| {})
        .state(State::B, |_| {})
        .build()
        .expect("invalid-for-machine model builds");
    let error = machine
        .replace_model(invalid)
        .expect_err("active state is missing");
    assert!(matches!(error, ModelReplaceError::InactiveState(State::A)));

    assert_eq!(machine.model().fingerprint(), before);
    assert_eq!(machine.current_state(), Some(&State::A));
}

#[test]
fn editor_rearms_timers_from_the_new_model() {
    let old = CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |state| {
            state.after(Duration::from_secs(10)).to(State::B);
        })
        .state(State::B, |_| {})
        .build()
        .expect("old timer model is valid");
    let new = CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |state| {
            state.after(Duration::from_secs(5)).to(State::C);
        })
        .state(State::C, |_| {})
        .build()
        .expect("new timer model is valid");

    let clock = ManualClock::new();
    let mut machine = StateMachine::new(old, Ctx).with_clock(clock.clone());
    let start = clock.now();
    assert_eq!(
        machine.next_deadline(),
        Some(start + Duration::from_secs(10))
    );

    machine
        .replace_model(new)
        .expect("timer model replacement succeeds");
    assert_eq!(
        machine.next_deadline(),
        Some(clock.now() + Duration::from_secs(5))
    );

    clock.advance(Duration::from_secs(5));
    machine.poll_timers().expect("poll succeeds");
    assert_eq!(machine.current_state(), Some(&State::C));
}

fn history_model() -> CompiledModel<Ctx, State, Ev> {
    CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::Idle)
        .state(State::Idle, |state| {
            state.on(Key::Enter).to(State::C);
        })
        .composite(State::C, |composite| {
            composite.on(Key::Leave).to(State::Idle);
            composite.region("r", |region| {
                region.initial(State::A);
                region.history(State::H, HistoryKind::Shallow, State::A);
                region.state(State::A, |state| {
                    state.on(Key::Next).to(State::B);
                });
                region.state(State::B, |_| {});
            });
        })
        .build()
        .expect("history model is valid")
}

#[test]
fn editor_rejects_missing_active_regions() {
    let mut machine = StateMachine::new(history_model(), Ctx);
    machine.send(Ev::Enter).expect("enter composite");

    let new = CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::C)
        .state(State::C, |_| {})
        .state(State::A, |_| {})
        .build()
        .expect("flat model builds");
    let error = machine
        .replace_model(new)
        .expect_err("nested active region is missing");
    assert!(matches!(error, ModelReplaceError::UnknownRegion(_)));
    assert_eq!(
        machine.active_states().collect::<Vec<_>>(),
        vec![&State::C, &State::A]
    );
}

#[test]
fn editor_rearms_and_suspends_timers_when_stopped() {
    let old = CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |state| {
            state.after(Duration::from_secs(10)).to(State::B);
        })
        .state(State::B, |_| {})
        .build()
        .expect("old timer model is valid");
    let new = CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |state| {
            state.after(Duration::from_secs(5)).to(State::C);
        })
        .state(State::C, |_| {})
        .build()
        .expect("new timer model is valid");

    let clock = ManualClock::new();
    let mut machine = StateMachine::new(old, Ctx).with_clock(clock.clone());
    machine.stop();
    machine
        .replace_model(new)
        .expect("replacement while stopped succeeds");
    assert_eq!(machine.next_deadline(), None);

    machine.start().expect("start succeeds");
    let started_at = clock.now();
    assert_eq!(
        machine.next_deadline(),
        Some(started_at + Duration::from_secs(5))
    );

    clock.advance(Duration::from_secs(5));
    machine.poll_timers().expect("poll succeeds");
    assert_eq!(machine.current_state(), Some(&State::C));
}

#[test]
fn editor_rejects_history_entry_points_missing_from_the_new_model() {
    let model = history_model();
    let history_region = model
        .regions()
        .iter()
        .map(|region| region.key())
        .find(|key| !matches!(key, RegionKey::Root))
        .expect("nested region exists")
        .clone();
    let mut machine = StateMachine::new(model, Ctx);
    machine.send(Ev::Enter).expect("enter composite");
    machine
        .send(Ev::Leave)
        .expect("leave composite records history");
    assert_eq!(machine.current_state(), Some(&State::Idle));

    let missing_state = CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::Idle)
        .state(State::Idle, |_| {})
        .composite(State::C, |composite| {
            composite.region("r", |region| {
                region.initial(State::B);
                region.history(State::H, HistoryKind::Shallow, State::B);
                region.state(State::B, |_| {});
            });
        })
        .build()
        .expect("model without the history state builds");
    let error = machine
        .replace_model(missing_state)
        .expect_err("history state is missing");
    assert!(matches!(
        error,
        ModelReplaceError::UnknownHistoryState(State::A)
    ));

    let missing_region = CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::Idle)
        .state(State::Idle, |_| {})
        .build()
        .expect("model without the history region builds");
    let error = machine
        .replace_model(missing_region)
        .expect_err("history region is missing");
    match error {
        ModelReplaceError::UnknownHistoryRegion(region) => {
            assert_eq!(region, history_region);
        }
        other => panic!("expected UnknownHistoryRegion, got {other:?}"),
    }
    assert_eq!(machine.current_state(), Some(&State::Idle));
}
