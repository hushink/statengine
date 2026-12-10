use std::time::Duration;

use statengine_core::{
    CompiledModel, Event, HistoryKind, LifecycleState, PseudoStateKind, StateMachine, TimerTrigger,
    TransitionKind,
};
use statengine_scxml::{ScxmlError, from_scxml, to_scxml};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum State {
    A,
    B,
    Idle,
    Running,
    InnerA,
    InnerB,
    P,
    R1,
    R2,
    Hist,
}

#[allow(dead_code)]
#[derive(Clone, Debug, PartialEq, Eq)]
enum Ev {
    Go,
    Next,
    Ping,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Key {
    Go,
    Next,
    Ping,
}

impl Event for Ev {
    type Key = Key;

    fn key(&self) -> Key {
        match self {
            Ev::Go => Key::Go,
            Ev::Next => Key::Next,
            Ev::Ping => Key::Ping,
        }
    }
}

fn state_id(id: &str) -> State {
    match id {
        "A" => State::A,
        "B" => State::B,
        "Idle" => State::Idle,
        "Running" => State::Running,
        "InnerA" => State::InnerA,
        "InnerB" => State::InnerB,
        "P" => State::P,
        "R1" => State::R1,
        "R2" => State::R2,
        "Hist" => State::Hist,
        other => panic!("unknown state {other}"),
    }
}

fn event_key(event: &str) -> Key {
    match event {
        "Go" => Key::Go,
        "Next" => Key::Next,
        "Ping" => Key::Ping,
        other => panic!("unknown event {other}"),
    }
}

fn import(xml: &str) -> Result<CompiledModel<(), State, Ev>, ScxmlError> {
    from_scxml(xml, state_id, event_key)
}

#[test]
fn imports_flat_states_and_transitions() {
    let xml = r#"
        <scxml xmlns="http://www.w3.org/2005/07/scxml" version="1.0" initial="A">
          <state id="A"><transition event="Go" target="B"/></state>
          <state id="B"/>
        </scxml>
    "#;

    let model = import(xml).expect("import succeeds");
    let mut machine = StateMachine::new(model, ());
    machine.send(Ev::Go).expect("go succeeds");

    assert_eq!(machine.current_state(), Some(&State::B));
}

#[test]
fn imports_initial_element() {
    let xml = r#"
        <scxml>
          <initial><transition target="A"/></initial>
          <state id="A"/>
        </scxml>
    "#;

    let model = import(xml).expect("import succeeds");
    let machine = StateMachine::new(model, ());

    assert_eq!(machine.current_state(), Some(&State::A));
}

#[test]
fn imports_composites_and_history() {
    let xml = r#"
        <scxml initial="Idle">
          <state id="Idle"><transition event="Go" target="Running"/></state>
          <state id="Running" initial="InnerA">
            <history id="Hist" type="shallow"><transition target="InnerA"/></history>
            <state id="InnerA"><transition event="Next" target="InnerB"/></state>
            <state id="InnerB"/>
          </state>
        </scxml>
    "#;

    let model = import(xml).expect("import succeeds");
    assert!(matches!(
        model.pseudo_state_kind(&state_id("Hist")),
        Some(PseudoStateKind::History {
            kind: HistoryKind::Shallow,
            default
        }) if default == State::InnerA
    ));

    let region = model
        .regions()
        .iter()
        .find(|region| region.parent() == Some(&State::Running))
        .expect("nested region exists")
        .key()
        .clone();

    let mut machine = StateMachine::new(model, ());
    machine.send(Ev::Go).expect("go succeeds");
    assert_eq!(
        machine.configuration().active_in(&region),
        Some(&State::InnerA)
    );

    machine.send(Ev::Next).expect("next succeeds");
    assert_eq!(
        machine.configuration().active_in(&region),
        Some(&State::InnerB)
    );
}

#[test]
fn imports_parallel_regions() {
    let xml = r#"
        <scxml initial="P">
          <parallel id="P">
            <state id="R1"/>
            <state id="R2"/>
          </parallel>
        </scxml>
    "#;

    let model = import(xml).expect("import succeeds");
    let machine = StateMachine::new(model, ());

    assert_eq!(machine.current_state(), Some(&State::P));
    assert!(machine.is_active(&State::R1));
    assert!(machine.is_active(&State::R2));
}

#[test]
fn imports_timer_transitions() {
    let xml = r#"
        <scxml initial="A">
          <state id="A"><transition event="__after_5000ms" target="B"/></state>
          <state id="B"/>
        </scxml>
    "#;

    let model = import(xml).expect("import succeeds");
    let transition = &model.transitions()[0];

    assert_eq!(
        transition.timer_trigger(),
        Some(TimerTrigger::After(Duration::from_secs(5)))
    );
    assert_eq!(transition.event_key(), None);
}

#[test]
fn imports_targetless_transitions_as_internal() {
    let xml = r#"
        <scxml initial="A">
          <state id="A"><transition event="Ping"/></state>
        </scxml>
    "#;

    let model = import(xml).expect("import succeeds");
    let transition = &model.transitions()[0];

    assert_eq!(transition.kind(), TransitionKind::Internal);
    assert_eq!(transition.target(), None);
}

#[test]
fn rejects_guards_and_actions() {
    let guard = r#"
        <scxml initial="A">
          <state id="A"><transition event="Go" target="B" cond="ok"/></state>
          <state id="B"/>
        </scxml>
    "#;
    assert!(matches!(import(guard), Err(ScxmlError::Unsupported(_))));

    let action = r#"
        <scxml initial="A">
          <state id="A"><onentry><assign location="x" expr="1"/></onentry></state>
        </scxml>
    "#;
    assert!(matches!(import(action), Err(ScxmlError::Unsupported(_))));
}

#[test]
fn exported_flat_scxml_can_be_imported_again() {
    let original = CompiledModel::<(), State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |s| {
            s.on(Key::Go).to(State::B);
        })
        .state(State::B, |_| {})
        .build()
        .expect("model is valid");

    let xml = to_scxml(
        &original,
        |state| format!("{state:?}"),
        |key| format!("{key:?}"),
    );
    let imported = import(&xml).expect("round trip import succeeds");
    let mut machine = StateMachine::new(imported, ());

    machine.send(Ev::Go).expect("go succeeds");

    assert_eq!(machine.current_state(), Some(&State::B));
    assert_eq!(machine.lifecycle(), LifecycleState::Running);
}
