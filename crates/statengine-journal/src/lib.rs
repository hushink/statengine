//! Event journal and deterministic replay for `statengine`.

use core::fmt;
use core::fmt::Debug;
use core::hash::Hash;
use std::sync::{Arc, Mutex};

use statengine_core::{
    ActionError, CompiledModel, Event, EventEnvelope, Listener, ListenerCtx, SendError, SendReport,
    StartError, StateMachine, TimerTrigger, TransitionMeta, TriggerKind,
};

mod file;
mod file_timer;

pub use file::FileJournal;
pub use file_timer::FileTimerJournal;

/// One recorded event with its journal sequence number.
#[derive(Debug, Clone)]
pub struct JournalEntry<E> {
    sequence: u64,
    event: EventEnvelope<E>,
}

impl<E> JournalEntry<E> {
    pub fn new(sequence: u64, event: EventEnvelope<E>) -> Self {
        Self { sequence, event }
    }

    pub fn sequence(&self) -> u64 {
        self.sequence
    }

    pub fn event(&self) -> &EventEnvelope<E> {
        &self.event
    }

    pub fn into_event(self) -> EventEnvelope<E> {
        self.event
    }
}

/// A pluggable event log.
pub trait Journal<E: Event>: Send + 'static {
    /// Appends an event and returns its sequence number.
    fn append(&mut self, event: EventEnvelope<E>) -> Result<u64, JournalError>;

    fn entries(&mut self) -> Result<Vec<JournalEntry<E>>, JournalError>;

    fn clear(&mut self) -> Result<(), JournalError>;
}

/// A journal backend failure.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum JournalError {
    Backend(String),
}

impl JournalError {
    pub fn backend(message: impl Into<String>) -> Self {
        Self::Backend(message.into())
    }
}

impl fmt::Display for JournalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Backend(message) => write!(f, "journal backend error: {message}"),
        }
    }
}

impl std::error::Error for JournalError {}

/// A process-local journal used for tests and replay.
pub struct InMemoryJournal<E: Event> {
    next_sequence: u64,
    entries: Vec<JournalEntry<E>>,
}

impl<E: Event> InMemoryJournal<E> {
    pub fn new() -> Self {
        Self {
            next_sequence: 0,
            entries: Vec::new(),
        }
    }
}

impl<E: Event> Default for InMemoryJournal<E> {
    fn default() -> Self {
        Self::new()
    }
}

impl<E: Event> Journal<E> for InMemoryJournal<E> {
    fn append(&mut self, event: EventEnvelope<E>) -> Result<u64, JournalError> {
        let sequence = self.next_sequence;
        self.next_sequence += 1;
        self.entries.push(JournalEntry::new(sequence, event));
        Ok(sequence)
    }

    fn entries(&mut self) -> Result<Vec<JournalEntry<E>>, JournalError> {
        Ok(self.entries.clone())
    }

    fn clear(&mut self) -> Result<(), JournalError> {
        self.entries.clear();
        self.next_sequence = 0;
        Ok(())
    }
}

/// One observed timer-triggered transition.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TimerRecord<S> {
    from: S,
    to: Option<S>,
    trigger: TimerTrigger,
}

impl<S> TimerRecord<S> {
    pub fn new(from: S, to: Option<S>, trigger: TimerTrigger) -> Self {
        Self { from, to, trigger }
    }

    pub fn from(&self) -> &S {
        &self.from
    }

    pub fn to(&self) -> Option<&S> {
        self.to.as_ref()
    }

    pub fn trigger(&self) -> TimerTrigger {
        self.trigger
    }
}

/// One timer record with its journal sequence number.
#[derive(Debug, Clone)]
pub struct TimerEntry<S> {
    sequence: u64,
    record: TimerRecord<S>,
}

impl<S> TimerEntry<S> {
    pub fn new(sequence: u64, record: TimerRecord<S>) -> Self {
        Self { sequence, record }
    }

    pub fn sequence(&self) -> u64 {
        self.sequence
    }

    pub fn record(&self) -> &TimerRecord<S> {
        &self.record
    }

    pub fn into_record(self) -> TimerRecord<S> {
        self.record
    }
}

/// A pluggable log of timer-triggered transitions.
pub trait TimerJournal<S: 'static>: Send + 'static {
    /// Appends a timer record and returns its sequence number.
    fn append_timer(&mut self, record: TimerRecord<S>) -> Result<u64, JournalError>;

