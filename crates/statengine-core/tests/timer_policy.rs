use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use statengine_core::{Clock, CompiledModel, Event, MachineFactory, StateMachine, TimerPolicy};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum State {
    A,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Ev {
    Tick,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Key {
    Tick,
}

impl Event for Ev {
    type Key = Key;

    fn key(&self) -> Key {
        Key::Tick
    }
}

#[derive(Clone, Debug, Default)]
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
        *self.now.lock().expect("clock mutex") += duration;
    }
}

impl Clock for ManualClock {
    fn now(&self) -> Instant {
        *self.now.lock().expect("clock mutex")
    }
}

fn periodic_model() -> CompiledModel<Ctx, State, Ev> {
    CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |state| {
            state
                .every(Duration::from_secs(1))
                .internal()
                .action(|cx, _| {
                    cx.count += 1;
                    Ok(())
                });
            state.on(Key::Tick).internal();
        })
        .build()
        .expect("model is valid")
}

#[test]
fn catch_up_policy_replays_missed_periods() {
    let clock = ManualClock::new();
    let mut machine = StateMachine::new(periodic_model(), Ctx::default())
        .with_clock(clock.clone())
        .with_timer_policy(TimerPolicy::CatchUp);

    clock.advance(Duration::from_secs(3));
    machine.poll_timers().expect("first poll");
    machine.poll_timers().expect("second poll");
    machine.poll_timers().expect("third poll");
    assert_eq!(machine.ctx().count, 3);
    assert_eq!(
        machine.next_deadline(),
        Some(clock.now() + Duration::from_secs(1))
    );

    machine.poll_timers().expect("no missed period left");
    assert_eq!(machine.ctx().count, 3);

    clock.advance(Duration::from_secs(1));
    machine.poll_timers().expect("next period");
    assert_eq!(machine.ctx().count, 4);

    machine.send(Ev::Tick).expect("internal send succeeds");
}

#[test]
fn default_policy_skips_missed_periods() {
    let clock = ManualClock::new();
    let mut machine = StateMachine::new(periodic_model(), Ctx::default()).with_clock(clock.clone());

    clock.advance(Duration::from_secs(3));
    machine.poll_timers().expect("first poll");
    assert_eq!(machine.ctx().count, 1);
    assert_eq!(
        machine.next_deadline(),
        Some(clock.now() + Duration::from_secs(1))
    );

    machine.poll_timers().expect("missed periods are skipped");
    assert_eq!(machine.ctx().count, 1);

    clock.advance(Duration::from_secs(1));
    machine.poll_timers().expect("next period");
    assert_eq!(machine.ctx().count, 2);
}

#[test]
fn factory_default_timer_policy_applies_to_builds() {
    let clock = ManualClock::new();
    let factory = MachineFactory::new(periodic_model())
        .with_default_clock(clock.clone())
        .with_default_timer_policy(TimerPolicy::CatchUp);
    let mut machine = factory
        .build_started(Ctx::default())
        .expect("start succeeds");

    clock.advance(Duration::from_secs(3));
    machine.poll_timers().expect("first poll");
    machine.poll_timers().expect("second poll");
    machine.poll_timers().expect("third poll");
    assert_eq!(machine.ctx().count, 3);
}

#[test]
fn machine_timer_policy_overrides_factory_default() {
    let clock = ManualClock::new();
    let factory = MachineFactory::new(periodic_model())
        .with_default_clock(clock.clone())
        .with_default_timer_policy(TimerPolicy::SkipMissed);
    let mut machine = factory
        .build_started(Ctx::default())
        .expect("start succeeds")
        .with_timer_policy(TimerPolicy::CatchUp);

    clock.advance(Duration::from_secs(2));
    machine.poll_timers().expect("first poll");
    machine.poll_timers().expect("second poll");
    assert_eq!(machine.ctx().count, 2);
}
