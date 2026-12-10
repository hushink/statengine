use statengine_core::{CompiledModel, Event, HistoryKind, IssueCode, StateMachine};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum State {
    Idle,
    C,
    A,
    A2,
    B,
    B2,
    D,
    H,
    Outside,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Ev {
    Enter,
    Next,
    Leave,
    Back,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum EvKey {
    Enter,
    Next,
    Leave,
    Back,
}

impl Event for Ev {
    type Key = EvKey;

    fn key(&self) -> EvKey {
        match self {
            Ev::Enter => EvKey::Enter,
            Ev::Next => EvKey::Next,
            Ev::Leave => EvKey::Leave,
            Ev::Back => EvKey::Back,
        }
    }
}

#[derive(Default, Debug)]
struct Ctx;

fn shallow_model() -> CompiledModel<Ctx, State, Ev> {
    CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::Idle)
        .state(State::Idle, |s| {
            s.on(EvKey::Enter).to(State::C);
            s.on(EvKey::Back).to(State::H);
        })
        .composite(State::C, |c| {
            c.on(EvKey::Leave).to(State::Idle);
            c.region("r", |r| {
                r.initial(State::A);
                r.history(State::H, HistoryKind::Shallow, State::A);
                r.state(State::A, |s| {
                    s.on(EvKey::Next).to(State::B);
                });
                r.state(State::B, |_| {});
            });
        })
        .build()
        .expect("shallow history model is valid")
}

#[test]
fn shallow_history_restores_last_substate() {
    let mut machine = StateMachine::new(shallow_model(), Ctx);

    machine.send(Ev::Enter).expect("enter succeeds");
    assert!(machine.configuration().is_active(&State::A));

    machine.send(Ev::Next).expect("next succeeds");
    assert!(machine.configuration().is_active(&State::B));

    machine.send(Ev::Leave).expect("leave succeeds");
    assert_eq!(machine.current_state(), Some(&State::Idle));

    machine.send(Ev::Back).expect("back succeeds");
    assert_eq!(machine.current_state(), Some(&State::C));
    assert!(machine.configuration().is_active(&State::B));
    assert!(!machine.configuration().is_active(&State::A));
}

#[test]
fn shallow_history_uses_default_without_record() {
    let mut machine = StateMachine::new(shallow_model(), Ctx);

    machine.send(Ev::Back).expect("back succeeds");

    assert_eq!(machine.current_state(), Some(&State::C));
    assert!(machine.configuration().is_active(&State::A));
    assert!(!machine.configuration().is_active(&State::B));
}

fn deep_model() -> CompiledModel<Ctx, State, Ev> {
    CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::Idle)
        .state(State::Idle, |s| {
            s.on(EvKey::Enter).to(State::C);
            s.on(EvKey::Back).to(State::H);
        })
        .composite(State::C, |c| {
            c.on(EvKey::Leave).to(State::Idle);
            c.region("outer", |r| {
                r.initial(State::D);
                r.history(State::H, HistoryKind::Deep, State::D);
                r.composite(State::D, |d| {
                    d.region("r1", |r1| {
                        r1.initial(State::A);
                        r1.state(State::A, |s| {
                            s.on(EvKey::Next).to(State::A2);
                        });
                        r1.state(State::A2, |_| {});
                    });
                    d.region("r2", |r2| {
                        r2.initial(State::B);
                        r2.state(State::B, |s| {
                            s.on(EvKey::Next).to(State::B2);
                        });
                        r2.state(State::B2, |_| {});
                    });
                });
            });
        })
        .build()
        .expect("deep history model is valid")
}

#[test]
fn deep_history_restores_nested_regions() {
    let mut machine = StateMachine::new(deep_model(), Ctx);

    machine.send(Ev::Enter).expect("enter succeeds");
    assert!(machine.configuration().is_active(&State::A));
    assert!(machine.configuration().is_active(&State::B));

    machine.send(Ev::Next).expect("next succeeds");
    assert!(machine.configuration().is_active(&State::A2));
    assert!(machine.configuration().is_active(&State::B2));

    machine.send(Ev::Leave).expect("leave succeeds");
    assert_eq!(machine.current_state(), Some(&State::Idle));

    machine.send(Ev::Back).expect("back succeeds");
    assert_eq!(machine.current_state(), Some(&State::C));
    assert!(machine.configuration().is_active(&State::D));
    assert!(machine.configuration().is_active(&State::A2));
    assert!(machine.configuration().is_active(&State::B2));
    assert!(!machine.configuration().is_active(&State::A));
    assert!(!machine.configuration().is_active(&State::B));
}

#[test]
fn history_default_must_be_inside_region() {
    let err = CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::Idle)
        .state(State::Idle, |_| {})
        .state(State::Outside, |_| {})
        .composite(State::C, |c| {
            c.region("r", |r| {
                r.initial(State::A);
                r.history(State::H, HistoryKind::Shallow, State::Outside);
                r.state(State::A, |_| {});
            });
        })
        .build()
        .expect_err("history default outside the region must be rejected");

    assert!(
        err.issues()
            .iter()
            .any(|issue| issue.code == IssueCode::UnsupportedPseudoTarget)
    );
}
