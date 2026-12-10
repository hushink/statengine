use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use statengine_core::{Clock, CompiledModel, Event, StateMachine, TimerTrigger};
use statengine_journal::{
    InMemoryJournal, InMemoryTimerJournal, JournaledMachine, TimerJournal, TimerRecord,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum State {
    A,
    B,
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

fn timer_model() -> CompiledModel<(), State, Ev> {
    CompiledModel::<(), State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |s| {
            s.on(Key::Ping).internal();
            s.after(Duration::from_secs(5)).to(State::B);
        })
        .state(State::B, |_| {})
        .build()
        .expect("model is valid")
}

#[test]
fn poll_timers_records_timer_transitions() {
    let clock = ManualClock::new();
    let mut machine = StateMachine::uninitialized(timer_model(), ()).with_clock(clock.clone());
    machine.start().expect("start succeeds");
    let mut journaled = JournaledMachine::new(machine, InMemoryJournal::new())
        .with_timer_journal(InMemoryTimerJournal::new());

    clock.advance(Duration::from_secs(5));
    journaled.poll_timers().expect("poll succeeds");

    assert_eq!(journaled.machine().current_state(), Some(&State::B));
    let entries = journaled.timer_entries().expect("timer entries");
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].sequence(), 0);
    assert_eq!(entries[0].record().from(), &State::A);
    assert_eq!(entries[0].record().to(), Some(&State::B));
    assert_eq!(
        entries[0].record().trigger(),
        TimerTrigger::After(Duration::from_secs(5))
    );
    assert!(journaled.entries().expect("event entries").is_empty());
}

#[test]
fn poll_timers_without_a_timer_journal_is_silent() {
    let clock = ManualClock::new();
    let mut machine = StateMachine::uninitialized(timer_model(), ()).with_clock(clock.clone());
    machine.start().expect("start succeeds");
    let mut journaled = JournaledMachine::new(machine, InMemoryJournal::new());

    clock.advance(Duration::from_secs(5));
    journaled.poll_timers().expect("poll succeeds");

    assert_eq!(journaled.machine().current_state(), Some(&State::B));
    assert!(journaled.timer_entries().expect("timer entries").is_empty());
    assert!(journaled.entries().expect("event entries").is_empty());
}

#[test]
fn event_sends_do_not_create_timer_entries() {
    let clock = ManualClock::new();
    let mut machine = StateMachine::uninitialized(timer_model(), ()).with_clock(clock.clone());
    machine.start().expect("start succeeds");
    let mut journaled = JournaledMachine::new(machine, InMemoryJournal::new())
        .with_timer_journal(InMemoryTimerJournal::new());

    journaled.send(Ev::Ping).expect("ping succeeds");

    assert_eq!(journaled.entries().expect("event entries").len(), 1);
    assert!(journaled.timer_entries().expect("timer entries").is_empty());
}

#[test]
fn in_memory_timer_journal_sequences_and_clears() {
    let mut journal = InMemoryTimerJournal::<State>::new();
    let record = TimerRecord::new(
        State::A,
        Some(State::B),
        TimerTrigger::After(Duration::from_secs(1)),
    );

    assert_eq!(journal.append_timer(record.clone()).expect("append"), 0);
    assert_eq!(journal.append_timer(record).expect("append"), 1);
    assert_eq!(journal.timer_entries().expect("entries").len(), 2);

    journal.clear_timers().expect("clear");
    assert!(journal.timer_entries().expect("entries").is_empty());
}
