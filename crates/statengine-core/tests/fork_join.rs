use statengine_core::{CompiledModel, Event, IssueCode, StateMachine};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum State {
    Idle,
    C,
    A,
    A2,
    B,
    B2,
    X,
    Fork,
    Join,
    Done,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Ev {
    Enter,
    Go1,
    Go2,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum EvKey {
    Enter,
    Go1,
    Go2,
}

impl Event for Ev {
    type Key = EvKey;

    fn key(&self) -> EvKey {
        match self {
            Ev::Enter => EvKey::Enter,
            Ev::Go1 => EvKey::Go1,
            Ev::Go2 => EvKey::Go2,
        }
    }
}

#[derive(Default, Debug)]
struct Ctx;

fn fork_model() -> CompiledModel<Ctx, State, Ev> {
    CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::Idle)
        .state(State::Idle, |s| {
            s.on(EvKey::Enter).to(State::Fork);
        })
        .fork(State::Fork, |f| {
            f.to(State::A2);
            f.to(State::B2);
        })
        .composite(State::C, |c| {
            c.region("r1", |r| {
                r.initial(State::A);
                r.state(State::A, |_| {});
                r.state(State::A2, |_| {});
            });
            c.region("r2", |r| {
                r.initial(State::B);
                r.state(State::B, |_| {});
                r.state(State::B2, |_| {});
            });
            c.region("r3", |r| {
                r.initial(State::X);
                r.state(State::X, |_| {});
            });
        })
        .build()
        .expect("fork model is valid")
}

#[test]
fn fork_enters_all_targets_and_initializes_other_regions() {
    let mut machine = StateMachine::new(fork_model(), Ctx);

    machine.send(Ev::Enter).expect("fork succeeds");

    assert_eq!(machine.current_state(), Some(&State::C));
    assert!(machine.configuration().is_active(&State::A2));
    assert!(machine.configuration().is_active(&State::B2));
    assert!(machine.configuration().is_active(&State::X));
    assert!(!machine.configuration().is_active(&State::A));
    assert!(!machine.configuration().is_active(&State::B));
}

fn join_model() -> CompiledModel<Ctx, State, Ev> {
    CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::Idle)
        .state(State::Idle, |s| {
            s.on(EvKey::Enter).to(State::C);
        })
        .composite(State::C, |c| {
            c.region("r1", |r| {
                r.initial(State::A);
                r.state(State::A, |s| {
                    s.on(EvKey::Go1).to(State::A2);
                });
                r.state(State::A2, |_| {});
            });
            c.region("r2", |r| {
                r.initial(State::B);
                r.state(State::B, |s| {
                    s.on(EvKey::Go2).to(State::B2);
                });
                r.state(State::B2, |_| {});
            });
        })
        .join(State::Join, |j| {
            j.sources([State::A2, State::B2]).to(State::Done);
        })
        .state(State::Done, |_| {})
        .build()
        .expect("join model is valid")
}

#[test]
fn join_waits_for_all_sources_then_fires() {
    let mut machine = StateMachine::new(join_model(), Ctx);

    machine.send(Ev::Enter).expect("enter succeeds");
    machine.send(Ev::Go1).expect("go1 succeeds");
    assert_eq!(machine.current_state(), Some(&State::C));
    assert!(machine.configuration().is_active(&State::A2));
    assert!(!machine.configuration().is_active(&State::B2));

    machine.send(Ev::Go2).expect("go2 succeeds");

    assert_eq!(machine.current_state(), Some(&State::Done));
    assert!(!machine.configuration().is_active(&State::C));
    assert!(!machine.configuration().is_active(&State::A2));
    assert!(!machine.configuration().is_active(&State::B2));
}

#[test]
fn fork_targets_must_occupy_distinct_regions() {
    let err = CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::Idle)
        .state(State::Idle, |s| {
            s.on(EvKey::Enter).to(State::Fork);
        })
        .fork(State::Fork, |f| {
            f.to(State::A);
            f.to(State::A2);
        })
        .composite(State::C, |c| {
            c.region("r1", |r| {
                r.initial(State::A);
                r.state(State::A, |_| {});
                r.state(State::A2, |_| {});
            });
        })
        .build()
        .expect_err("fork targets in the same region must be rejected");

    assert!(
        err.issues()
            .iter()
            .any(|issue| issue.code == IssueCode::ForkTargetsMustDiverge)
    );
}

#[test]
fn transition_cannot_target_join() {
    let err = CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::Idle)
        .state(State::Idle, |s| {
            s.on(EvKey::Enter).to(State::Join);
        })
        .join(State::Join, |j| {
            j.sources([State::A, State::B]).to(State::Done);
        })
        .state(State::Done, |_| {})
        .state(State::A, |_| {})
        .state(State::B, |_| {})
        .build()
        .expect_err("join cannot be a transition target");

    assert!(
        err.issues()
            .iter()
            .any(|issue| issue.code == IssueCode::UnsupportedPseudoTarget)
    );
}

#[test]
fn join_sources_must_occupy_distinct_regions() {
    let err = CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::Idle)
        .state(State::Idle, |_| {})
        .composite(State::C, |c| {
            c.region("r1", |r| {
                r.initial(State::A);
                r.state(State::A, |_| {});
                r.state(State::A2, |_| {});
            });
        })
        .join(State::Join, |j| {
            j.sources([State::A, State::A2]).to(State::Done);
        })
        .state(State::Done, |_| {})
        .build()
        .expect_err("join sources in the same region must be rejected");

    assert!(
        err.issues()
            .iter()
            .any(|issue| issue.code == IssueCode::JoinSourcesMustDiverge)
    );
}
