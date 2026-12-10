use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use statengine_core::{Clock, CompiledModel, Event, StateMachine};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum State {
    A,
    B,
    C,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Ev {
    Go,
    Back,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum EvKey {
    Go,
    Back,
}

impl Event for Ev {
    type Key = EvKey;

    fn key(&self) -> EvKey {
        match self {
            Ev::Go => EvKey::Go,
            Ev::Back => EvKey::Back,
        }
    }
}

#[derive(Default, Debug)]
struct Ctx {
    count: usize,
}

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
        let mut now = self.now.lock().expect("clock lock");
        *now += duration;
    }
}

impl Clock for ManualClock {
    fn now(&self) -> Instant {
        *self.now.lock().expect("clock lock")
    }
}

#[test]
fn after_timer_fires_once() {
    let model = CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |s| {
            s.after(Duration::from_secs(1)).to(State::B);
        })
        .state(State::B, |_| {})
        .build()
        .expect("after timer model is valid");
    let clock = ManualClock::new();
    let mut machine = StateMachine::new(model, Ctx::default()).with_clock(clock.clone());

    assert!(machine.next_deadline().is_some());

    clock.advance(Duration::from_millis(999));
    machine.poll_timers().expect("poll succeeds");
    assert_eq!(machine.current_state(), Some(&State::A));

    clock.advance(Duration::from_millis(1));
    machine.poll_timers().expect("poll succeeds");
    assert_eq!(machine.current_state(), Some(&State::B));

    machine.poll_timers().expect("poll succeeds");
    assert_eq!(machine.current_state(), Some(&State::B));
    assert!(machine.next_deadline().is_none());
}

#[test]
fn every_timer_fires_repeatedly() {
    let model = CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |s| {
            s.every(Duration::from_secs(1)).internal().action(|cx, _| {
                cx.count += 1;
                Ok(())
            });
        })
        .build()
        .expect("every timer model is valid");
    let clock = ManualClock::new();
    let mut machine = StateMachine::new(model, Ctx::default()).with_clock(clock.clone());

    clock.advance(Duration::from_secs(1));
    machine.poll_timers().expect("poll succeeds");
    assert_eq!(machine.ctx().count, 1);
    assert_eq!(machine.current_state(), Some(&State::A));

    clock.advance(Duration::from_secs(1));
    machine.poll_timers().expect("poll succeeds");
    assert_eq!(machine.ctx().count, 2);
    assert_eq!(machine.current_state(), Some(&State::A));
}

#[test]
fn timer_is_cancelled_on_state_exit_and_rearmed_on_reentry() {
    let model = CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |s| {
            s.after(Duration::from_secs(1)).to(State::B);
            s.on(EvKey::Go).to(State::C);
        })
        .state(State::B, |_| {})
        .state(State::C, |s| {
            s.on(EvKey::Back).to(State::A);
        })
        .build()
        .expect("timer cancel model is valid");
    let clock = ManualClock::new();
    let mut machine = StateMachine::new(model, Ctx::default()).with_clock(clock.clone());

    machine.send(Ev::Go).expect("go succeeds");
    assert_eq!(machine.current_state(), Some(&State::C));

    clock.advance(Duration::from_secs(1));
    machine.poll_timers().expect("poll succeeds");
    assert_eq!(machine.current_state(), Some(&State::C));

    machine.send(Ev::Back).expect("back succeeds");
    assert_eq!(machine.current_state(), Some(&State::A));

    clock.advance(Duration::from_secs(1));
    machine.poll_timers().expect("poll succeeds");
    assert_eq!(machine.current_state(), Some(&State::B));
}
