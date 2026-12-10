#![cfg(not(miri))]
#![allow(unexpected_cfgs)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::hint::black_box;

use statengine_core::{CompiledModel, Event, StateMachine};

struct CountingAllocator;

thread_local! {
    static ARMED: Cell<bool> = const { Cell::new(false) };
    static ALLOCATIONS: Cell<usize> = const { Cell::new(0) };
}

unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if ARMED.with(Cell::get) {
            ALLOCATIONS.with(|count| count.set(count.get() + 1));
        }
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        if ARMED.with(Cell::get) {
            ALLOCATIONS.with(|count| count.set(count.get() + 1));
        }
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        if ARMED.with(Cell::get) {
            ALLOCATIONS.with(|count| count.set(count.get() + 1));
        }
        unsafe { System.realloc(pointer, layout, size) }
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        unsafe { System.dealloc(pointer, layout) }
    }
}

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum State {
    A,
    B,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Ev {
    Go,
    Back,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Key {
    Go,
    Back,
}

impl Event for Ev {
    type Key = Key;

    fn key(&self) -> Key {
        match self {
            Self::Go => Key::Go,
            Self::Back => Key::Back,
        }
    }
}

fn model() -> CompiledModel<(), State, Ev> {
    CompiledModel::<(), State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |state| {
            state.on(Key::Go).to(State::B);
        })
        .state(State::B, |state| {
            state.on(Key::Back).to(State::A);
        })
        .build()
        .expect("model is valid")
}

#[test]
fn flat_external_transition_is_allocation_free() {
    let mut machine = StateMachine::new(model(), ());

    for _ in 0..8 {
        machine.send(Ev::Go).expect("warm-up go");
        machine.send(Ev::Back).expect("warm-up back");
    }

    ARMED.with(|armed| armed.set(true));
    ALLOCATIONS.with(|count| count.set(0));
    let report = machine.send(Ev::Go).expect("measured go");
    ARMED.with(|armed| armed.set(false));
    let allocations = ALLOCATIONS.with(Cell::get);
    black_box(report);

    assert_eq!(
        allocations, 0,
        "flat external transition allocated {allocations} times"
    );
}
