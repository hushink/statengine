use statengine_core::Event;
use statengine_macros::statemachine;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum State {
    A,
}

#[derive(Clone, Debug)]
struct Ev;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Key;

impl Event for Ev {
    type Key = Key;

    fn key(&self) -> Key {
        Key
    }
}

fn main() {
    let _model = statemachine! {
        context: (),
        state: State,
        event: Ev,
        initial: State::A,
        states: {
            State::A => {
                entry: |_, _| Ok(()),
                entry: |_, _| Ok(()),
            },
        },
    };
}
