use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use statengine_core::{
    ActionError, CompiledModel, DeniedReason, Event, EventOutcome, Interceptor, LifecycleState,
    MachineFactory, MachineId, MachineSnapshot, PersistError, Persister, ServiceError,
    StateMachine, StateMachineService, TransitionMeta,
};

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
struct Ctx {
    starts: usize,
}

fn model() -> CompiledModel<Ctx, State, Ev> {
    CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::A)
        .initial_action(|cx, _| {
            cx.starts += 1;
            Ok(())
        })
        .state(State::A, |s| {
            s.on(Key::Go).to(State::B);
        })
        .state(State::B, |_| {})
        .build()
        .expect("model is valid")
}

type SnapshotMap = HashMap<MachineId, MachineSnapshot<Ctx, State, Ev>>;

#[derive(Clone)]
struct SharedMemoryPersister {
    snapshots: Arc<Mutex<SnapshotMap>>,
}

impl SharedMemoryPersister {
    fn new() -> Self {
        Self {
            snapshots: Arc::new(Mutex::new(HashMap::new())),
        }
    }
}

impl Persister<Ctx, State, Ev> for SharedMemoryPersister {
    fn save(
        &mut self,
        id: &MachineId,
        expected_revision: u64,
        snapshot: MachineSnapshot<Ctx, State, Ev>,
    ) -> Result<u64, PersistError> {
        let mut snapshots = self.snapshots.lock().expect("persister mutex");
        let actual = snapshots
            .get(id)
            .map(MachineSnapshot::revision)
            .unwrap_or(0);
        if actual != expected_revision {
            return Err(PersistError::RevisionConflict {
                expected: expected_revision,
                actual,
            });
        }
        let next = expected_revision + 1;
        snapshots.insert(id.clone(), snapshot.with_revision(next));
        Ok(next)
    }

    fn load(
        &mut self,
        id: &MachineId,
    ) -> Result<Option<MachineSnapshot<Ctx, State, Ev>>, PersistError> {
        Ok(self
            .snapshots
            .lock()
            .expect("persister mutex")
            .get(id)
            .cloned())
    }

    fn delete(&mut self, id: &MachineId) -> Result<(), PersistError> {
        self.snapshots.lock().expect("persister mutex").remove(id);
        Ok(())
    }
}

#[derive(Clone, Default)]
struct InterceptorLog {
    lines: Arc<Mutex<Vec<String>>>,
}

impl InterceptorLog {
    fn lines(&self) -> Vec<String> {
        self.lines.lock().expect("log mutex").clone()
    }
}

impl Interceptor<Ctx, State, Ev> for InterceptorLog {
    fn before_event(&self, _cx: &Ctx, event: &Ev) -> bool {
        self.lines
            .lock()
            .expect("log mutex")
            .push(format!("before:{event:?}"));
        false
    }

    fn on_restore(&self, _cx: &Ctx) {
        self.lines
            .lock()
            .expect("log mutex")
            .push("restore".to_string());
    }