    fn timer_entries(&mut self) -> Result<Vec<TimerEntry<S>>, JournalError>;

    fn clear_timers(&mut self) -> Result<(), JournalError>;
}

/// A process-local timer journal used for tests and inspection.
pub struct InMemoryTimerJournal<S: 'static> {
    next_sequence: u64,
    entries: Vec<TimerEntry<S>>,
}

impl<S: 'static> InMemoryTimerJournal<S> {
    pub fn new() -> Self {
        Self {
            next_sequence: 0,
            entries: Vec::new(),
        }
    }
}

impl<S: 'static> Default for InMemoryTimerJournal<S> {
    fn default() -> Self {
        Self::new()
    }
}

impl<S: Clone + Send + 'static> TimerJournal<S> for InMemoryTimerJournal<S> {
    fn append_timer(&mut self, record: TimerRecord<S>) -> Result<u64, JournalError> {
        let sequence = self.next_sequence;
        self.next_sequence += 1;
        self.entries.push(TimerEntry::new(sequence, record));
        Ok(sequence)
    }

    fn timer_entries(&mut self) -> Result<Vec<TimerEntry<S>>, JournalError> {
        Ok(self.entries.clone())
    }

    fn clear_timers(&mut self) -> Result<(), JournalError> {
        self.entries.clear();
        self.next_sequence = 0;
        Ok(())
    }
}

struct TimerTap<S: 'static> {
    records: Arc<Mutex<Vec<TimerRecord<S>>>>,
}

impl<Ctx, S, E> Listener<Ctx, S, E> for TimerTap<S>
where
    S: Clone + Debug + Send + Sync + 'static,
    E: Event,
{
    fn transition_started(
        &self,
        _cx: &Ctx,
        _out: &mut ListenerCtx<'_, E>,
        meta: &TransitionMeta<'_, S, E>,
    ) {
        if meta.trigger != TriggerKind::Timer {
            return;
        }
        let Some(trigger) = meta
            .transition
            .and_then(|transition| transition.timer_trigger())
        else {
            return;
        };
        let record = TimerRecord {
            from: meta.from.clone(),
            to: meta.to.cloned(),
            trigger,
        };
        if let Ok(mut records) = self.records.lock() {
            records.push(record);
        }
    }
}

/// A machine wrapper that journals successfully processed events.
pub struct JournaledMachine<Ctx: 'static, S: 'static, E: Event> {
    machine: StateMachine<Ctx, S, E>,
    journal: Box<dyn Journal<E>>,
    timer_journal: Option<Box<dyn TimerJournal<S>>>,
    timer_tap: Arc<Mutex<Vec<TimerRecord<S>>>>,
}

impl<Ctx, S, E> JournaledMachine<Ctx, S, E>
where
    Ctx: Send + 'static,
    S: Clone + Eq + Hash + Debug + Send + Sync + 'static,
    E: Event,
{
    pub fn new<J>(machine: StateMachine<Ctx, S, E>, journal: J) -> Self
    where
        J: Journal<E>,
    {
        Self {
            machine,
            journal: Box::new(journal),
            timer_journal: None,
            timer_tap: Arc::new(Mutex::new(Vec::new())),
        }
    }

    /// Attaches a timer journal and installs the listener that observes
    /// timer-triggered transitions.
    pub fn with_timer_journal<J>(mut self, journal: J) -> Self
    where
        J: TimerJournal<S>,
    {
        self.machine.add_listener(TimerTap {
            records: self.timer_tap.clone(),
        });
        self.timer_journal = Some(Box::new(journal));
        self
    }

    /// Polls due timers and records timer-triggered transitions.
    ///
    /// Timer records are appended after the poll succeeds. A journal failure is
    /// reported after the machine advanced.
    pub fn poll_timers(&mut self) -> Result<SendReport<S>, JournaledError> {
        let report = self.machine.poll_timers().map_err(JournaledError::Send)?;
        self.drain_timer_tap()?;
        Ok(report)
    }

    /// Returns timer records collected by this wrapper.
    pub fn timer_entries(&mut self) -> Result<Vec<TimerEntry<S>>, JournalError> {
        match &mut self.timer_journal {
            Some(journal) => journal.timer_entries(),
            None => Ok(Vec::new()),
        }
    }

    fn drain_timer_tap(&mut self) -> Result<(), JournaledError> {
        let records = {
            let mut records = self.timer_tap.lock().map_err(|_| {
                JournaledError::Journal(JournalError::backend("timer tap mutex poisoned"))
            })?;
            std::mem::take(&mut *records)
        };
        if let Some(journal) = &mut self.timer_journal {
            for record in records {
                journal
                    .append_timer(record)
                    .map_err(JournaledError::Journal)?;
            }
        }
        Ok(())
    }

    /// Sends an event and records it after the machine accepted the send.
    ///
    /// A journal failure is reported after the machine advanced; callers that
    /// need atomicity should persist a snapshot on error.
    pub fn send(
        &mut self,
        event: impl Into<EventEnvelope<E>>,
    ) -> Result<SendReport<S>, JournaledError> {
        let event = event.into();
        let report = self
            .machine
            .send(event.clone())
            .map_err(JournaledError::Send)?;
        self.journal
            .append(event)
            .map_err(JournaledError::Journal)?;
        Ok(report)
    }

    pub fn entries(&mut self) -> Result<Vec<JournalEntry<E>>, JournalError> {
        self.journal.entries()
    }

    pub fn machine(&self) -> &StateMachine<Ctx, S, E> {
        &self.machine
    }

    pub fn machine_mut(&mut self) -> &mut StateMachine<Ctx, S, E> {
        &mut self.machine
    }

    pub fn into_parts(self) -> (StateMachine<Ctx, S, E>, Box<dyn Journal<E>>) {
        (self.machine, self.journal)
    }

    pub fn into_machine(self) -> StateMachine<Ctx, S, E> {
        self.machine
    }
}

