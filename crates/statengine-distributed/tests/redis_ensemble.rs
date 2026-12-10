#![cfg(feature = "redis")]

mod support;

use std::time::Duration;

use statengine_core::{CompiledModel, Event, EventEnvelope, HeaderValue, MachineId, StateMachine};
use statengine_distributed::{Ensemble, EnsembleError, MemberId, RedisEnsemble};

use support::FakeRedis;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
enum State {
    A,
    B,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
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

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
struct Ctx;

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

/// Uses `STATENGINE_REDIS_URL` when set (for a real Redis), otherwise starts
/// an in-process RESP double so the suite needs no external service.
fn endpoint() -> (String, Option<FakeRedis>) {
    match std::env::var("STATENGINE_REDIS_URL") {
        Ok(url) => (url, None),
        Err(_) => {
            let fake = FakeRedis::start();
            (fake.url.clone(), Some(fake))
        }
    }
}

fn member(name: &str, prefix: &str, url: &str) -> RedisEnsemble<Ctx, State, Ev> {
    RedisEnsemble::connect(MemberId::new(name), url, prefix).expect("connect to redis")
}

fn prefix(test: &str) -> String {
    format!("statengine-test:{}:{test}", std::process::id())
}

#[test]
fn redis_leases_are_exclusive_and_expire() {
    let (url, _server) = endpoint();
    let prefix = prefix("leases");
    let mut a = member("a", &prefix, &url);
    let mut b = member("b", &prefix, &url);
    let machine = MachineId::new("m-1");

    let lease = a
        .acquire(&machine, Duration::from_millis(150))
        .expect("acquire")
        .expect("granted");
    assert_eq!(lease.owner(), &MemberId::new("a"));
    assert!(
        b.acquire(&machine, Duration::from_millis(150))
            .expect("acquire")
            .is_none()
    );
    assert_eq!(
        a.leader(&machine).expect("leader"),
        Some(MemberId::new("a"))
    );

    std::thread::sleep(Duration::from_millis(400));

    assert!(
        b.acquire(&machine, Duration::from_millis(150))
            .expect("acquire after expiry")
            .is_some()
    );
}

#[test]
fn redis_snapshots_share_optimistic_revisions() {
    let (url, _server) = endpoint();
    let prefix = prefix("snapshots");
    let mut a = member("a", &prefix, &url);
    let mut b = member("b", &prefix, &url);
    let machine_id = MachineId::new("m-2");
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
        other => panic!("expected revision conflict, got {other:?}"),
    }
}

#[test]
fn redis_broadcasts_are_delivered_once() {
    let (url, _server) = endpoint();
    let prefix = prefix("broadcasts");
    let mut a = member("a", &prefix, &url);
    let mut b = member("b", &prefix, &url);
    let machine = MachineId::new("m-3");

    a.broadcast(
        &machine,
        EventEnvelope::new(Ev::Go).with_header("tenant", "acme"),
    )
    .expect("broadcast");

    let events = b.receive(&machine).expect("receive");
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].payload(), &Ev::Go);
    assert_eq!(
        events[0].headers().get("tenant"),
        Some(&HeaderValue::String("acme".to_string()))
    );
    assert!(b.receive(&machine).expect("receive again").is_empty());

    let a_events = a.receive(&machine).expect("sender receive");
    assert_eq!(a_events.len(), 1);
}

#[test]
fn redis_leases_renew_and_release() {
    let (url, _server) = endpoint();
    let prefix = prefix("renewals");
    let mut a = member("a", &prefix, &url);
    let mut b = member("b", &prefix, &url);
    let machine = MachineId::new("m-4");

    let lease = a
        .acquire(&machine, Duration::from_secs(30))
        .expect("acquire")
        .expect("granted");
    assert!(a.renew(&lease).expect("renew"));
    let renewed = a
        .renew_lease(&lease)
        .expect("renew lease")
        .expect("refreshed");
    assert_eq!(renewed.owner(), &MemberId::new("a"));

    a.release(renewed).expect("release");
    assert!(
        b.acquire(&machine, Duration::from_secs(30))
            .expect("acquire after release")
            .is_some()
    );
}
