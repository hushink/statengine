use std::fs;

use statengine_core::{CompiledModel, Event, EventEnvelope, HeaderValue};
use statengine_journal::{FileJournal, Journal, JournalError, replay_started};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum State {
    A,
    B,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
enum Ev {
    Go,
    Note { text: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Key {
    Go,
    Note,
}

impl Event for Ev {
    type Key = Key;

    fn key(&self) -> Key {
        match self {
            Ev::Go => Key::Go,
            Ev::Note { .. } => Key::Note,
        }
    }
}

fn model() -> CompiledModel<(), State, Ev> {
    CompiledModel::<(), State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |s| {
            s.on(Key::Go).to(State::B);
            s.on(Key::Note).internal();
        })
        .state(State::B, |_| {})
        .build()
        .expect("model is valid")
}

#[test]
fn file_journal_round_trips_entries() {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = directory.path().join("events.jsonl");
    let mut journal = FileJournal::<Ev>::new(&path);

    assert_eq!(
        journal
            .append(EventEnvelope::new(Ev::Go).with_header("tenant", "acme"))
            .expect("append"),
        0
    );
    assert_eq!(
        journal
            .append(EventEnvelope::new(Ev::Note {
                text: "hello".to_string(),
            }))
            .expect("append"),
        1
    );

    let entries = journal.entries().expect("entries");
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].sequence(), 0);
    assert_eq!(entries[0].event().payload(), &Ev::Go);
    assert_eq!(
        entries[0].event().headers().get("tenant"),
        Some(&HeaderValue::String("acme".to_string()))
    );
    assert_eq!(entries[1].sequence(), 1);
    assert_eq!(
        entries[1].event().payload(),
        &Ev::Note {
            text: "hello".to_string(),
        }
    );
}

#[test]
fn file_journal_continues_sequence_after_reopen() {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = directory.path().join("events.jsonl");

    {
        let mut journal = FileJournal::<Ev>::new(&path);
        journal.append(EventEnvelope::new(Ev::Go)).expect("append");
        journal
            .append(EventEnvelope::new(Ev::Note {
                text: "first".to_string(),
            }))
            .expect("append");
    }

    let mut reopened = FileJournal::<Ev>::new(&path);
    assert_eq!(
        reopened
            .append(EventEnvelope::new(Ev::Go))
            .expect("append after reopen"),
        2
    );
    assert_eq!(reopened.entries().expect("entries").len(), 3);
}

#[test]
fn file_journal_clear_resets_the_file() {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = directory.path().join("events.jsonl");
    let mut journal = FileJournal::<Ev>::new(&path);

    journal.append(EventEnvelope::new(Ev::Go)).expect("append");
    journal.clear().expect("clear");

    assert!(journal.entries().expect("entries").is_empty());
    assert_eq!(
        journal
            .append(EventEnvelope::new(Ev::Go))
            .expect("append after clear"),
        0
    );
}

#[test]
fn file_journal_reports_malformed_lines() {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = directory.path().join("events.jsonl");
    fs::write(&path, "{not json}\n").expect("write corrupt journal");

    let mut journal = FileJournal::<Ev>::new(&path);
    assert!(matches!(journal.entries(), Err(JournalError::Backend(_))));
}

#[test]
fn replay_started_reads_file_journal_entries() {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = directory.path().join("events.jsonl");
    let mut journal = FileJournal::<Ev>::new(&path);
    journal.append(EventEnvelope::new(Ev::Go)).expect("append");

    let outcome = replay_started(model(), (), &mut journal).expect("replay succeeds");

    assert_eq!(outcome.machine().current_state(), Some(&State::B));
    assert_eq!(outcome.events_replayed(), 1);
}
