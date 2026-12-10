#![allow(dead_code)]

use statengine::CompiledModel;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum State {
    Idle,
    Running,
}

#[derive(Clone, Debug, PartialEq, Eq, statengine::Event)]
pub enum Ev {
    Start,
}

#[derive(Clone, Default, Debug)]
pub struct Ctx;

pub fn model() -> CompiledModel<Ctx, State, Ev> {
    statengine::statemachine! {
        context: Ctx,
        state: State,
        event: Ev,
        initial: State::Idle,
        states: {
            State::Idle => {
                on EvKey::Start => State::Running,
            },
            State::Running => {},
        },
    }
}

#[test]
fn facade_exposes_core_and_macros() {
    let mut machine = statengine::StateMachine::new(model(), Ctx);
    machine.send(Ev::Start).expect("send succeeds");
    assert_eq!(machine.current_state(), Some(&State::Running));
}

#[cfg(feature = "serde")]
mod serde_smoke {
    use serde::{Deserialize, Serialize};
    use statengine::serde::serde_json;
    use statengine::{CompiledModel, Event, MachineId, MachineSnapshot, StateMachine};

    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
    enum S {
        A,
        B,
    }

    #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
    enum E {
        Go,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    enum K {
        Go,
    }

    impl Event for E {
        type Key = K;

        fn key(&self) -> K {
            K::Go
        }
    }

    #[derive(Clone, Debug, Default, Serialize, Deserialize)]
    struct X;

    #[test]
    fn facade_exposes_serde_and_snapshots() {
        let model = CompiledModel::<X, S, E>::builder()
            .initial(S::A)
            .state(S::A, |state| {
                state.on(K::Go).to(S::B);
            })
            .state(S::B, |_| {})
            .build()
            .expect("model is valid");
        let mut machine = StateMachine::new(model, X);
        machine.send(E::Go).expect("send succeeds");

        let snapshot = machine.snapshot(MachineId::new("facade-serde"));
        let json = serde_json::to_string(&snapshot).expect("serialize");
        let restored: MachineSnapshot<X, S, E> = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(restored.configuration().current_state(), Some(&S::B));
    }
}

#[cfg(feature = "test")]
mod test_smoke {
    use super::{Ctx, Ev, State, model};

    #[test]
    fn facade_exposes_test_harness() {
        let mut harness = statengine::test::TestHarness::new(model(), Ctx);
        harness.send(Ev::Start).expect("send succeeds");
        harness.assert_state(&State::Running);
    }
}

#[cfg(feature = "test-trybuild")]
#[test]
fn facade_exposes_trybuild() {
    let _cases = statengine::test::trybuild::TestCases::new();
}

#[cfg(feature = "test-proptest")]
#[test]
fn facade_exposes_proptest() {
    let _strategy = statengine::test::prop::duration_ms(1..10);
}

#[cfg(feature = "tokio")]
mod tokio_smoke {
    use super::{Ctx, Ev, model};

