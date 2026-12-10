//! Hot-path benchmarks for the flat single-region engine.
//!
//! The target is a sub-microsecond external transition with no event headers,
//! deferred events, or timers.

use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};
use statengine_core::{CompiledModel, Event, StateMachine};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum State {
    A,
    B,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ev {
    Go,
    Back,
    Tick,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Key {
    Go,
    Back,
    Tick,
}

impl Event for Ev {
    type Key = Key;

    fn key(&self) -> Key {
        match self {
            Self::Go => Key::Go,
            Self::Back => Key::Back,
            Self::Tick => Key::Tick,
        }
    }
}

fn model() -> CompiledModel<(), State, Ev> {
    CompiledModel::<(), State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |state| {
            state.on(Key::Go).to(State::B);
            state.on(Key::Tick).internal();
        })
        .state(State::B, |state| {
            state.on(Key::Back).to(State::A);
        })
        .build()
        .expect("model is valid")
}

fn flat_external_transition(c: &mut Criterion) {
    let mut machine = StateMachine::new(model(), ());
    let mut forward = true;

    c.bench_function("flat_external_transition", |bencher| {
        bencher.iter(|| {
            let event = if forward { Ev::Go } else { Ev::Back };
            forward = !forward;
            black_box(machine.send(event).expect("send succeeds"));
        });
    });
}

fn flat_internal_transition(c: &mut Criterion) {
    let mut machine = StateMachine::new(model(), ());

    c.bench_function("flat_internal_transition", |bencher| {
        bencher.iter(|| {
            black_box(machine.send(Ev::Tick).expect("send succeeds"));
        });
    });
}

criterion_group!(benches, flat_external_transition, flat_internal_transition);
criterion_main!(benches);
