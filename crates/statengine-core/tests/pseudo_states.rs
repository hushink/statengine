use statengine_core::{CompiledModel, Event, EventOutcome, IssueCode, SendError, StateMachine};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum State {
    A,
    B,
    C,
    Choice,
    Junction,
    End,
    Missing,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Ev {
    Go,
    Stop,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum EvKey {
    Go,
    Stop,
}

impl Event for Ev {
    type Key = EvKey;

    fn key(&self) -> EvKey {
        match self {
            Ev::Go => EvKey::Go,
            Ev::Stop => EvKey::Stop,
        }
    }
}

#[derive(Default, Debug)]
struct Ctx {
    allow: bool,
    log: Vec<&'static str>,
}

fn choice_model() -> CompiledModel<Ctx, State, Ev> {
    CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |s| {
            s.on(EvKey::Go).to(State::Choice);
        })
        .choice(State::Choice, |c| {
            c.branch(|cx, _| cx.allow, State::B);
            c.else_(State::C);
        })
        .state(State::B, |_| {})
        .state(State::C, |_| {})
        .build()
        .expect("choice model is valid")
}

#[test]
fn choice_selects_first_passing_branch() {
    let mut machine = StateMachine::new(
        choice_model(),
        Ctx {
            allow: true,
            ..Ctx::default()
        },
    );

    machine.send(Ev::Go).expect("send succeeds");

    assert_eq!(machine.current_state(), Some(&State::B));
}

#[test]
fn choice_uses_else_fallback() {
    let mut machine = StateMachine::new(choice_model(), Ctx::default());

    machine.send(Ev::Go).expect("send succeeds");

    assert_eq!(machine.current_state(), Some(&State::C));
}

#[test]
fn junction_selects_first_passing_branch() {
    let model = CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |s| {
            s.on(EvKey::Go).to(State::Junction);
        })
        .junction(State::Junction, |j| {
            j.branch(|cx, _| cx.allow, State::B);
            j.else_(State::C);
        })
        .state(State::B, |_| {})
        .state(State::C, |_| {})
        .build()
        .expect("junction model is valid");
    let mut machine = StateMachine::new(model, Ctx::default());

    machine.send(Ev::Go).expect("send succeeds");

    assert_eq!(machine.current_state(), Some(&State::C));
}

#[test]
fn terminate_stops_machine_and_blocks_further_events() {
    let model = CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |s| {
            s.exit(|cx, _| {
                cx.log.push("A.exit");
                Ok(())
            });
            s.on(EvKey::Stop).to(State::End).action(|cx, _| {
                cx.log.push("transition");
                Ok(())
            });
        })
        .terminate(State::End)
        .build()
        .expect("terminate model is valid");
    let mut machine = StateMachine::new(model, Ctx::default());

    let report = machine.send(Ev::Stop).expect("send succeeds");

    assert!(matches!(
        report.outcome(),
        Some(EventOutcome::Accepted { .. })
    ));
    assert!(machine.is_terminated());
    assert_eq!(machine.current_state(), None);
    assert_eq!(machine.ctx().log, vec!["A.exit", "transition"]);
    assert!(matches!(machine.send(Ev::Go), Err(SendError::Terminated)));
}

#[test]
fn choice_can_chain_to_terminate() {
    let model = CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |s| {
            s.on(EvKey::Go).to(State::Choice);
        })
        .choice(State::Choice, |c| {
            c.branch(|cx, _| cx.allow, State::End);
            c.else_(State::B);
        })
        .terminate(State::End)
        .state(State::B, |_| {})
        .build()
        .expect("choice-to-terminate model is valid");
    let mut machine = StateMachine::new(
        model,
        Ctx {
            allow: true,
            ..Ctx::default()
        },
    );

    machine.send(Ev::Go).expect("send succeeds");

    assert!(machine.is_terminated());
    assert_eq!(machine.current_state(), None);
}

#[test]
fn choice_requires_else_branch() {
    let err = CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |s| {
            s.on(EvKey::Go).to(State::Choice);
        })
        .choice(State::Choice, |c| {
            c.branch(|_, _| true, State::B);
        })
        .state(State::B, |_| {})
        .build()
        .expect_err("choice without else must be rejected");

    assert!(
        err.issues()
            .iter()
            .any(|issue| issue.code == IssueCode::ChoiceWithoutElse)
    );
}

#[test]
fn choice_branch_target_must_exist() {
    let err = CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |s| {
            s.on(EvKey::Go).to(State::Choice);
        })
        .choice(State::Choice, |c| {
            c.else_(State::Missing);
        })
        .build()
        .expect_err("unknown choice target must be rejected");

    assert!(
        err.issues()
            .iter()
            .any(|issue| issue.code == IssueCode::UnknownPseudoTarget)
    );
}

#[test]
fn pseudo_state_cannot_be_initial() {
    let err = CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::Choice)
        .choice(State::Choice, |c| {
            c.else_(State::A);
        })
        .state(State::A, |_| {})
        .build()
        .expect_err("pseudo state cannot be an initial state");

    assert!(
        err.issues()
            .iter()
            .any(|issue| issue.code == IssueCode::PseudoStateAsInitial)
    );
}
