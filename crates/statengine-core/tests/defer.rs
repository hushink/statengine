use statengine_core::{CompiledModel, Event, EventOutcome, StateMachine};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum State {
    A,
    B,
    B2,
    C,
    Outside,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Ev {
    Go,
    Leave,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum EvKey {
    Go,
    Leave,
}

impl Event for Ev {
    type Key = EvKey;

    fn key(&self) -> EvKey {
        match self {
            Ev::Go => EvKey::Go,
            Ev::Leave => EvKey::Leave,
        }
    }
}

#[derive(Default, Debug)]
struct Ctx;

#[test]
fn deferred_event_is_recalled_after_leaving_state() {
    let model = CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |s| {
            s.defer(EvKey::Go);
            s.on(EvKey::Leave).to(State::B);
        })
        .state(State::B, |s| {
            s.on(EvKey::Go).to(State::C);
        })
        .state(State::C, |_| {})
        .build()
        .expect("defer model is valid");
    let mut machine = StateMachine::new(model, Ctx);

    let deferred = machine.send(Ev::Go).expect("send succeeds");
    assert!(matches!(
        deferred.outcome(),
        Some(EventOutcome::Deferred { .. })
    ));
    assert_eq!(machine.current_state(), Some(&State::A));

    let report = machine.send(Ev::Leave).expect("leave succeeds");

    assert_eq!(machine.current_state(), Some(&State::C));
    assert!(matches!(
        report.outcome(),
        Some(EventOutcome::Accepted { .. })
    ));
    assert!(
        report
            .follow_ups()
            .iter()
            .any(|result| matches!(&result.outcome, EventOutcome::Accepted { .. }))
    );
}

#[test]
fn substate_defer_blocks_parent_transition() {
    let model = CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::C)
        .composite(State::C, |c| {
            c.on(EvKey::Go).to(State::Outside);
            c.region("r", |r| {
                r.initial(State::A);
                r.state(State::A, |s| {
                    s.defer(EvKey::Go);
                    s.on(EvKey::Leave).to(State::B);
                });
                r.state(State::B, |_| {});
            });
        })
        .state(State::Outside, |_| {})
        .build()
        .expect("substate defer model is valid");
    let mut machine = StateMachine::new(model, Ctx);

    let deferred = machine.send(Ev::Go).expect("send succeeds");
    assert!(matches!(
        deferred.outcome(),
        Some(EventOutcome::Deferred { .. })
    ));
    assert_eq!(machine.current_state(), Some(&State::C));
    assert!(machine.configuration().is_active(&State::A));

    machine.send(Ev::Leave).expect("leave succeeds");

    assert_eq!(machine.current_state(), Some(&State::Outside));
}

#[test]
fn accept_in_another_region_wins_over_defer() {
    let model = CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::C)
        .composite(State::C, |c| {
            c.region("r1", |r| {
                r.initial(State::A);
                r.state(State::A, |s| {
                    s.defer(EvKey::Go);
                });
            });
            c.region("r2", |r| {
                r.initial(State::B);
                r.state(State::B, |s| {
                    s.on(EvKey::Go).to(State::B2);
                });
                r.state(State::B2, |_| {});
            });
        })
        .build()
        .expect("regions model is valid");
    let mut machine = StateMachine::new(model, Ctx);

    let report = machine.send(Ev::Go).expect("send succeeds");

    assert_eq!(machine.current_state(), Some(&State::C));
    assert!(machine.configuration().is_active(&State::B2));
    assert!(!machine.configuration().is_active(&State::B));
    assert!(
        report
            .results()
            .iter()
            .all(|result| !matches!(&result.outcome, EventOutcome::Deferred { .. }))
    );
}
