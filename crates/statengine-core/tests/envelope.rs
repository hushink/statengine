use statengine_core::{
    CompiledModel, DeniedReason, Event, EventEnvelope, EventOutcome, HeaderValue, StateMachine,
};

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
struct Ctx {
    seen: Option<String>,
}

fn model() -> CompiledModel<Ctx, State, Ev> {
    CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |s| {
            s.on(Key::Go).to(State::B).action(|cx, ctx| {
                if let Some(HeaderValue::String(tenant)) =
                    ctx.meta.headers.and_then(|headers| headers.get("tenant"))
                {
                    cx.seen = Some(tenant.clone());
                }
                Ok(())
            });
        })
        .state(State::B, |_| {})
        .build()
        .expect("model is valid")
}

fn guarded_model() -> CompiledModel<Ctx, State, Ev> {
    CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |s| {
            s.on(Key::Go).to(State::B).guard(|_, ctx| {
                ctx.meta
                    .headers
                    .and_then(|headers| headers.get("tenant"))
                    .is_some()
            });
        })
        .state(State::B, |_| {})
        .build()
        .expect("guarded model is valid")
}

#[test]
fn envelope_carries_headers_and_metadata() {
    let envelope = EventEnvelope::new(Ev::Go)
        .with_header("tenant", "acme")
        .with_header("attempt", 3_i64)
        .with_correlation_id("corr-1")
        .with_timestamp_millis(42);

    assert_eq!(
        envelope.headers().get("tenant"),
        Some(&HeaderValue::String("acme".to_string()))
    );
    assert_eq!(
        envelope.headers().get("attempt"),
        Some(&HeaderValue::I64(3))
    );
    assert_eq!(envelope.correlation_id(), Some("corr-1"));
    assert_eq!(envelope.timestamp_millis(), Some(42));
}

#[test]
fn actions_receive_event_headers() {
    let mut machine = StateMachine::new(model(), Ctx::default());

    machine
        .send(EventEnvelope::new(Ev::Go).with_header("tenant", "acme"))
        .expect("send succeeds");

    assert_eq!(machine.current_state(), Some(&State::B));
    assert_eq!(machine.ctx().seen.as_deref(), Some("acme"));
}

#[test]
fn guards_receive_event_headers() {
    let mut machine = StateMachine::new(guarded_model(), Ctx::default());

    let report = machine
        .send(EventEnvelope::new(Ev::Go).with_header("tenant", "acme"))
        .expect("send succeeds");
    assert!(matches!(
        report.outcome(),
        Some(EventOutcome::Accepted { .. })
    ));

    let mut machine = StateMachine::new(guarded_model(), Ctx::default());
    let report = machine.send(Ev::Go).expect("send succeeds");
    assert!(matches!(
        report.outcome(),
        Some(EventOutcome::Denied {
            reason: DeniedReason::GuardsRejected
        })
    ));
    assert_eq!(machine.current_state(), Some(&State::A));
}
