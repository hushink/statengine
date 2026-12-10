#![cfg(feature = "proptest")]

use std::time::Duration;

use statengine_core::{CompiledModel, Event};
use statengine_test::TestHarness;
use statengine_test::prop::{duration_ms, proptest};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum State {
    A,
    B,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Ev {}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Key {}

impl Event for Ev {
    type Key = Key;

    fn key(&self) -> Key {
        match *self {}
    }
}

#[derive(Clone, Debug, Default)]
struct Ctx;

fn timer_model() -> CompiledModel<Ctx, State, Ev> {
    CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |s| {
            s.after(Duration::from_millis(100)).to(State::B);
        })
        .state(State::B, |_| {})
        .build()
        .expect("timer model is valid")
}

proptest::proptest! {
    #[test]
    fn timer_fires_exactly_at_its_deadline(delta in duration_ms(0..200)) {
        let mut harness = TestHarness::new(timer_model(), Ctx);
        harness.advance(delta).expect("advance succeeds");

        if delta >= Duration::from_millis(100) {
            harness.assert_state(&State::B);
        } else {
            harness.assert_state(&State::A);
        }
    }
}
