use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use statengine_core::{
    Clock, CompiledModel, Event, EventEnvelope, HeaderValue, MachineId, StateMachine,
};
use statengine_distributed::{Ensemble, EnsembleError, InMemoryEnsemble, MemberId};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum State {
    A,
    B,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Ev {
    Go,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Key {
    Go,
}

impl Event for Ev {
    type Key = Key;

    fn key(&self) -> Key {
        Key::Go
    }
}

#[derive(Clone, Debug, Default)]
struct Ctx;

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
        .initial(State::A)
        .state(State::A, |s| {
            s.on(Key::Go).to(State::B);
        })
        .state(State::B, |_| {})
        .build()
        .expect("model is valid")
}

type TestEnsemble = InMemoryEnsemble<Ctx, State, Ev>;

#[test]
fn leases_are_exclusive_and_expire() {
    let clock = ManualClock::new();
    let mut a = TestEnsemble::with_clock(MemberId::new("a"), clock.clone());
    let mut b = a.join(MemberId::new("b"));
    let machine = MachineId::new("m-1");

    let lease = a
        .acquire(&machine, Duration::from_secs(10))
        .expect("acquire")
        .expect("granted");
    assert_eq!(lease.owner(), &MemberId::new("a"));
    assert_eq!(
        b.acquire(&machine, Duration::from_secs(10))
            .expect("acquire"),
        None
    );
    assert_eq!(
        a.leader(&machine).expect("leader"),
        Some(MemberId::new("a"))
    );

    clock.advance(Duration::from_secs(11));

    assert!(!a.renew(&lease).expect("renew"));
    let takeover = b
        .acquire(&machine, Duration::from_secs(10))
        .expect("acquire")
        .expect("granted after expiry");
    assert_eq!(takeover.owner(), &MemberId::new("b"));
    assert_eq!(
        b.leader(&machine).expect("leader"),
        Some(MemberId::new("b"))
    );
}

#[test]
fn release_allows_another_member_to_acquire() {
    let clock = ManualClock::new();
    let mut a = TestEnsemble::with_clock(MemberId::new("a"), clock.clone());
    let mut b = a.join(MemberId::new("b"));
    let machine = MachineId::new("m-2");

    let lease = a
        .acquire(&machine, Duration::from_secs(10))
        .expect("acquire")
        .expect("granted");
    a.release(lease).expect("release");

    assert!(
        b.acquire(&machine, Duration::from_secs(10))
            .expect("acquire")
            .is_some()
    );
}

#[test]
fn renew_extends_the_lease_window() {
    let clock = ManualClock::new();
    let mut a = TestEnsemble::with_clock(MemberId::new("a"), clock.clone());
    let mut b = a.join(MemberId::new("b"));
    let machine = MachineId::new("m-3");

    let lease = a
        .acquire(&machine, Duration::from_secs(10))
        .expect("acquire")
        .expect("granted");

    clock.advance(Duration::from_secs(5));
    assert!(a.renew(&lease).expect("renew"));

    clock.advance(Duration::from_secs(8));
    assert!(
        b.acquire(&machine, Duration::from_secs(10))
            .expect("acquire")
            .is_none()
    );
    assert_eq!(
        a.leader(&machine).expect("leader"),
        Some(MemberId::new("a"))
    );
}

#[test]
fn stale_release_does_not_drop_a_takeover_lease() {
    let clock = ManualClock::new();
    let mut a = TestEnsemble::with_clock(MemberId::new("a"), clock.clone());
    let mut b = a.join(MemberId::new("b"));
    let machine = MachineId::new("m-4");

    let old = a
        .acquire(&machine, Duration::from_secs(10))
        .expect("acquire")
        .expect("granted");
    clock.advance(Duration::from_secs(11));
    b.acquire(&machine, Duration::from_secs(10))
        .expect("acquire")
        .expect("granted");

    a.release(old).expect("release");

    assert_eq!(
        b.leader(&machine).expect("leader"),
        Some(MemberId::new("b"))
    );
}

#[test]
fn snapshots_are_shared_with_optimistic_revisions() {
    let clock = ManualClock::new();
    let mut a = TestEnsemble::with_clock(MemberId::new("a"), clock.clone());
    let mut b = a.join(MemberId::new("b"));
    let machine_id = MachineId::new("m-5");
    let machine = StateMachine::new(model(), Ctx);

    assert_eq!(
        a.save(&machine_id, 0, machine.snapshot(machine_id.clone()))
            .expect("save"),
        1
    );
    let loaded = b.load(&machine_id).expect("load").expect("snapshot exists");
    assert_eq!(loaded.revision(), 1);

    match b.save(&machine_id, 0, machine.snapshot(machine_id.clone())) {
        Err(EnsembleError::RevisionConflict { expected, actual }) => {
            assert_eq!(expected, 0);
            assert_eq!(actual, 1);
        }
        _ => panic!("expected revision conflict"),
    }
}

#[test]
fn broadcasts_are_delivered_to_every_member_once() {
    let clock = ManualClock::new();
    let mut a = TestEnsemble::with_clock(MemberId::new("a"), clock.clone());
    let mut b = a.join(MemberId::new("b"));
    let machine = MachineId::new("m-6");

    a.broadcast(
        &machine,
        EventEnvelope::new(Ev::Go).with_header("tenant", "acme"),
    )
    .expect("broadcast");

    let b_events = b.receive(&machine).expect("receive");
    assert_eq!(b_events.len(), 1);
    assert_eq!(b_events[0].payload(), &Ev::Go);
    assert_eq!(
        b_events[0].headers().get("tenant"),
        Some(&HeaderValue::String("acme".to_string()))
    );
    assert!(b.receive(&machine).expect("receive again").is_empty());

    let a_events = a.receive(&machine).expect("receive");
    assert_eq!(a_events.len(), 1);
}
