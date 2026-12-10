use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use statengine_core::{CompiledModel, Event, StateMachine};
use statengine_otel::Telemetry;
use tracing::field::{Field, Visit};
use tracing::level_filters::LevelFilter;
use tracing::span::{Attributes, Id, Record};
use tracing::{Event as TracingEvent, Metadata, Subscriber};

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

fn model() -> CompiledModel<(), State, Ev> {
    CompiledModel::<(), State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |state| {
            state.on(Key::Go).to(State::B);
        })
        .state(State::B, |_| {})
        .build()
        .expect("model is valid")
}

type CapturedEvents = Vec<(String, Option<String>)>;

#[derive(Clone, Default)]
struct Captured {
    events: Arc<Mutex<CapturedEvents>>,
}

impl Captured {
    fn events(&self) -> CapturedEvents {
        self.events.lock().expect("capture mutex").clone()
    }
}

struct NestingSubscriber {
    captured: Captured,
    names: Mutex<HashMap<u64, String>>,
    stack: Mutex<Vec<u64>>,
    next_id: AtomicU64,
}

struct MessageVisitor<'a>(&'a mut String);

impl Visit for MessageVisitor<'_> {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            *self.0 = format!("{value:?}");
        }
    }
}

impl Subscriber for NestingSubscriber {
    fn enabled(&self, _metadata: &Metadata<'_>) -> bool {
        true
    }

    fn max_level_hint(&self) -> Option<LevelFilter> {
        Some(LevelFilter::TRACE)
    }

    fn new_span(&self, attributes: &Attributes<'_>) -> Id {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        self.names
            .lock()
            .expect("span names mutex")
            .insert(id, attributes.metadata().name().to_string());
        Id::from_u64(id)
    }

    fn record(&self, _span: &Id, _values: &Record<'_>) {}

    fn record_follows_from(&self, _span: &Id, _follows: &Id) {}

    fn event(&self, event: &TracingEvent<'_>) {
        let mut message = String::new();
        event.record(&mut MessageVisitor(&mut message));
        let current = self
            .stack
            .lock()
            .expect("span stack mutex")
            .last()
            .copied()
            .and_then(|id| {
                self.names
                    .lock()
                    .expect("span names mutex")
                    .get(&id)
                    .cloned()
            });
        self.captured
            .events
            .lock()
            .expect("capture mutex")
            .push((message, current));
    }

    fn enter(&self, span: &Id) {
        self.stack
            .lock()
            .expect("span stack mutex")
            .push(span.into_u64());
    }

    fn exit(&self, _span: &Id) {
        self.stack.lock().expect("span stack mutex").pop();
    }
}

#[test]
fn state_events_are_nested_inside_the_transition_span() {
    let captured = Captured::default();
    let subscriber = NestingSubscriber {
        captured: captured.clone(),
        names: Mutex::new(HashMap::new()),
        stack: Mutex::new(Vec::new()),
        next_id: AtomicU64::new(1),
    };
    let _guard = tracing::subscriber::set_default(subscriber);

    let mut machine = StateMachine::new(model(), ());
    machine.add_listener(Telemetry::new());
    machine.send(Ev::Go).expect("send succeeds");

    let events = captured.events();
    let span_of = |message: &str| {
        events
            .iter()
            .find(|(captured, _)| captured == message)
            .unwrap_or_else(|| panic!("missing event `{message}` in {events:?}"))
            .1
            .clone()
    };

    assert_eq!(
        span_of("transition started").as_deref(),
        Some("statengine.transition")
    );
    assert_eq!(
        span_of("state exited").as_deref(),
        Some("statengine.transition")
    );
    assert_eq!(
        span_of("state entered").as_deref(),
        Some("statengine.transition")
    );
    assert_eq!(
        span_of("transition completed").as_deref(),
        Some("statengine.transition")
    );
}
