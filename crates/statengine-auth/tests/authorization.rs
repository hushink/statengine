use statengine_auth::{AllowAll, AuthorizerBuilder};
use statengine_core::{CompiledModel, DeniedReason, Event, EventOutcome, StateMachine};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum State {
    A,
    B,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Ev {
    Go,
    Blocked,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Key {
    Go,
    Blocked,
}

impl Event for Ev {
    type Key = Key;

    fn key(&self) -> Key {
        match self {
            Ev::Go => Key::Go,
            Ev::Blocked => Key::Blocked,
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
        .state(State::A, |s| {
            s.on(Key::Go).to(State::B).action(|cx, _| {
                cx.actions += 1;
                Ok(())
            });
            s.on(Key::Blocked).to(State::B).action(|cx, _| {
                cx.actions += 1;
                Ok(())
            });
        })
        .state(State::B, |_| {})
        .build()
        .expect("model is valid")
}

#[test]
fn allow_all_authorizer_accepts_events() {
    let mut machine = StateMachine::new(model(), Ctx::default()).with_authorizer(AllowAll);

    let report = machine.send(Ev::Blocked).expect("send succeeds");

    assert!(matches!(
        report.outcome(),
        Some(EventOutcome::Accepted { .. })
    ));
    assert_eq!(machine.current_state(), Some(&State::B));
    assert_eq!(machine.ctx().actions, 1);
}

#[test]
fn event_authorizer_denies_with_authorization_denied() {
    let authorizer = AuthorizerBuilder::<Ctx, State, Ev>::new()
        .event(|_, event| event.key() != Key::Blocked)
        .build();
    let mut machine = StateMachine::new(model(), Ctx::default()).with_authorizer(authorizer);

    let report = machine.send(Ev::Blocked).expect("send succeeds");

    assert!(matches!(
        report.outcome(),
        Some(EventOutcome::Denied {
            reason: DeniedReason::AuthorizationDenied
        })
    ));
    assert_eq!(machine.current_state(), Some(&State::A));
    assert_eq!(machine.ctx().actions, 0);

    let report = machine.send(Ev::Go).expect("send succeeds");

    assert!(matches!(
        report.outcome(),
        Some(EventOutcome::Accepted { .. })
    ));
    assert_eq!(machine.ctx().actions, 1);
}

#[test]
fn transition_authorizer_denies_selected_transition() {
    let authorizer = AuthorizerBuilder::<Ctx, State, Ev>::new()
        .transition(|_, meta| meta.to != Some(&State::B))
        .build();
    let mut machine = StateMachine::new(model(), Ctx::default()).with_authorizer(authorizer);

    let report = machine.send(Ev::Go).expect("send succeeds");

    assert!(matches!(
        report.outcome(),
        Some(EventOutcome::Denied {
            reason: DeniedReason::AuthorizationDenied
        })
    ));
    assert_eq!(machine.current_state(), Some(&State::A));
    assert_eq!(machine.ctx().actions, 0);
}

#[test]
fn transition_authorizer_that_allows_keeps_actions_running() {
    let authorizer = AuthorizerBuilder::<Ctx, State, Ev>::new()
        .transition(|_, meta| meta.to == Some(&State::B))
        .build();
    let mut machine = StateMachine::new(model(), Ctx::default()).with_authorizer(authorizer);

    let report = machine.send(Ev::Go).expect("send succeeds");

    assert!(matches!(
        report.outcome(),
        Some(EventOutcome::Accepted { .. })
    ));
    assert_eq!(machine.current_state(), Some(&State::B));
    assert_eq!(machine.ctx().actions, 1);
}
