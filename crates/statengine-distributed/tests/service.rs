use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use statengine_core::{
    Clock, CompiledModel, Event, EventEnvelope, HeaderValue, MachineFactory, MachineId,
};
use statengine_distributed::{DistributedError, DistributedService, InMemoryEnsemble, MemberId};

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

fn factory() -> MachineFactory<Ctx, State, Ev> {
    MachineFactory::from_shared(Arc::new(model()))
}

type Ensemble = InMemoryEnsemble<Ctx, State, Ev>;
type Service = DistributedService<Ctx, State, Ev, Ensemble>;

fn make_ensemble(clock: &ManualClock, member: &str) -> Ensemble {
    InMemoryEnsemble::with_clock(MemberId::new(member), clock.clone())
}

fn make_service(ensemble: Ensemble) -> Service {
    DistributedService::new(factory(), ensemble, Duration::from_secs(10))
}

#[test]
fn only_the_lease_holder_can_acquire() {
    let clock = ManualClock::new();
    let ensemble = make_ensemble(&clock, "a");
    let follower_ensemble = ensemble.join(MemberId::new("b"));
    let mut leader = make_service(ensemble);
    let mut follower = make_service(follower_ensemble);
    let id = MachineId::new("m-1");

    let lease = leader.acquire(id.clone(), Ctx).expect("leader acquires");
    assert_eq!(
        lease.with_machine(|machine| machine.current_state().cloned()),
        Some(State::A)
    );

    assert!(matches!(
        follower.acquire(id.clone(), Ctx),
        Err(DistributedError::LeaseDenied(denied)) if denied == id
    ));
    assert!(matches!(
        follower.send(&id, Ev::Go),
        Err(DistributedError::NotHeld(not_held)) if not_held == id
    ));
    assert_eq!(
        follower.leader(&id).expect("leader query"),
        Some(MemberId::new("a"))
    );
}

#[test]
fn snapshots_are_shared_after_release() {
    let clock = ManualClock::new();
    let ensemble = make_ensemble(&clock, "a");
    let follower_ensemble = ensemble.join(MemberId::new("b"));
    let mut leader = make_service(ensemble);
    let mut follower = make_service(follower_ensemble);
    let id = MachineId::new("m-2");

    let lease = leader.acquire(id.clone(), Ctx).expect("leader acquires");
    lease.send(Ev::Go).expect("send succeeds");
    assert_eq!(
        lease.with_machine(|machine| machine.current_state().cloned()),
        Some(State::B)
    );
    drop(lease);
    leader.release(&id, true).expect("release succeeds");

    let lease = follower
        .acquire(id.clone(), Ctx)
        .expect("follower acquires after release");
    assert_eq!(
        lease.with_machine(|machine| machine.current_state().cloned()),
        Some(State::B)
    );
    assert!(matches!(
        leader.send(&id, Ev::Go),
        Err(DistributedError::NotHeld(not_held)) if not_held == id
    ));
}

#[test]
fn renew_refreshes_lease_and_expiry_hands_over() {
    let clock = ManualClock::new();
    let ensemble = make_ensemble(&clock, "a");
    let follower_ensemble = ensemble.join(MemberId::new("b"));
    let mut leader = make_service(ensemble);
    let mut follower = make_service(follower_ensemble);
    let id = MachineId::new("m-3");

    leader.acquire(id.clone(), Ctx).expect("leader acquires");

    clock.advance(Duration::from_secs(6));
    assert!(leader.renew(&id).expect("renew succeeds"));

    clock.advance(Duration::from_secs(6));
    assert!(matches!(
        follower.acquire(id.clone(), Ctx),
        Err(DistributedError::LeaseDenied(_))
    ));

    clock.advance(Duration::from_secs(5));
    assert!(!leader.renew(&id).expect("expired lease reports false"));
    assert!(matches!(
        leader.send(&id, Ev::Go),
        Err(DistributedError::NotHeld(_))
    ));
    assert!(follower.acquire(id.clone(), Ctx).is_ok());
}

#[test]
fn broadcasts_are_visible_to_other_members() {
    let clock = ManualClock::new();
    let ensemble = make_ensemble(&clock, "a");
    let follower_ensemble = ensemble.join(MemberId::new("b"));
    let mut leader = make_service(ensemble);
    let mut follower = make_service(follower_ensemble);
    let id = MachineId::new("m-4");

    leader.acquire(id.clone(), Ctx).expect("leader acquires");
    leader
        .broadcast(
            &id,
            EventEnvelope::new(Ev::Go).with_header("tenant", "acme"),
        )
        .expect("broadcast succeeds");

    let events = follower.receive(&id).expect("receive succeeds");
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].payload(), &Ev::Go);
    assert_eq!(
        events[0].headers().get("tenant"),
        Some(&HeaderValue::String("acme".to_string()))
    );
    assert!(follower.receive(&id).expect("receive again").is_empty());
}