    fn on_error(&self, _cx: &Ctx, _meta: &TransitionMeta<'_, State, Ev>, _error: &ActionError) {}
}

#[test]
fn factory_builds_running_started_and_shared_models() {
    let factory = MachineFactory::new(model());

    let fresh = factory.build(Ctx::default());
    assert!(fresh.is_running());
    assert_eq!(fresh.current_state(), Some(&State::A));
    assert_eq!(fresh.ctx().starts, 0);

    let started = factory
        .build_started(Ctx::default())
        .expect("start succeeds");
    assert!(started.is_running());
    assert_eq!(started.ctx().starts, 1);
}

#[test]
fn factory_restore_calls_on_restore_and_attaches_interceptors() {
    let log = InterceptorLog::default();
    let factory = MachineFactory::new(model()).with_interceptor(log.clone());

    let mut source = StateMachine::uninitialized(model(), Ctx::default());
    source.start().expect("start succeeds");
    let snapshot = source.snapshot(MachineId::new("factory-1"));

    let mut restored = factory.restore(snapshot).expect("restore succeeds");

    assert_eq!(log.lines(), vec!["restore"]);
    assert_eq!(restored.current_state(), Some(&State::A));

    let report = restored.send(Ev::Go).expect("send succeeds");
    assert!(matches!(
        report.outcome(),
        Some(EventOutcome::Denied {
            reason: DeniedReason::InterceptorBlocked
        })
    ));
    assert_eq!(log.lines(), vec!["restore", "before:Go"]);
}

#[test]
fn service_create_send_release_and_reacquire_from_another_service() {
    let persister = SharedMemoryPersister::new();
    let factory = MachineFactory::new(model());
    let mut service = StateMachineService::new(factory, persister.clone());
    let id = MachineId::new("svc-1");

    let lease = service
        .create(id.clone(), Ctx::default())
        .expect("create succeeds");
    assert_eq!(
        lease.with_machine(|machine| machine.current_state().cloned()),
        Some(State::A)
    );

    lease.send(Ev::Go).expect("send succeeds");
    assert_eq!(
        lease.with_machine(|machine| machine.current_state().cloned()),
        Some(State::B)
    );
    assert_eq!(lease.with_machine(|machine| machine.revision()), 2);

    service.release(lease, false).expect("release succeeds");

    let mut other = StateMachineService::new(MachineFactory::new(model()), persister);
    let lease = other
        .acquire(id.clone())
        .expect("acquire restores from storage");

    assert_eq!(
        lease.with_machine(|machine| machine.current_state().cloned()),
        Some(State::B)
    );
    assert_eq!(lease.with_machine(|machine| machine.revision()), 2);
}

#[test]
fn service_acquire_unknown_machine_is_not_found() {
    let mut service =
        StateMachineService::new(MachineFactory::new(model()), SharedMemoryPersister::new());

    match service.acquire(MachineId::new("missing")) {
        Err(ServiceError::NotFound(id)) => assert_eq!(id.as_str(), "missing"),
        _ => panic!("expected not found"),
    }
}

#[test]
fn service_delete_removes_machine_and_snapshot() {
    let mut service =
        StateMachineService::new(MachineFactory::new(model()), SharedMemoryPersister::new());
    let id = MachineId::new("svc-delete");

    let lease = service
        .create(id.clone(), Ctx::default())
        .expect("create succeeds");
    service.release(lease, false).expect("release succeeds");

    service.delete(&id).expect("delete succeeds");

    assert!(matches!(
        service.acquire(id),
        Err(ServiceError::NotFound(_))
    ));
}

#[test]
fn service_acquire_starts_uninitialized_snapshots() {
    let persister = SharedMemoryPersister::new();
    let id = MachineId::new("svc-uninitialized");

    let uninitialized = StateMachine::uninitialized(model(), Ctx::default());
    let snapshot = uninitialized.snapshot(id.clone());
    assert_eq!(snapshot.lifecycle(), LifecycleState::Uninitialized);

    let mut persister_for_save = persister.clone();
    persister_for_save
        .save(&id, 0, snapshot)
        .expect("seed snapshot");

    let mut service = StateMachineService::new(MachineFactory::new(model()), persister);
    let lease = service.acquire(id).expect("acquire succeeds");

    assert!(lease.with_machine(|machine| machine.is_running()));
    assert_eq!(lease.with_machine(|machine| machine.ctx().starts), 1);
}

#[test]
fn service_acquire_does_not_start_stopped_snapshots() {
    let persister = SharedMemoryPersister::new();
    let id = MachineId::new("svc-stopped");

    let mut source = StateMachine::uninitialized(model(), Ctx::default());
    source.start().expect("start succeeds");
    source.stop();
    let snapshot = source.snapshot(id.clone());
    assert_eq!(snapshot.lifecycle(), LifecycleState::Stopped);

    let mut persister_for_save = persister.clone();
    persister_for_save
        .save(&id, 0, snapshot)
        .expect("seed snapshot");

    let mut service = StateMachineService::new(MachineFactory::new(model()), persister);
    let lease = service.acquire(id).expect("acquire succeeds");

    assert!(lease.with_machine(|machine| machine.is_stopped()));
}
