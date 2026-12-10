#![cfg(feature = "etcd")]

use std::time::Duration;

use statengine_core::{CompiledModel, Event, EventEnvelope, HeaderValue, MachineId, StateMachine};
use statengine_distributed::{Ensemble, EnsembleError, EtcdEnsemble, MemberId};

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

fn url() -> String {
    std::env::var("STATENGINE_ETCD_URL").unwrap_or_else(|_| "http://127.0.0.1:23790".to_string())
}

fn member(name: &str, prefix: &str) -> EtcdEnsemble<Ctx, State, Ev> {
    EtcdEnsemble::connect(MemberId::new(name), &url(), prefix).expect("connect to etcd")
}

fn prefix(test: &str) -> String {
    format!("statengine-etcd-test/{}/{test}", std::process::id())
}

#[test]
fn etcd_leases_are_exclusive_and_expire() {
    let prefix = prefix("leases");
    let mut a = member("a", &prefix);
    let mut b = member("b", &prefix);
    let machine = MachineId::new("m-1");

    let lease = a
        .acquire(&machine, Duration::from_secs(1))
        .expect("acquire")
        .expect("granted");
    assert_eq!(lease.owner(), &MemberId::new("a"));
    assert!(
        b.acquire(&machine, Duration::from_secs(30))
            .expect("acquire")
            .is_none()
    );
    assert_eq!(
        a.leader(&machine).expect("leader"),
        Some(MemberId::new("a"))
    );

    std::thread::sleep(Duration::from_secs(3));

    let next = b
        .acquire(&machine, Duration::from_secs(30))
        .expect("acquire after expiry")
        .expect("granted after expiry");
    b.release(next).expect("cleanup release");
}

#[test]
fn etcd_snapshots_share_optimistic_revisions() {
    let prefix = prefix("snapshots");
    let mut a = member("a", &prefix);
    let mut b = member("b", &prefix);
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
fn etcd_broadcasts_are_delivered_once() {
    let prefix = prefix("broadcasts");
    let mut a = member("a", &prefix);
    let mut b = member("b", &prefix);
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
fn etcd_leases_renew_and_release() {
    let prefix = prefix("renewals");
    let mut a = member("a", &prefix);
    let mut b = member("b", &prefix);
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
    let taken = b
        .acquire(&machine, Duration::from_secs(30))
        .expect("acquire after release")
        .expect("granted after release");
    b.release(taken).expect("cleanup release");
}
