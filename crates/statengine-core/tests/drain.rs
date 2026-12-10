use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use statengine_core::{Clock, CompiledModel, Event, EventOutcome, StateMachine};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum State {
    A,
    B,
    C,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Ev {
    Ping,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Key {
    Ping,
}

impl Event for Ev {
    type Key = Key;

    fn key(&self) -> Key {
        Key::Ping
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

fn model() -> CompiledModel<Ctx, State, Ev> {
    CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |s| {
            s.after(Duration::from_secs(1))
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
        .expect("model is valid")
}

#[test]
fn drain_processes_events_enqueued_by_timer_actions() {
    let clock = ManualClock::new();
    let mut machine = StateMachine::new(model(), Ctx).with_clock(clock.clone());

    clock.advance(Duration::from_secs(1));
    let report = machine.poll_timers().expect("timers poll");

    assert_eq!(machine.current_state(), Some(&State::B));
    assert!(matches!(
        report.outcome(),
        Some(EventOutcome::Accepted { .. })
    ));

    let drained = machine.drain().expect("drain succeeds");

    assert_eq!(machine.current_state(), Some(&State::C));
    assert!(drained.results().is_empty());
    assert_eq!(drained.follow_ups().len(), 1);
    assert!(matches!(
        drained.follow_ups()[0].outcome,
        EventOutcome::Accepted { .. }
    ));

    let empty = machine.drain().expect("empty drain succeeds");
    assert!(empty.results().is_empty());
    assert!(empty.follow_ups().is_empty());
}

#[test]
fn drain_rejects_non_running_machines() {
    let mut machine = StateMachine::uninitialized(model(), Ctx);

    assert!(matches!(
        machine.drain(),
        Err(statengine_core::SendError::NotRunning)
    ));
}
