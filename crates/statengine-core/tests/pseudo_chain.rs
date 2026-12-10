use statengine_core::{CompiledModel, Event, IssueCode, SendError, StateMachine};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum State {
    A,
    B,
    D,
    C1,
    C2,
    J1,
    J2,
    End,
}

#[derive(Clone, Debug, PartialEq, Eq)]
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

#[derive(Default, Debug)]
struct Ctx;

#[test]
fn choice_chains_through_nested_guards() {
    let model = CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |s| {
            s.on(Key::Go).to(State::C1);
        })
        .choice(State::C1, |c| {
            c.branch(|_, _| true, State::C2);
            c.else_(State::B);
        })
        .choice(State::C2, |c| {
            c.branch(|_, _| false, State::B);
            c.else_(State::D);
        })
        .state(State::B, |_| {})
        .state(State::D, |_| {})
        .build()
        .expect("chained choice model is valid");

    let mut machine = StateMachine::new(model, Ctx);
    machine.send(Ev::Go).expect("send succeeds");

    assert_eq!(machine.current_state(), Some(&State::D));
}

#[test]
fn junction_chain_reaches_terminate() {
    let model = CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |s| {
            s.on(Key::Go).to(State::J1);
        })
        .junction(State::J1, |j| {
            j.else_(State::J2);
        })
        .junction(State::J2, |j| {
            j.else_(State::End);
        })
        .terminate(State::End)
        .build()
        .expect("junction chain is valid");

    let mut machine = StateMachine::new(model, Ctx);
    machine.send(Ev::Go).expect("send succeeds");

    assert!(matches!(machine.send(Ev::Go), Err(SendError::Terminated)));
}

#[test]
fn choice_cycles_are_rejected() {
    let error = CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |s| {
            s.on(Key::Go).to(State::C1);
        })
        .choice(State::C1, |c| {
            c.else_(State::C2);
        })
        .choice(State::C2, |c| {
            c.else_(State::C1);
        })
        .state(State::B, |_| {})
        .build()
        .expect_err("choice cycles must be rejected");

    assert!(
        error
            .issues()
            .iter()
            .any(|issue| issue.code == IssueCode::PseudoTargetCycle),
        "issues: {:?}",
        error.issues()
    );
}
