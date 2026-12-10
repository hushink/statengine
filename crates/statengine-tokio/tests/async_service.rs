use statengine_core::{
    CompiledModel, Event, InMemoryPersister, MachineFactory, MachineId, StateMachineService,
};
use statengine_tokio::AsyncStateMachineService;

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

#[tokio::test]
async fn async_service_round_trip() {
    let service = AsyncStateMachineService::new(StateMachineService::new(
        MachineFactory::new(model()),
        InMemoryPersister::<Ctx, State, Ev>::new(),
    ));
    let id = MachineId::new("async-1");

    let lease = service
        .create(id.clone(), Ctx)
        .await
        .expect("create succeeds");
    assert_eq!(
        lease.with_machine(|machine| machine.current_state().cloned()),
        Some(State::A)
    );

    lease.send(Ev::Go).await.expect("send succeeds");
    assert_eq!(
        lease.with_machine(|machine| machine.current_state().cloned()),
        Some(State::B)
    );

    service
        .release(lease, false)
        .await
        .expect("release succeeds");

    let lease = service.acquire(id).await.expect("acquire succeeds");
    assert_eq!(
        lease.with_machine(|machine| machine.current_state().cloned()),
        Some(State::B)
    );
}
