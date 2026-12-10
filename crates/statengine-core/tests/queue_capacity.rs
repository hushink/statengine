use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use statengine_core::{Clock, CompiledModel, Event, SendError, StateMachine};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum State {
    A,
    B,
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
            s.on(Key::Go).to(State::B).action(|_, ctx| {
                ctx.enqueue(Ev::Ping);
                ctx.enqueue(Ev::Ping);
                ctx.enqueue(Ev::Ping);
                Ok(())
            });
        })
        .state(State::B, |_| {})
        .build()
        .expect("model is valid")
}

fn timer_model() -> CompiledModel<Ctx, State, Ev> {
    CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |s| {
            s.after(Duration::from_secs(1))
                .to(State::B)
                .action(|_, ctx| {
                    ctx.enqueue(Ev::Ping);
                    ctx.enqueue(Ev::Ping);
                    ctx.enqueue(Ev::Ping);
                    Ok(())
                });
        })
        .state(State::B, |_| {})
        .build()
        .expect("timer model is valid")
}

#[test]
fn follow_up_overflow_returns_event_queue_full() {
    let mut machine = StateMachine::new(model(), Ctx).with_event_queue_capacity(2);

    let error = machine.send(Ev::Go).expect_err("queue overflow is fatal");

    assert_eq!(error, SendError::EventQueueFull);
    assert_eq!(machine.current_state(), Some(&State::B));
}

#[test]
fn zero_capacity_rejects_the_primary_event() {
    let mut machine = StateMachine::new(model(), Ctx).with_event_queue_capacity(0);

    let error = machine.send(Ev::Go).expect_err("queue is full");

    assert_eq!(error, SendError::EventQueueFull);
    assert_eq!(machine.current_state(), Some(&State::A));
}

#[test]
fn default_capacity_allows_normal_follow_ups() {
    let mut machine = StateMachine::new(model(), Ctx);

    let report = machine.send(Ev::Go).expect("send succeeds");

    assert_eq!(report.follow_ups().len(), 3);
    assert_eq!(machine.current_state(), Some(&State::B));
}

#[test]
fn timer_action_overflow_returns_event_queue_full() {
    let clock = ManualClock::new();
    let mut machine = StateMachine::new(timer_model(), Ctx)
        .with_clock(clock.clone())
        .with_event_queue_capacity(2);

    clock.advance(Duration::from_secs(1));

    let error = machine.poll_timers().expect_err("queue overflow is fatal");

    assert_eq!(error, SendError::EventQueueFull);
    assert_eq!(machine.current_state(), Some(&State::B));
}
