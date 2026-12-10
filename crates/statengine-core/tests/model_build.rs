use statengine_core::{
    BuildError, CompiledModel, Event, IssueCode, IssueLocation, Severity, TransitionKind,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum State {
    A,
    B,
    C,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Ev {
    Go,
    Stop,
    Note,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum EvKey {
    Go,
    Stop,
    Note,
    Other,
}

impl Event for Ev {
    type Key = EvKey;

    fn key(&self) -> EvKey {
        match self {
            Ev::Go => EvKey::Go,
            Ev::Stop => EvKey::Stop,
            Ev::Note => EvKey::Note,
            Ev::Other => EvKey::Other,
        }
    }
}

fn issues_contain(err: &BuildError<State>, code: IssueCode) -> bool {
    err.issues().iter().any(|issue| issue.code == code)
}

#[test]
fn event_key_is_stable() {
    assert_eq!(Ev::Go.key(), EvKey::Go);
    assert_eq!(Ev::Stop.key(), EvKey::Stop);
    assert_eq!(Ev::Note.key(), EvKey::Note);
    assert_eq!(Ev::Other.key(), EvKey::Other);
}

#[test]
fn builds_flat_model_with_initial_external_and_internal_transitions() {
    let model = CompiledModel::<(), State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |s| {
            s.on(EvKey::Go).to(State::B);
            s.on(EvKey::Stop).internal();
        })
        .state(State::B, |s| {
            s.on(EvKey::Go).to(State::C);
        })
        .state(State::C, |_| {})
        .build()
        .expect("model should be valid");

    assert_eq!(model.initial_state(), &State::A);
    assert_eq!(model.state_count(), 3);
    assert!(model.contains_state(&State::B));
    assert_eq!(model.transition_count(), 3);

    let transitions = model.transitions();
    assert_eq!(transitions[0].source(), &State::A);
    assert_eq!(transitions[0].target(), Some(&State::B));
    assert_eq!(transitions[0].key(), &EvKey::Go);
    assert_eq!(transitions[0].kind(), TransitionKind::External);

    assert_eq!(transitions[1].source(), &State::A);
    assert_eq!(transitions[1].target(), None);
    assert_eq!(transitions[1].key(), &EvKey::Stop);
    assert_eq!(transitions[1].kind(), TransitionKind::Internal);

    assert_eq!(transitions[2].source(), &State::B);
    assert_eq!(transitions[2].target(), Some(&State::C));
}

#[test]
fn initial_and_state_configuration_can_share_the_same_state() {
    let model = CompiledModel::<(), State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |s| {
            s.on(EvKey::Go).to(State::B);
        })
        .state(State::B, |_| {})
        .build()
        .expect("initial registration must not count as a duplicate state");

    assert_eq!(model.state_count(), 2);
    assert_eq!(model.transition_count(), 1);
}

#[test]
fn rejects_model_without_initial_state() {
    let err = CompiledModel::<(), State, Ev>::builder()
        .state(State::A, |_| {})
        .build()
        .expect_err("a model without an initial state is invalid");

    assert!(issues_contain(&err, IssueCode::MissingInitial));
    assert_eq!(err.issues()[0].severity, Severity::Error);
}

#[test]
fn rejects_unknown_transition_target() {
    let err = CompiledModel::<(), State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |s| {
            s.on(EvKey::Go).to(State::C);
        })
        .build()
        .expect_err("transition target must be declared");

    assert!(issues_contain(&err, IssueCode::UnknownTransitionTarget));
    let issue = err
        .issues()
        .iter()
        .find(|issue| issue.code == IssueCode::UnknownTransitionTarget)
        .expect("issue exists");
    assert_eq!(
        issue.location,
        Some(IssueLocation::Transition {
            source: State::A,
            target: Some(State::C),
        })
    );
}

#[test]
fn rejects_unknown_multi_source_transition_source() {
    let err = CompiledModel::<(), State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |_| {})
        .states([State::A, State::B], |t| {
            t.on(EvKey::Stop).to(State::A);
        })
        .build()
        .expect_err("source B was never declared");

    assert!(issues_contain(&err, IssueCode::UnknownTransitionSource));
}

#[test]
fn rejects_state_configured_twice() {
    let err = CompiledModel::<(), State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |_| {})
        .state(State::A, |_| {})
        .build()
        .expect_err("state must be configured at most once");

    assert!(issues_contain(&err, IssueCode::DuplicateState));
}

#[test]
fn rejects_duplicate_initial_state() {
    let err = CompiledModel::<(), State, Ev>::builder()
        .initial(State::A)
        .initial(State::B)
        .state(State::A, |_| {})
        .state(State::B, |_| {})
        .build()
        .expect_err("initial state may only be set once");

    assert!(issues_contain(&err, IssueCode::DuplicateInitial));
}

#[test]
fn rejects_external_transition_without_target() {
    let err = CompiledModel::<(), State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |s| {
            s.on(EvKey::Go);
        })
        .build()
        .expect_err("an external transition needs a target or must be internal");

    assert!(issues_contain(
        &err,
        IssueCode::ExternalTransitionWithoutTarget
    ));
}

#[test]
fn reports_all_model_issues_in_one_build() {
    let err = CompiledModel::<(), State, Ev>::builder()
        .initial(State::A)
        .initial(State::B)
        .state(State::A, |s| {
            s.on(EvKey::Go).to(State::C);
        })
        .state(State::A, |_| {})
        .build()
        .expect_err("all structural problems must be reported");

    assert!(issues_contain(&err, IssueCode::DuplicateInitial));
    assert!(issues_contain(&err, IssueCode::DuplicateState));
    assert!(issues_contain(&err, IssueCode::UnknownTransitionTarget));
    assert!(err.issues().len() >= 3);
}

#[test]
fn expands_multi_source_transition_into_one_transition_per_source() {
    let model = CompiledModel::<(), State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |_| {})
        .state(State::B, |_| {})
        .state(State::C, |_| {})
        .states([State::A, State::B], |t| {
            t.on(EvKey::Stop).to(State::C);
        })
        .build()
        .expect("multi-source transition is valid");

    assert_eq!(model.transition_count(), 2);
    assert_eq!(model.transitions()[0].source(), &State::A);
    assert_eq!(model.transitions()[1].source(), &State::B);
    assert_eq!(model.transitions()[0].target(), Some(&State::C));
    assert_eq!(model.transitions()[1].target(), Some(&State::C));
}

#[test]
fn allows_state_without_outgoing_transitions() {
    let model = CompiledModel::<(), State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |_| {})
        .build()
        .expect("final state without outgoing transitions is valid");

    assert_eq!(model.state_count(), 1);
    assert_eq!(model.transition_count(), 0);
}
