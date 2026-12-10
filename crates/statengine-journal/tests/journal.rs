use statengine_core::{
    ActionError, CompiledModel, Event, EventEnvelope, HeaderValue, SendError, StateMachine,
};
use statengine_journal::{
    InMemoryJournal, Journal, JournalError, JournaledError, JournaledMachine, ReplayError,
    replay_started,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum State {
    A,
    B,
    C,
    End,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Ev {
    Go,
    Next,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Key {
    Go,
    Next,
}

impl Event for Ev {
    type Key = Key;

    fn key(&self) -> Key {
        match self {
            Ev::Go => Key::Go,
            Ev::Next => Key::Next,
        }
    }
}

#[derive(Clone, Debug, Default)]
struct Ctx {
    actions: usize,
}

fn model() -> CompiledModel<Ctx, State, Ev> {
    CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::A)
        .initial_action(|cx, _| {
            cx.actions += 1;
            Ok(())
        })
        .state(State::A, |s| {
            s.on(Key::Go).to(State::B).action(|cx, _| {
                cx.actions += 1;
                Ok(())
            });
        })
        .state(State::B, |s| {
            s.on(Key::Next).to(State::C).action(|cx, _| {
                cx.actions += 1;
                Ok(())
            });
        })
        .state(State::C, |_| {})
        .build()
        .expect("model is valid")
}

fn failing_model() -> CompiledModel<Ctx, State, Ev> {
    CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |s| {
            s.on(Key::Go)
                .to(State::B)
                .action(|_, _| Err(ActionError::new("boom")));
        })
        .state(State::B, |_| {})
        .build()
        .expect("failing model is valid")
}

fn terminate_model() -> CompiledModel<Ctx, State, Ev> {
    CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |s| {
            s.on(Key::Go).to(State::End);
        })
        .terminate(State::End)
        .build()
        .expect("terminate model is valid")
}

fn started(model: CompiledModel<Ctx, State, Ev>) -> StateMachine<Ctx, State, Ev> {
    let mut machine = StateMachine::uninitialized(model, Ctx::default());
    machine.start().expect("start succeeds");
    machine
}

struct FailingJournal;

impl Journal<Ev> for FailingJournal {
    fn append(&mut self, _event: EventEnvelope<Ev>) -> Result<u64, JournalError> {
        Err(JournalError::backend("offline"))
    }

    fn entries(&mut self) -> Result<Vec<statengine_journal::JournalEntry<Ev>>, JournalError> {
        Ok(Vec::new())
    }

    fn clear(&mut self) -> Result<(), JournalError> {
        Ok(())
    }
}

#[test]
fn journal_records_events_with_metadata() {
    let mut machine = JournaledMachine::new(started(model()), InMemoryJournal::new());

    machine
        .send(EventEnvelope::new(Ev::Go).with_header("tenant", "acme"))
        .expect("send succeeds");

    let entries = machine.entries().expect("entries");
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].sequence(), 0);
    assert_eq!(
        entries[0].event().headers().get("tenant"),
        Some(&HeaderValue::String("acme".to_string()))
    );
}

#[test]
fn replay_reconstructs_state_and_context() {
    let mut machine = JournaledMachine::new(started(model()), InMemoryJournal::new());
    machine.send(Ev::Go).expect("go");
    machine.send(Ev::Next).expect("next");

    let (_, mut journal) = machine.into_parts();
    let outcome = replay_started(model(), Ctx::default(), &mut *journal).expect("replay");

    assert_eq!(outcome.machine().current_state(), Some(&State::C));
    assert_eq!(outcome.machine().ctx().actions, 3);
    assert_eq!(outcome.events_replayed(), 2);
}

#[test]
fn replay_reports_send_errors() {
    let mut journal = InMemoryJournal::new();
    journal
        .append(EventEnvelope::new(Ev::Go))
        .expect("first append");
    journal
        .append(EventEnvelope::new(Ev::Go))
        .expect("second append");

    match replay_started(terminate_model(), Ctx::default(), &mut journal) {
        Err(ReplayError::Send(SendError::Terminated)) => {}
        _ => panic!("expected terminated replay error"),
    }
}

#[test]
fn replay_reports_action_failures() {
    let mut journal = InMemoryJournal::new();
    journal.append(EventEnvelope::new(Ev::Go)).expect("append");

    match replay_started(failing_model(), Ctx::default(), &mut journal) {
        Err(ReplayError::Action(error)) => assert_eq!(error.message(), "boom"),
        _ => panic!("expected action replay error"),
    }
}

#[test]
fn journal_failures_are_reported_after_processing() {
    let mut machine = JournaledMachine::new(started(model()), FailingJournal);

    let error = machine.send(Ev::Go).expect_err("journal fails");

    assert!(matches!(error, JournaledError::Journal(_)));
    assert_eq!(machine.machine().current_state(), Some(&State::B));
}

#[test]
fn in_memory_journal_sequences_and_clears() {
    let mut journal = InMemoryJournal::new();

    assert_eq!(journal.append(EventEnvelope::new(Ev::Go)).expect("one"), 0);
    assert_eq!(
        journal.append(EventEnvelope::new(Ev::Next)).expect("two"),
        1
    );

    let entries = journal.entries().expect("entries");
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[1].sequence(), 1);

    journal.clear().expect("clear");
    assert!(journal.entries().expect("entries").is_empty());
}
