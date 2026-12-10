use statengine::{CompiledModel, Event, StateMachine};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum State {
    Idle,
    Running,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Ev {
    Start,
    Stop,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum EvKey {
    Start,
    Stop,
}

impl Event for Ev {
    type Key = EvKey;

    fn key(&self) -> EvKey {
        match self {
            Self::Start => EvKey::Start,
            Self::Stop => EvKey::Stop,
        }
    }
}

fn model() -> CompiledModel<(), State, Ev> {
    CompiledModel::<(), State, Ev>::builder()
        .initial(State::Idle)
        .state(State::Idle, |state| {
            state.on(EvKey::Start).to(State::Running);
        })
        .state(State::Running, |state| {
            state.on(EvKey::Stop).to(State::Idle);
        })
        .build()
        .expect("model is valid")
}

fn main() {
    let mut machine = StateMachine::new(model(), ());
    machine.send(Ev::Start).expect("send succeeds");
    println!("{:?}", machine.current_state().expect("state"));

    machine.send(Ev::Stop).expect("send succeeds");
    assert_eq!(machine.current_state(), Some(&State::Idle));
}
