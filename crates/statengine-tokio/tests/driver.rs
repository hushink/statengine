use std::time::Duration;

use statengine_core::{CompiledModel, Event, EventOutcome, SendError, StateMachine};
use statengine_tokio::{DriverError, TokioClock, TokioMachine};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum State {
    A,
    B,
    C,
    End,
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

fn simple_model() -> CompiledModel<Ctx, State, Ev> {
    CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |s| {
            s.on(Key::Go).to(State::B);
        })
        .state(State::B, |_| {})
        .build()
        .expect("simple model is valid")
}

fn timer_model() -> CompiledModel<Ctx, State, Ev> {
    CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |s| {
            s.after(Duration::from_millis(50)).to(State::B);
        })
        .state(State::B, |_| {})
        .build()
        .expect("timer model is valid")
}

fn draining_timer_model() -> CompiledModel<Ctx, State, Ev> {
    CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |s| {
            s.after(Duration::from_millis(10))
                .to(State::B)
                .action(|_, ctx| {
                    ctx.enqueue(Ev::Ping);
                    Ok(())
                });
        })
        .state(State::B, |s| {
            s.on(Key::Ping).to(State::C);
        })
        .state(State::C, |_| {})
        .build()
        .expect("draining timer model is valid")
}

fn terminate_model() -> CompiledModel<Ctx, State, Ev> {
    CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |s| {
            s.on(Key::Go).to(State::End);
        })
        .terminate(State::End)
        .build()
        .expect("terminate model is valid")
}

#[tokio::test(start_paused = true)]
async fn driver_polls_due_timers_automatically() {
    let machine = StateMachine::new(timer_model(), Ctx).with_clock(TokioClock);
    let driver = TokioMachine::spawn(machine);

    tokio::time::sleep(Duration::from_millis(100)).await;

    let machine = driver.shutdown().await.expect("shutdown succeeds");

    assert_eq!(machine.current_state(), Some(&State::B));
    assert_eq!(machine.next_deadline(), None);
}

#[tokio::test]
async fn driver_sends_events_and_returns_reports() {
    let driver = TokioMachine::spawn(StateMachine::new(simple_model(), Ctx));

    let report = driver.send(Ev::Go).await.expect("send succeeds");

    assert!(matches!(
        report.outcome(),
        Some(EventOutcome::Accepted { .. })
    ));

    let machine = driver.shutdown().await.expect("shutdown succeeds");
    assert_eq!(machine.current_state(), Some(&State::B));
}

#[tokio::test(start_paused = true)]
async fn driver_drains_events_enqueued_by_timer_actions() {
    let machine = StateMachine::new(draining_timer_model(), Ctx).with_clock(TokioClock);
    let driver = TokioMachine::spawn(machine);

    tokio::time::sleep(Duration::from_millis(50)).await;

    let machine = driver.shutdown().await.expect("shutdown succeeds");

    assert_eq!(machine.current_state(), Some(&State::C));
}

#[tokio::test]
async fn driver_reports_machine_errors() {
    let driver = TokioMachine::spawn(StateMachine::new(terminate_model(), Ctx));

    driver.send(Ev::Go).await.expect("terminate succeeds");

    match driver.send(Ev::Go).await {
        Err(DriverError::Machine(SendError::Terminated)) => {}
        _ => panic!("expected terminated error"),
    }

    let machine = driver.shutdown().await.expect("shutdown succeeds");
    assert!(machine.is_terminated());
}
