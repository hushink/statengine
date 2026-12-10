use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use statengine_core::{CompiledModel, Event, EventEnvelope, HeaderMap, HeaderValue, StateMachine};
use statengine_otel::{Telemetry, TraceContext};
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::{Event as TracingEvent, Metadata, Subscriber};

const TRACEPARENT: &str = "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01";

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
        .state(State::A, |s| {
            s.on(Key::Go).to(State::B);
        })
        .state(State::B, |_| {})
        .build()
        .expect("model is valid")
}

#[derive(Clone, Default)]
struct Capture {
    fields: Arc<Mutex<Vec<(String, String)>>>,
}

impl Capture {
    fn fields(&self) -> Vec<(String, String)> {
        self.fields.lock().expect("capture mutex").clone()
    }
}

struct CaptureSubscriber {
    capture: Capture,
    next_id: AtomicU64,
}

struct Visitor<'a>(&'a mut Vec<(String, String)>);

impl Visit for Visitor<'_> {
    fn record_str(&mut self, field: &Field, value: &str) {
        self.0.push((field.name().to_string(), value.to_string()));
    }

    fn record_bool(&mut self, field: &Field, value: bool) {
        self.0.push((field.name().to_string(), value.to_string()));
    }

    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        self.0
            .push((field.name().to_string(), format!("{value:?}")));
    }
}

impl Subscriber for CaptureSubscriber {
    fn enabled(&self, _metadata: &Metadata<'_>) -> bool {
        true
    }

    fn new_span(&self, span: &Attributes<'_>) -> Id {
        let mut fields = self.capture.fields.lock().expect("capture mutex");
        span.record(&mut Visitor(&mut fields));
        Id::from_u64(self.next_id.fetch_add(1, Ordering::Relaxed))
    }

    fn record(&self, _span: &Id, values: &Record<'_>) {
        let mut fields = self.capture.fields.lock().expect("capture mutex");
        values.record(&mut Visitor(&mut fields));
    }

    fn record_follows_from(&self, _span: &Id, _follows: &Id) {}

    fn event(&self, _event: &TracingEvent<'_>) {}

    fn enter(&self, _span: &Id) {}

    fn exit(&self, _span: &Id) {}
}

#[test]
fn traceparent_round_trips_through_headers() {
    let context = TraceContext::parse_traceparent(TRACEPARENT).expect("parses");
    assert_eq!(context.trace_id_hex(), "4bf92f3577b34da6a3ce929d0e0e4736");
    assert_eq!(context.span_id_hex(), "00f067aa0ba902b7");
    assert!(context.sampled());
    assert_eq!(context.traceparent(), TRACEPARENT);

    let mut headers = HeaderMap::new();
    context.inject(&mut headers);
    assert_eq!(
        headers.get("traceparent"),
        Some(&HeaderValue::String(TRACEPARENT.to_string()))
    );
    assert_eq!(TraceContext::extract(&headers), Some(context));
}

#[test]
fn tracestate_is_preserved_and_stale_state_is_cleared() {
    let context = TraceContext::parse_traceparent(TRACEPARENT)
        .expect("parses")
        .with_trace_state("vendor=abc");
    let mut headers = HeaderMap::new();
    context.inject(&mut headers);
    assert_eq!(
        headers.get("tracestate"),
        Some(&HeaderValue::String("vendor=abc".to_string()))
    );
    assert_eq!(TraceContext::extract(&headers), Some(context));

    let plain = TraceContext::parse_traceparent(TRACEPARENT).expect("parses");
    plain.inject(&mut headers);
    assert_eq!(headers.get("tracestate"), None);
}

#[test]
fn invalid_traceparents_are_rejected() {
    for value in [
        "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7",
        "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01-extra",
        "01-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01",
        "00-00000000000000000000000000000000-00f067aa0ba902b7-01",
        "00-4bf92f3577b34da6a3ce929d0e0e4736-0000000000000000-01",
        "00-4bf92f3577b34da6a3ce929d0e0e473-00f067aa0ba902b7-01",
        "00-zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz-00f067aa0ba902b7-01",
    ] {
        assert!(
            TraceContext::parse_traceparent(value).is_err(),
            "accepted {value}"
        );
    }

    assert_eq!(TraceContext::extract(&HeaderMap::new()), None);

    let mut invalid = HeaderMap::new();
    invalid.insert("traceparent", "not-a-traceparent");
    assert_eq!(TraceContext::extract(&invalid), None);
}

#[test]
fn transition_spans_carry_extracted_trace_context() {
    let capture = Capture::default();
    let subscriber = CaptureSubscriber {
        capture: capture.clone(),
        next_id: AtomicU64::new(1),
    };
    let _guard = tracing::subscriber::set_default(subscriber);

    let mut machine = StateMachine::new(model(), ());
    machine.add_listener(Telemetry::new());
    machine
        .send(EventEnvelope::new(Ev::Go).with_header("traceparent", TRACEPARENT))
        .expect("send succeeds");

    let fields = capture.fields();
    assert!(fields.contains(&(
        "trace_id".to_string(),
        "4bf92f3577b34da6a3ce929d0e0e4736".to_string()
    )));
    assert!(fields.contains(&("parent_span_id".to_string(), "00f067aa0ba902b7".to_string())));
    assert!(fields.contains(&("sampled".to_string(), "true".to_string())));
}

#[test]
fn transition_spans_without_trace_headers_have_no_trace_fields() {
    let capture = Capture::default();
    let subscriber = CaptureSubscriber {
        capture: capture.clone(),
        next_id: AtomicU64::new(1),
    };
    let _guard = tracing::subscriber::set_default(subscriber);

    let mut machine = StateMachine::new(model(), ());
    machine.add_listener(Telemetry::new());
    machine.send(Ev::Go).expect("send succeeds");

    let fields = capture.fields();
    assert!(
        fields.iter().any(|(name, _)| name == "from"),
        "transition span was not captured"
    );
    assert!(!fields.iter().any(|(name, _)| name == "trace_id"));
}