/// Why a journaled send failed.
#[derive(Debug)]
#[non_exhaustive]
pub enum JournaledError {
    Send(SendError),
    Journal(JournalError),
}

impl fmt::Display for JournaledError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Send(error) => write!(f, "send failed: {error}"),
            Self::Journal(error) => write!(f, "journal failed: {error}"),
        }
    }
}

impl std::error::Error for JournaledError {}

/// A replayed machine plus the number of events applied.
pub struct ReplayOutcome<Ctx: 'static, S: 'static, E: Event> {
    machine: StateMachine<Ctx, S, E>,
    events_replayed: usize,
}

impl<Ctx: 'static, S: 'static, E: Event> ReplayOutcome<Ctx, S, E> {
    pub fn machine(&self) -> &StateMachine<Ctx, S, E> {
        &self.machine
    }

    pub fn machine_mut(&mut self) -> &mut StateMachine<Ctx, S, E> {
        &mut self.machine
    }

    pub fn into_machine(self) -> StateMachine<Ctx, S, E> {
        self.machine
    }

    pub fn events_replayed(&self) -> usize {
        self.events_replayed
    }
}

/// Why a replay failed.
#[derive(Debug)]
#[non_exhaustive]
pub enum ReplayError {
    Journal(JournalError),
    Start(StartError),
    Send(SendError),
    Action(ActionError),
}

impl fmt::Display for ReplayError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Journal(error) => write!(f, "journal failed: {error}"),
            Self::Start(error) => write!(f, "replay start failed: {error}"),
            Self::Send(error) => write!(f, "replay send failed: {error}"),
            Self::Action(error) => write!(f, "replay action failed: {error}"),
        }
    }
}

impl std::error::Error for ReplayError {}

/// Starts a fresh machine and replays every journaled event in order.
pub fn replay_started<Ctx, S, E>(
    model: CompiledModel<Ctx, S, E>,
    ctx: Ctx,
    journal: &mut dyn Journal<E>,
) -> Result<ReplayOutcome<Ctx, S, E>, ReplayError>
where
    Ctx: Send + 'static,
    S: Clone + Eq + Hash + Debug + Send + Sync + 'static,
    E: Event,
{
    let entries = journal.entries().map_err(ReplayError::Journal)?;

    let mut machine = StateMachine::uninitialized(model, ctx);
    machine.start().map_err(ReplayError::Start)?;

    let mut events_replayed = 0;
    for entry in entries {
        let report = machine
            .send(entry.into_event())
            .map_err(ReplayError::Send)?;
        if let Err(error) = report.ensure_ok() {
            return Err(ReplayError::Action(error.clone()));
        }
        events_replayed += 1;
    }

    Ok(ReplayOutcome {
        machine,
        events_replayed,
    })
}
