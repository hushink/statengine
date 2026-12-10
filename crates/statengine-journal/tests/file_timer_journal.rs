use std::fs;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use statengine_core::{Clock, CompiledModel, Event, StateMachine, TimerTrigger};
use statengine_journal::{
    FileTimerJournal, InMemoryJournal, JournalError, JournaledMachine, TimerJournal, TimerRecord,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
enum State {
    A,
    B,
}

#[allow(dead_code)]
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
            s.after(Duration::from_secs(5)).to(State::B);
        })
        .state(State::B, |_| {})
        .build()
        .expect("timer model is valid")
}

#[test]
fn file_timer_journal_round_trips_records() {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = directory.path().join("timers.jsonl");
    let mut journal = FileTimerJournal::<State>::new(&path);

    assert_eq!(
        journal
            .append_timer(TimerRecord::new(
                State::A,
                Some(State::B),
                TimerTrigger::After(Duration::from_secs(5)),
            ))
            .expect("append"),
        0
    );
    assert_eq!(
        journal
            .append_timer(TimerRecord::new(
                State::B,
                None,
                TimerTrigger::Every(Duration::from_millis(250)),
            ))
            .expect("append"),
        1
    );

    let entries = journal.timer_entries().expect("entries");
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].sequence(), 0);
    assert_eq!(entries[0].record().from(), &State::A);
    assert_eq!(entries[0].record().to(), Some(&State::B));
    assert_eq!(
        entries[0].record().trigger(),
        TimerTrigger::After(Duration::from_secs(5))
    );
    assert_eq!(entries[1].sequence(), 1);
    assert_eq!(entries[1].record().to(), None);
    assert_eq!(
        entries[1].record().trigger(),
        TimerTrigger::Every(Duration::from_millis(250))
    );

    journal.clear_timers().expect("clear");
    assert!(journal.timer_entries().expect("entries").is_empty());
}

#[test]
fn file_timer_journal_continues_sequence_after_reopen() {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = directory.path().join("timers.jsonl");
    let record = TimerRecord::new(
        State::A,
        Some(State::B),
        TimerTrigger::After(Duration::from_secs(1)),
    );

    {
        let mut journal = FileTimerJournal::<State>::new(&path);
        journal.append_timer(record.clone()).expect("append");
        journal.append_timer(record.clone()).expect("append");
    }

    let mut reopened = FileTimerJournal::<State>::new(&path);
    assert_eq!(
        reopened.append_timer(record).expect("append after reopen"),
        2
    );
    assert_eq!(reopened.timer_entries().expect("entries").len(), 3);
}

#[test]
fn file_timer_journal_reports_malformed_lines() {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = directory.path().join("timers.jsonl");
    fs::write(&path, "{not json}\n").expect("write corrupt journal");

    let mut journal = FileTimerJournal::<State>::new(&path);
    assert!(matches!(
        journal.timer_entries(),
        Err(JournalError::Backend(_))
    ));
}

#[test]
fn poll_timers_writes_file_timer_journal_entries() {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = directory.path().join("timers.jsonl");
    let clock = ManualClock::new();
    let mut machine = StateMachine::uninitialized(timer_model(), ()).with_clock(clock.clone());
    machine.start().expect("start succeeds");
    let mut journaled = JournaledMachine::new(machine, InMemoryJournal::new())
        .with_timer_journal(FileTimerJournal::<State>::new(&path));

    clock.advance(Duration::from_secs(5));
    journaled.poll_timers().expect("poll succeeds");

    let mut reopened = FileTimerJournal::<State>::new(&path);
    let entries = reopened.timer_entries().expect("entries");
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].record().from(), &State::A);
    assert_eq!(entries[0].record().to(), Some(&State::B));
    assert_eq!(
        entries[0].record().trigger(),
        TimerTrigger::After(Duration::from_secs(5))
    );
}
