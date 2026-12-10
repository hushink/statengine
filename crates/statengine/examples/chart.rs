use statengine::{CompiledModel, StateMachine};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum State {
    Idle,
    Running,
}

#[derive(Clone, Debug, PartialEq, Eq, statengine::Event)]
enum Ev {
    Start,
    Stop,
}

#[derive(Clone, Debug, Default)]
struct Ctx;

fn model() -> CompiledModel<Ctx, State, Ev> {
    statengine::statemachine! {
        context: Ctx,
        state: State,
        event: Ev,
        initial: State::Idle,
        states: {
            State::Idle => {
                on EvKey::Start => State::Running,
            },
            State::Running => {
                on EvKey::Stop => State::Idle,
            },
        },
    }
}

fn main() {
    let mut machine = StateMachine::new(model(), Ctx);
    machine.send(Ev::Start).expect("send succeeds");
    println!("{:?}", machine.current_state().expect("state"));
    machine.send(Ev::Stop).expect("send succeeds");
    assert_eq!(machine.current_state(), Some(&State::Idle));
}
