use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use statengine_core::{Clock, CompiledModel, Event, MachineFactory, MachineId, StateMachine};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum State {
    A,
    B,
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

fn timer_model() -> CompiledModel<Ctx, State, Ev> {
    CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |state| {
            state.after(Duration::from_secs(10)).to(State::B);
            state.on(Key::Go).internal();
        })
        .state(State::B, |_| {})
        .build()
        .expect("model is valid")
}

#[test]
fn default_clock_arms_timers_on_build_started() {
    let clock = ManualClock::new();
    let factory = MachineFactory::new(timer_model()).with_default_clock(clock.clone());
    let start = clock.now();

    let mut machine = factory.build_started(Ctx).expect("start succeeds");
    assert_eq!(
        machine.next_deadline(),
        Some(start + Duration::from_secs(10))
    );

    clock.advance(Duration::from_secs(10));
    machine.poll_timers().expect("poll timers");
    assert_eq!(machine.current_state(), Some(&State::B));
}

#[test]
fn default_clock_is_used_by_restore() {
    let first = ManualClock::new();
    let factory = MachineFactory::new(timer_model()).with_default_clock(first.clone());
    let machine = factory.build_started(Ctx).expect("start succeeds");
    let id = MachineId::new("factory-default-restore");

    first.advance(Duration::from_secs(4));
    let snapshot = machine.snapshot(id);

    let second = ManualClock::new();
    let factory = MachineFactory::new(timer_model()).with_default_clock(second.clone());
    let mut restored = factory.restore(snapshot).expect("restore succeeds");
    let restored_at = second.now();
    assert_eq!(
        restored.next_deadline(),
        Some(restored_at + Duration::from_secs(6))
    );

    second.advance(Duration::from_secs(6));
    restored.poll_timers().expect("poll timers");
    assert_eq!(restored.current_state(), Some(&State::B));
}

#[test]
fn explicit_clock_overrides_default_clock() {
    let default_clock = ManualClock::new();
    let explicit_clock = ManualClock::new();
    let factory = MachineFactory::new(timer_model()).with_default_clock(default_clock.clone());

    let mut machine = factory
        .build_started_with_clock(Ctx, explicit_clock.clone())
        .expect("start succeeds");

    default_clock.advance(Duration::from_secs(10));
    let report = machine.poll_timers().expect("poll timers");
    assert!(report.results().is_empty());
    assert_eq!(machine.current_state(), Some(&State::A));

    explicit_clock.advance(Duration::from_secs(10));
    machine.poll_timers().expect("poll timers");
    assert_eq!(machine.current_state(), Some(&State::B));
}

#[allow(dead_code)]
fn _send_is_available(machine: &mut StateMachine<Ctx, State, Ev>) {
    machine.send(Ev::Go).expect("send succeeds");
}
