use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use statengine::{
    Clock, CompiledModel, Event, InMemoryPersister, MachineId, PersistenceMode, StateMachine,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum State {
    Created,
    Paid,
    Shipped,
    Cancelled,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Ev {
    Pay { amount: u64 },
    Ship,
    Cancel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Key {
    Pay,
    Ship,
    Cancel,
}

impl Event for Ev {
    type Key = Key;

    fn key(&self) -> Key {
        match self {
            Self::Pay { .. } => Key::Pay,
            Self::Ship => Key::Ship,
            Self::Cancel => Key::Cancel,
        }
    }
}

#[derive(Clone, Debug, Default)]
struct Ctx {
    paid: u64,
}

#[derive(Clone)]
struct ManualClock {
    now: Arc<Mutex<Instant>>,
}

impl ManualClock {
    fn new() -> Self {
        Self {
            now: Arc::new(Mutex::new(Instant::now())),
        }
    }

    fn advance(&self, duration: Duration) {
        *self.now.lock().expect("clock mutex") += duration;
    }
}

impl Clock for ManualClock {
    fn now(&self) -> Instant {
        *self.now.lock().expect("clock mutex")
    }
}

fn model() -> CompiledModel<Ctx, State, Ev> {
    CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::Created)
        .state(State::Created, |state| {
            state
                .on(Key::Pay)
                .guard(|_, meta| matches!(meta.meta.event, Some(Ev::Pay { amount }) if *amount > 0))
                .action(|cx, meta| {
                    if let Some(Ev::Pay { amount }) = meta.meta.event {
                        cx.paid += amount;
                    }
                    Ok(())
                })
                .to(State::Paid);
            state.on(Key::Cancel).to(State::Cancelled);
        })
        .state(State::Paid, |state| {
            state.after(Duration::from_secs(30)).to(State::Shipped);
            state.on(Key::Ship).to(State::Shipped);
            state.on(Key::Cancel).to(State::Cancelled);
        })
        .state(State::Shipped, |_| {})
        .state(State::Cancelled, |_| {})
        .build()
        .expect("model is valid")
}

fn main() {
    let clock = ManualClock::new();
    let id = MachineId::new("order-1");
    let mut machine = StateMachine::new(model(), Ctx::default())
        .with_clock(clock.clone())
        .with_persistence(
            id,
            InMemoryPersister::<Ctx, State, Ev>::new(),
            PersistenceMode::CommitHook,
        );

    machine
        .send(Ev::Pay { amount: 100 })
        .expect("payment succeeds");
    assert_eq!(machine.current_state(), Some(&State::Paid));

    clock.advance(Duration::from_secs(30));
    machine.poll_timers().expect("timer fires");
    assert_eq!(machine.current_state(), Some(&State::Shipped));

    println!(
        "paid={} state={:?} revision={}",
        machine.ctx().paid,
        machine.current_state().expect("state"),
        machine.revision()
    );

    let mut cancelled = StateMachine::new(model(), Ctx::default());
    cancelled.send(Ev::Cancel).expect("cancel succeeds");
    assert_eq!(cancelled.current_state(), Some(&State::Cancelled));

    let mut shipped = StateMachine::new(model(), Ctx::default());
    shipped.send(Ev::Pay { amount: 50 }).expect("pay succeeds");
    shipped.send(Ev::Ship).expect("ship succeeds");
    assert_eq!(shipped.current_state(), Some(&State::Shipped));
}
