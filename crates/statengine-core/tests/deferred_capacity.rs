use statengine_core::{CompiledModel, DeniedReason, Event, EventOutcome, StateMachine};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum State {
    A,
    B,
    C,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Ev {
    Go,
    Ping,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Key {
    Go,
    Ping,
}

impl Event for Ev {
    type Key = Key;

    fn key(&self) -> Key {
        match self {
            Ev::Go => Key::Go,
            Ev::Ping => Key::Ping,
        }
    }
}

#[derive(Clone, Debug, Default)]
struct Ctx;

fn model() -> CompiledModel<Ctx, State, Ev> {
    CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |s| {
            s.defer(Key::Ping);
            s.on(Key::Go).to(State::B);
        })
        .state(State::B, |s| {
            s.on(Key::Ping).to(State::C);
        })
        .state(State::C, |_| {})
        .build()
        .expect("model is valid")
}

#[test]
fn deferred_queue_accepts_up_to_capacity() {
    let mut machine = StateMachine::new(model(), Ctx).with_deferred_queue_capacity(2);

    let first = machine.send(Ev::Ping).expect("first defer");
    let second = machine.send(Ev::Ping).expect("second defer");
    let third = machine.send(Ev::Ping).expect("third is rejected");

    assert!(matches!(
        first.outcome(),
        Some(EventOutcome::Deferred { position: 0 })
    ));
    assert!(matches!(
        second.outcome(),
        Some(EventOutcome::Deferred { position: 1 })
    ));
    assert!(matches!(
        third.outcome(),
        Some(EventOutcome::Denied {
            reason: DeniedReason::DeferredQueueFull
        })
    ));
    assert_eq!(machine.current_state(), Some(&State::A));
}

#[test]
fn zero_capacity_rejects_deferral() {
    let mut machine = StateMachine::new(model(), Ctx).with_deferred_queue_capacity(0);

    let report = machine.send(Ev::Ping).expect("send succeeds");

    assert!(matches!(
        report.outcome(),
        Some(EventOutcome::Denied {
            reason: DeniedReason::DeferredQueueFull
        })
    ));
}

#[test]
fn rejected_deferrals_do_not_block_recall() {
    let mut machine = StateMachine::new(model(), Ctx).with_deferred_queue_capacity(1);

    machine.send(Ev::Ping).expect("deferred");
    let rejected = machine.send(Ev::Ping).expect("rejected");
    assert!(matches!(
        rejected.outcome(),
        Some(EventOutcome::Denied {
            reason: DeniedReason::DeferredQueueFull
        })
    ));

    let report = machine.send(Ev::Go).expect("go succeeds");

    assert_eq!(machine.current_state(), Some(&State::C));
    assert_eq!(report.follow_ups().len(), 1);
    assert!(matches!(
        report.follow_ups()[0].outcome,
        EventOutcome::Accepted { .. }
    ));
}
