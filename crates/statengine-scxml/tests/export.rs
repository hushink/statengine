use std::time::Duration;

use statengine_core::{CompiledModel, Event, HistoryKind};
use statengine_scxml::{to_dot, to_mermaid, to_scxml};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum State {
    A,
    B,
    Idle,
    Running,
    End,
    Choice,
    Hist,
    InnerA,
    InnerB,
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
    Stop,
    Pick,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Key {
    Go,
    Next,
    Stop,
    Pick,
}

impl Event for Ev {
    type Key = Key;

    fn key(&self) -> Key {
        match self {
            Ev::Go => Key::Go,
            Ev::Next => Key::Next,
            Ev::Stop => Key::Stop,
            Ev::Pick => Key::Pick,
        }
    }
}

type Model = CompiledModel<(), State, Ev>;

fn state_name(state: &State) -> String {
    format!("{state:?}")
}

fn event_name(key: &Key) -> String {
    format!("{key:?}")
}

fn tiny_model() -> Model {
    CompiledModel::<(), State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |s| {
            s.on(Key::Go).to(State::B);
        })
        .state(State::B, |_| {})
        .build()
        .expect("tiny model is valid")
}

fn timer_model() -> Model {
    CompiledModel::<(), State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |s| {
            s.after(Duration::from_secs(5)).to(State::B);
        })
        .state(State::B, |_| {})
        .build()
        .expect("timer model is valid")
}

fn structured_model() -> Model {
    CompiledModel::<(), State, Ev>::builder()
        .initial(State::Idle)
        .state(State::Idle, |s| {
            s.on(Key::Go).to(State::Running);
            s.on(Key::Pick).to(State::Choice);
            s.on(Key::Stop).to(State::End);
        })
        .composite(State::Running, |c| {
            c.region("r", |r| {
                r.initial(State::InnerA);
                r.history(State::Hist, HistoryKind::Shallow, State::InnerA);
                r.state(State::InnerA, |s| {
                    s.on(Key::Next).to(State::InnerB);
                });
                r.state(State::InnerB, |_| {});
            });
        })
        .choice(State::Choice, |c| {
            c.branch(|_, _| true, State::End);
            c.else_(State::End);
        })
        .terminate(State::End)
        .build()
        .expect("structured model is valid")
}

fn parallel_model() -> Model {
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

#[test]
fn scxml_nests_composite_children() {
    let output = to_scxml(&structured_model(), state_name, event_name);

    assert!(output.contains("<state id=\"Running\" initial=\"InnerA\">"));
    assert!(output.contains(
        "    <state id=\"InnerA\">\n      <transition event=\"Next\" target=\"InnerB\"/>"
    ));

    let running = output.find("<state id=\"Running\"").expect("running");
    let inner = output.find("<state id=\"InnerA\"").expect("inner");
    let history = output.find("<history id=\"Hist\"").expect("history");
    assert!(running < inner && inner < history);
}

#[test]
fn scxml_exports_parallel_regions() {
    let output = to_scxml(&parallel_model(), state_name, event_name);

    assert!(output.contains("<parallel id=\"P\">"));
    assert!(output.contains("<state id=\"P__r1\" initial=\"R1A\">"));
    assert!(output.contains("<state id=\"P__r2\" initial=\"R2A\">"));
    assert!(output.contains("<state id=\"R1A\">"));
}

#[test]
fn mermaid_exports_initial_and_transitions() {
    let output = to_mermaid(&tiny_model(), state_name, event_name);

    assert_eq!(output, "stateDiagram-v2\n  [*] --> A\n  A --> B : Go\n");
}

#[test]
fn mermaid_exports_composites_regions_and_pseudostates() {
    let output = to_mermaid(&structured_model(), state_name, event_name);

    assert!(output.contains("state Running {"));
    assert!(output.contains("state r {"));
    assert!(output.contains("state Choice <<choice>>"));
    assert!(output.contains("Idle --> [*] : Stop"));
    assert!(output.contains("InnerA --> InnerB : Next"));
}

#[test]
fn mermaid_labels_timer_transitions() {
    let output = to_mermaid(&timer_model(), state_name, event_name);

    assert!(output.contains("A --> B : after 5s"));
}

#[test]
fn dot_exports_edges_and_pseudo_shapes() {
    let output = to_dot(&structured_model(), state_name, event_name);

    assert!(output.contains("digraph statemachine {"));
    assert!(output.contains("\"Idle\" -> \"Running\" [label=\"Go\"]"));
    assert!(output.contains("\"Choice\" [shape=diamond]"));
    assert!(output.contains("\"End\" [shape=doublecircle]"));
}

#[test]
fn scxml_exports_states_and_transitions() {
    let output = to_scxml(&tiny_model(), state_name, event_name);

    assert!(output.starts_with("<?xml version=\"1.0\" encoding=\"UTF-8\"?>"));
    assert!(output.contains("initial=\"A\""));
    assert!(output.contains("<state id=\"A\">"));
    assert!(output.contains("<transition event=\"Go\" target=\"B\"/>"));
    assert!(output.contains("</scxml>"));
}

#[test]
fn scxml_exports_final_history_and_choice_placeholders() {
    let output = to_scxml(&structured_model(), state_name, event_name);

    assert!(output.contains("<final id=\"End\"/>"));
    assert!(output.contains("<history id=\"Hist\" type=\"shallow\">"));
    assert!(output.contains("<transition target=\"InnerA\"/>"));
    assert!(output.contains("<state id=\"Choice\">"));
}

#[test]
fn scxml_labels_timer_transitions() {
    let output = to_scxml(&timer_model(), state_name, event_name);

    assert!(output.contains("event=\"__after_5000ms\""));
}
