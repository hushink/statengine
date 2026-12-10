use statengine_core::{ActionError, CompiledModel, Event, EventOutcome, StateMachine};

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

#[derive(Default, Debug)]
struct Ctx {
    events: Vec<&'static str>,
}

fn entry_failure_model() -> CompiledModel<Ctx, State, Ev> {
    CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |s| {
            s.on(Key::Go).to(State::B);
        })
        .state(State::B, |s| {
            s.entry(|_, _| Err(ActionError::new("entry failed")));
            s.on_error(|ctx, _| {
                ctx.events.push("state:B");
                Ok(())
            });
        })
        .build()
        .expect("entry failure model is valid")
}

fn exit_failure_model() -> CompiledModel<Ctx, State, Ev> {
    CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |s| {
            s.exit(|_, _| Err(ActionError::new("exit failed")));
            s.on_error(|ctx, _| {
                ctx.events.push("state:A");
                Ok(())
            });
            s.on(Key::Go).to(State::B);
        })
        .state(State::B, |_| {})
        .build()
        .expect("exit failure model is valid")
}

fn ordered_model() -> CompiledModel<Ctx, State, Ev> {
    CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |s| {
            s.on(Key::Go).to(State::B).on_error(|ctx, _| {
                ctx.events.push("transition");
                Ok(())
            });
        })
        .state(State::B, |s| {
            s.entry(|_, _| Err(ActionError::new("entry failed")));
            s.on_error(|ctx, _| {
                ctx.events.push("state");
                Ok(())
            });
        })
        .build()
        .expect("ordered model is valid")
}

#[test]
fn state_entry_error_handler_runs() {
    let mut machine = StateMachine::new(entry_failure_model(), Ctx::default());

    let report = machine.send(Ev::Go).expect("send returns a report");

    assert!(matches!(
        report.outcome(),
        Some(EventOutcome::Failed { .. })
    ));
    assert_eq!(machine.ctx().events, vec!["state:B"]);
    assert_eq!(machine.current_state(), Some(&State::A));
}

#[test]
fn state_exit_error_handler_runs() {
    let mut machine = StateMachine::new(exit_failure_model(), Ctx::default());

    let report = machine.send(Ev::Go).expect("send returns a report");

    assert!(matches!(
        report.outcome(),
        Some(EventOutcome::Failed { .. })
    ));
    assert_eq!(machine.ctx().events, vec!["state:A"]);
    assert_eq!(machine.current_state(), Some(&State::A));
}

#[test]
fn state_error_handler_runs_before_transition_handler() {
    let mut machine = StateMachine::new(ordered_model(), Ctx::default());

    let report = machine.send(Ev::Go).expect("send returns a report");

    assert!(matches!(
        report.outcome(),
        Some(EventOutcome::Failed { .. })
    ));
    assert_eq!(machine.ctx().events, vec!["state", "transition"]);
}
