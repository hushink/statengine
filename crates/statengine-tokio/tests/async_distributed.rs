use std::time::Duration;

use statengine_core::{CompiledModel, Event, MachineFactory, MachineId};
use statengine_distributed::{DistributedError, DistributedService, InMemoryEnsemble, MemberId};
use statengine_tokio::{AsyncDistributedService, TokioClock};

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

type Ensemble = InMemoryEnsemble<Ctx, State, Ev>;
type AsyncService = AsyncDistributedService<Ctx, State, Ev, Ensemble>;

fn service(ensemble: Ensemble, ttl: Duration) -> AsyncService {
    AsyncDistributedService::new(DistributedService::new(
        MachineFactory::new(model()),
        ensemble,
        ttl,
    ))
}

#[tokio::test]
async fn async_service_acquires_sends_and_hands_over() {
    let leader_ensemble = InMemoryEnsemble::<Ctx, State, Ev>::new(MemberId::new("a"));
    let follower_ensemble = leader_ensemble.join(MemberId::new("b"));
    let leader = service(leader_ensemble, Duration::from_secs(30));
    let follower = service(follower_ensemble, Duration::from_secs(30));
    let id = MachineId::new("async-m-1");

    let lease = leader.acquire(id.clone(), Ctx).await.expect("acquire");
    lease.send(Ev::Go).await.expect("send succeeds");
    assert_eq!(
        lease.with_machine(|machine| machine.current_state().cloned()),
        Some(State::B)
    );
    assert_eq!(
        follower.leader(&id).await.expect("leader query"),
        Some(MemberId::new("a"))
    );
    assert!(matches!(
        follower.acquire(id.clone(), Ctx).await,
        Err(DistributedError::LeaseDenied(_))
    ));

    leader.release(&id, true).await.expect("release succeeds");
    let lease = follower
        .acquire(id.clone(), Ctx)
        .await
        .expect("follower acquires");
    assert_eq!(
        lease.with_machine(|machine| machine.current_state().cloned()),
        Some(State::B)
    );
    assert!(matches!(
        leader.send(&id, Ev::Go).await,
        Err(DistributedError::NotHeld(_))
    ));
}

#[tokio::test(start_paused = true)]
async fn async_lease_renewal_keeps_leadership() {
    let leader_ensemble =
        InMemoryEnsemble::<Ctx, State, Ev>::with_clock(MemberId::new("a"), TokioClock);
    let follower_ensemble = leader_ensemble.join(MemberId::new("b"));
    let leader = service(leader_ensemble, Duration::from_secs(30));
    let follower = service(follower_ensemble, Duration::from_secs(30));
    let id = MachineId::new("async-m-2");

    leader
        .acquire_with_renewal(id.clone(), Ctx, Duration::from_secs(10))
        .await
        .expect("acquire with renewal");

    for _ in 0..7 {
        tokio::time::advance(Duration::from_secs(10)).await;
        tokio::task::yield_now().await;
    }

    assert!(matches!(
        follower.acquire(id.clone(), Ctx).await,
        Err(DistributedError::LeaseDenied(_))
    ));
    assert_eq!(
        follower.leader(&id).await.expect("leader query"),
        Some(MemberId::new("a"))
    );

    leader.release(&id, false).await.expect("release succeeds");
    follower
        .acquire(id.clone(), Ctx)
        .await
        .expect("takeover after release");
}

#[tokio::test(start_paused = true)]
async fn async_renew_reports_expiry() {
    let leader_ensemble =
        InMemoryEnsemble::<Ctx, State, Ev>::with_clock(MemberId::new("a"), TokioClock);
    let follower_ensemble = leader_ensemble.join(MemberId::new("b"));
    let leader = service(leader_ensemble, Duration::from_secs(10));
    let follower = service(follower_ensemble, Duration::from_secs(10));
    let id = MachineId::new("async-m-3");

    leader.acquire(id.clone(), Ctx).await.expect("acquire");
    tokio::time::advance(Duration::from_secs(11)).await;

    assert!(!leader.renew(&id).await.expect("renew reports expiry"));
    assert!(matches!(
        leader.send(&id, Ev::Go).await,
        Err(DistributedError::NotHeld(_))
    ));
    follower.acquire(id, Ctx).await.expect("takeover");
}
