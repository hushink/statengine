use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use statengine_core::{Clock, CompiledModel, Event, StateMachine, TriggerKind};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum State {
    A,
    B,
    C,
    D,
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

fn timer_model() -> CompiledModel<Ctx, State, Ev> {
    CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |s| {
            s.after(Duration::from_secs(1)).to(State::C);
        })
        .choice(State::C, |choice| {
            choice.branch(
                |_, guard| guard.meta.trigger == TriggerKind::Timer,
                State::B,
            );
            choice.else_(State::D);
        })
        .state(State::B, |_| {})
        .state(State::D, |_| {})
        .build()
        .expect("timer model is valid")
}

fn event_model() -> CompiledModel<Ctx, State, Ev> {
    CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |s| {
            s.on(Key::Go).to(State::C);
        })
        .choice(State::C, |choice| {
            choice.branch(
                |_, guard| guard.meta.trigger == TriggerKind::Event,
                State::B,
            );
            choice.else_(State::D);
        })
        .state(State::B, |_| {})
        .state(State::D, |_| {})
        .build()
        .expect("event model is valid")
}

#[test]
fn timer_triggered_choice_guards_see_timer_trigger() {
    let clock = ManualClock::new();
    let mut machine = StateMachine::new(timer_model(), Ctx).with_clock(clock.clone());

    clock.advance(Duration::from_secs(1));
    machine.poll_timers().expect("poll succeeds");

    assert_eq!(machine.current_state(), Some(&State::B));
}

#[test]
fn event_triggered_choice_guards_see_event_trigger() {
    let mut machine = StateMachine::new(event_model(), Ctx);

    machine.send(Ev::Go).expect("send succeeds");

    assert_eq!(machine.current_state(), Some(&State::B));
}