    #[tokio::test(start_paused = true)]
    async fn facade_exposes_tokio_driver() {
        let machine = statengine::StateMachine::new(model(), Ctx);
        let driver = statengine::tokio::TokioMachine::spawn(machine);

        let report = driver.send(Ev::Start).await.expect("send succeeds");
        assert!(report.ensure_ok().is_ok());

        driver.shutdown().await.expect("shutdown succeeds");
    }
}

#[cfg(feature = "otel")]
#[test]
fn facade_exposes_otel() {
    let context = statengine::otel::TraceContext::parse_traceparent(
        "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01",
    )
    .expect("traceparent parses");
    assert!(context.sampled());
}

#[cfg(feature = "auth")]
#[test]
fn facade_exposes_auth() {
    let mut machine =
        statengine::StateMachine::new(model(), Ctx).with_authorizer(statengine::auth::AllowAll);
    machine.send(Ev::Start).expect("send succeeds");
    assert_eq!(machine.current_state(), Some(&State::Running));
}

#[cfg(feature = "scxml")]
#[test]
fn facade_exposes_scxml() {
    let xml = statengine::scxml::to_scxml(
        &model(),
        |state| format!("{state:?}"),
        |key| format!("{key:?}"),
    );
    assert!(xml.contains("<state id=\"Idle\""));
}

#[cfg(feature = "compose")]
#[test]
fn facade_exposes_compose() {
    let mut host = statengine::compose::SubmachineHost::<Ctx, State, Ev>::new();
    host.enter(model(), Ctx).expect("enter succeeds");
    host.forward(Ev::Start).expect("forward succeeds");
    assert_eq!(host.current_state(), Some(&State::Running));
}

#[cfg(feature = "journal")]
#[test]
fn facade_exposes_journal() {
    use statengine::journal::{InMemoryJournal, JournaledMachine};

    let machine = statengine::StateMachine::new(model(), Ctx);
    let mut journaled = JournaledMachine::new(machine, InMemoryJournal::<Ev>::new());
    journaled.send(Ev::Start).expect("send succeeds");
    assert_eq!(journaled.entries().expect("entries").len(), 1);
}

#[cfg(feature = "distributed")]
#[test]
fn facade_exposes_distributed_ensemble() {
    use statengine::distributed::{Ensemble, InMemoryEnsemble, MemberId};

    let mut ensemble = InMemoryEnsemble::<Ctx, State, Ev>::new(MemberId::new("facade"));
    let lease = ensemble
        .acquire(
            &statengine::MachineId::new("facade-machine"),
            std::time::Duration::from_secs(10),
        )
        .expect("acquire succeeds");
    assert!(lease.is_some());
}

#[cfg(feature = "distributed-redis")]
#[test]
fn facade_exposes_redis_ensemble() {
    let _ensemble: Option<statengine::distributed::RedisEnsemble<Ctx, State, Ev>> = None;
}

#[cfg(feature = "distributed-etcd")]
#[test]
fn facade_exposes_etcd_ensemble() {
    let _ensemble = statengine::distributed::EtcdEnsemble::<Ctx, State, Ev>::connect(
        statengine::distributed::MemberId::new("facade"),
        "http://127.0.0.1:2379",
        "facade",
    )
    .expect("construct etcd ensemble");
}

#[cfg(feature = "persist-redb")]
#[test]
fn facade_exposes_redb_persister() {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = directory.path().join("facade.redb");
    let _store = statengine::persist_redb::RedbPersister::<Ctx, State, Ev>::open(path)
        .expect("open succeeds");
}

#[cfg(feature = "persist-redis")]
#[test]
fn facade_exposes_redis_persister() {
    let _store: Option<statengine::persist_redis::RedisPersister<Ctx, State, Ev>> = None;
}

#[cfg(feature = "persist-mysql")]
#[test]
fn facade_exposes_mysql_persister() {
    let _store: Option<statengine::persist_mysql::MysqlPersister<Ctx, State, Ev>> = None;
}

#[cfg(feature = "persist-postgres")]
#[test]
fn facade_exposes_postgres_persister() {
    let _store: Option<statengine::persist_postgres::PostgresPersister<Ctx, State, Ev>> = None;
}

#[cfg(feature = "persist-mongodb")]
#[test]
fn facade_exposes_mongodb_persister() {
    let _store: Option<statengine::persist_mongodb::MongoPersister<Ctx, State, Ev>> = None;
}

#[cfg(feature = "typestate")]
mod typestate_smoke {
    use super::{Ctx, Ev, State, model};
    use statengine::typestate::{TypedMachine, state_tag};

    state_tag!(IdleTag => State, Idle);
    state_tag!(RunningTag => State, Running);

    #[test]
    fn facade_exposes_typestate() {
        let machine = TypedMachine::<Ctx, State, Ev, IdleTag>::started(model(), Ctx)
            .expect("started in Idle");
        let (machine, _) = machine
            .fire::<RunningTag>(Ev::Start)
            .expect("fire succeeds");
        assert_eq!(machine.state(), Some(&State::Running));
    }
}
