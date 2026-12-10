use statengine_core::{
    ActionError, CompiledModel, Event, LifecycleState, StartError, StateMachine,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum State {
    C,
    A,
    B,
    Join,
    Done,
}

#[allow(dead_code)]
#[derive(Clone, Debug, PartialEq, Eq)]
enum Ev {
    Tick,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Key {
    Tick,
}

impl Event for Ev {
    type Key = Key;

    fn key(&self) -> Key {
        Key::Tick
    }
}

#[derive(Default, Debug)]
struct Ctx;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Ok,
    FailingEntry,
}

fn model(mode: Mode) -> CompiledModel<Ctx, State, Ev> {
    CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::C)
        .composite(State::C, |c| {
            c.region("r1", |r| {
                r.initial(State::A);
                r.state(State::A, |_| {});
            });
            c.region("r2", |r| {
                r.initial(State::B);
                r.state(State::B, |_| {});
            });
        })
        .join(State::Join, |j| {
            j.sources([State::A, State::B]).to(State::Done);
        })
        .state(State::Done, |s| {
            if mode == Mode::FailingEntry {
                s.entry(|_, _| Err(ActionError::new("entry failed")));
            }
        })
        .build()
        .expect("join start model is valid")
}

#[test]
fn joins_fire_during_start() {
    let mut machine = StateMachine::uninitialized(model(Mode::Ok), Ctx);

    machine.start().expect("start succeeds");

    assert_eq!(machine.current_state(), Some(&State::Done));
    assert!(!machine.configuration().is_active(&State::C));
    assert!(!machine.configuration().is_active(&State::A));
    assert!(!machine.configuration().is_active(&State::B));
}

#[test]
fn join_failure_during_start_resets_the_machine() {
    let mut machine = StateMachine::uninitialized(model(Mode::FailingEntry), Ctx);

    let error = machine.start().expect_err("start fails");

    assert!(matches!(error, StartError::Action(_)));
    assert_eq!(machine.lifecycle(), LifecycleState::Uninitialized);
    assert_eq!(machine.current_state(), None);
}
