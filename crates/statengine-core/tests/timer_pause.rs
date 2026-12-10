use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use statengine_core::{Clock, CompiledModel, Event, MachineId, StateMachine};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum State {
    A,
    B,
}

#[allow(dead_code)]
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

fn model() -> CompiledModel<Ctx, State, Ev> {
    CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |s| {
            s.after(Duration::from_secs(10)).to(State::B);
        })
        .state(State::B, |_| {})
        .build()
        .expect("model is valid")
}

#[test]
fn stop_and_start_preserve_timer_remaining() {
    let clock = ManualClock::new();
    let mut machine = StateMachine::new(model(), Ctx).with_clock(clock.clone());

    clock.advance(Duration::from_secs(4));
    machine.stop();
    clock.advance(Duration::from_secs(100));

    machine.start().expect("start succeeds");
    assert_eq!(
        machine.next_deadline(),
        Some(clock.now() + Duration::from_secs(6))
    );

    clock.advance(Duration::from_secs(6));
    machine.poll_timers().expect("poll succeeds");

    assert_eq!(machine.current_state(), Some(&State::B));
}

#[test]
fn reset_clears_suspended_timers() {
    let clock = ManualClock::new();
    let mut machine = StateMachine::new(model(), Ctx).with_clock(clock.clone());

    clock.advance(Duration::from_secs(4));
    machine.stop();
    machine.reset();
    machine.start().expect("start succeeds");

    assert_eq!(
        machine.next_deadline(),
        Some(clock.now() + Duration::from_secs(10))
    );

    clock.advance(Duration::from_secs(10));
    machine.poll_timers().expect("poll succeeds");

    assert_eq!(machine.current_state(), Some(&State::B));
}

#[test]
fn replacing_the_clock_keeps_stopped_timers_suspended() {
    let clock = ManualClock::new();
    let machine = StateMachine::new(model(), Ctx).with_clock(clock.clone());

    clock.advance(Duration::from_secs(4));
    let mut machine = machine;
    machine.stop();

    let new_clock = ManualClock::new();
    let mut machine = machine.with_clock(new_clock.clone());

    assert!(machine.is_stopped());
    assert_eq!(machine.next_deadline(), None);

    machine.start().expect("start succeeds");
    assert_eq!(
        machine.next_deadline(),
        Some(new_clock.now() + Duration::from_secs(6))
    );

    new_clock.advance(Duration::from_secs(6));
    machine.poll_timers().expect("poll succeeds");

    assert_eq!(machine.current_state(), Some(&State::B));
}

#[test]
fn stopped_snapshot_preserves_timer_remaining() {
    let clock = ManualClock::new();
    let mut machine = StateMachine::new(model(), Ctx).with_clock(clock.clone());

    clock.advance(Duration::from_secs(4));
    machine.stop();

    let snapshot = machine.snapshot(MachineId::new("paused-1"));

    assert_eq!(
        snapshot.lifecycle(),
        statengine_core::LifecycleState::Stopped
    );
    assert_eq!(snapshot.timers().len(), 1);
    assert_eq!(snapshot.timers()[0].remaining(), Duration::from_secs(6));

    let mut restored = StateMachine::restore_with_clock(model(), snapshot, clock.clone())
        .expect("restore succeeds");

    assert!(restored.is_stopped());
    assert_eq!(restored.next_deadline(), None);

    restored.start().expect("start succeeds");
    assert_eq!(
        restored.next_deadline(),
        Some(clock.now() + Duration::from_secs(6))
    );

    clock.advance(Duration::from_secs(6));
    restored.poll_timers().expect("poll succeeds");

    assert_eq!(restored.current_state(), Some(&State::B));
}
