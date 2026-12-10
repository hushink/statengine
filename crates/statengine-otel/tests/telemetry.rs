use statengine_core::{ActionError, CompiledModel, Event, StateMachine};
use statengine_otel::Telemetry;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum State {
    A,
    B,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Ev {
    Go,
    Noop,
    Ping,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Key {
    Go,
    Noop,
    Ping,
}

impl Event for Ev {
    type Key = Key;

    fn key(&self) -> Key {
        match self {
            Ev::Go => Key::Go,
            Ev::Noop => Key::Noop,
            Ev::Ping => Key::Ping,
        }
    }
}

#[derive(Clone, Debug, Default)]
struct Ctx;

fn model() -> CompiledModel<Ctx, State, Ev> {
    CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |s| {
            s.defer(Key::Ping);
            s.on(Key::Go).to(State::B);
        })
        .state(State::B, |_| {})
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

#[test]
fn telemetry_counts_accepted_transitions_and_states() {
    let telemetry = Telemetry::new();
    let mut machine = StateMachine::new(model(), Ctx).with_listener(telemetry.clone());

    machine.send(Ev::Go).expect("go succeeds");

    let health = telemetry.health();
    assert_eq!(health.events_received, 1);
    assert_eq!(health.events_accepted, 1);
    assert_eq!(health.events_denied, 0);
    assert_eq!(health.events_deferred, 0);
    assert_eq!(health.transitions_started, 1);
    assert_eq!(health.transitions_completed, 1);
    assert_eq!(health.state_entries, 1);
    assert_eq!(health.state_exits, 1);
}

#[test]
fn telemetry_counts_denied_and_deferred_events() {
    let telemetry = Telemetry::new();
    let mut machine = StateMachine::new(model(), Ctx).with_listener(telemetry.clone());

    machine.send(Ev::Ping).expect("ping is deferred");
    machine.send(Ev::Noop).expect("noop is denied");

    let health = telemetry.health();
    assert_eq!(health.events_received, 2);
    assert_eq!(health.events_deferred, 1);
    assert_eq!(health.events_denied, 1);
    assert_eq!(health.transitions_started, 0);
}

#[test]
fn telemetry_records_action_failures() {
    let telemetry = Telemetry::new();
    let mut machine = StateMachine::new(failing_model(), Ctx).with_listener(telemetry.clone());

    machine.send(Ev::Go).expect("send itself succeeds");

    let health = telemetry.health();
    assert_eq!(health.transitions_started, 1);
    assert_eq!(health.transitions_completed, 0);
    assert_eq!(health.action_failures, 1);
    assert!(
        health
            .last_error
            .as_deref()
            .is_some_and(|message| message.contains("boom"))
    );
}

#[test]
fn telemetry_counts_lifecycle_changes() {
    let telemetry = Telemetry::new();
    let mut machine = StateMachine::uninitialized(model(), Ctx).with_listener(telemetry.clone());

    machine.start().expect("start succeeds");
    machine.stop();
    machine.reset();

    let health = telemetry.health();
    assert_eq!(health.machines_started, 1);
    assert_eq!(health.machines_stopped, 1);
    assert_eq!(health.machines_reset, 1);
}
