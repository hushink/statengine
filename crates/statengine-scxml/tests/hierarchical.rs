use statengine_core::{CompiledModel, Event, HistoryKind, StateMachine};
use statengine_scxml::{ScxmlError, from_scxml, to_scxml};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum State {
    Idle,
    Running,
    InnerA,
    InnerB,
    Hist,
    P,
    R1A,
    R1B,
    R2A,
}

#[allow(dead_code)]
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

fn parse_state(id: &str) -> State {
    match id {
        "Idle" => State::Idle,
        "Running" => State::Running,
        "InnerA" => State::InnerA,
        "InnerB" => State::InnerB,
        "Hist" => State::Hist,
        "P" => State::P,
        "R1A" => State::R1A,
        "R1B" => State::R1B,
        "R2A" => State::R2A,
        other => panic!("unknown state {other}"),
    }
}

fn parse_key(event: &str) -> Key {
    match event {
        "Go" => Key::Go,
        "Next" => Key::Next,
        other => panic!("unknown event {other}"),
    }
}

fn nested_model() -> CompiledModel<(), State, Ev> {
    CompiledModel::<(), State, Ev>::builder()
        .initial(State::Idle)
        .state(State::Idle, |s| {
            s.on(Key::Go).to(State::Running);
        })
        .composite(State::Running, |c| {
            c.region("main", |r| {
                r.initial(State::InnerA);
                r.history(State::Hist, HistoryKind::Shallow, State::InnerA);
                r.state(State::InnerA, |s| {
                    s.on(Key::Next).to(State::InnerB);
                });
                r.state(State::InnerB, |_| {});
            });
        })
        .build()
        .expect("nested model is valid")
}

fn parallel_model() -> CompiledModel<(), State, Ev> {
    CompiledModel::<(), State, Ev>::builder()
        .initial(State::P)
        .composite(State::P, |c| {
            c.region("r1", |r| {
                r.initial(State::R1A);
                r.state(State::R1A, |s| {
                    s.on(Key::Go).to(State::R1B);
                });
                r.state(State::R1B, |_| {});
            });
            c.region("r2", |r| {
                r.initial(State::R2A);
                r.state(State::R2A, |_| {});
            });
        })
        .build()
        .expect("parallel model is valid")
}

fn export(model: &CompiledModel<(), State, Ev>) -> String {
    to_scxml(
        model,
        |state| format!("{state:?}"),
        |key| format!("{key:?}"),
    )
}

fn import(xml: &str) -> Result<CompiledModel<(), State, Ev>, ScxmlError> {
    from_scxml(xml, parse_state, parse_key)
}

#[test]
fn round_trips_single_region_composites() {
    let original = nested_model();
    let xml = export(&original);

    let imported = import(&xml).expect("import succeeds");
    assert_eq!(export(&imported), xml);

    let mut machine = StateMachine::new(imported, ());
    machine.send(Ev::Go).expect("go succeeds");
    assert_eq!(machine.current_state(), Some(&State::Running));
    assert!(machine.is_active(&State::InnerA));

    machine.send(Ev::Next).expect("next succeeds");
    assert!(machine.is_active(&State::InnerB));
}

#[test]
fn round_trips_parallel_regions() {
    let original = parallel_model();
    let xml = export(&original);

    let imported = import(&xml).expect("import succeeds");
    assert_eq!(export(&imported), xml);

    let mut machine = StateMachine::new(imported, ());
    assert_eq!(machine.current_state(), Some(&State::P));
    assert!(machine.is_active(&State::R1A));
    assert!(machine.is_active(&State::R2A));

    machine.send(Ev::Go).expect("go succeeds");
    assert!(machine.is_active(&State::R1B));
    assert!(machine.is_active(&State::R2A));
}

#[test]
fn parallel_children_without_the_export_prefix_stay_region_roots() {
    let xml = r#"
        <scxml initial="P">
          <parallel id="P">
            <state id="R1A" initial="R1B"><state id="R1B"/></state>
            <state id="R2A"/>
          </parallel>
        </scxml>
    "#;

    let model = import(xml).expect("import succeeds");
    let machine = StateMachine::new(model, ());

    assert!(machine.is_active(&State::R1A));
    assert!(machine.is_active(&State::R1B));
    assert!(machine.is_active(&State::R2A));
}
