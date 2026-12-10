use std::sync::{Arc, Mutex};

use statengine_core::{
    ActionPhase, CompiledModel, Event, MachineId, MachineSnapshot, PersistError, PersistenceMode,
    Persister, StateMachine,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum State {
    A,
    B,
    End,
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
    actions: usize,
}

struct StoreInner {
    snapshot: Option<MachineSnapshot<Ctx, State, Ev>>,
    saves: usize,
    fail_after: usize,
}

#[derive(Clone)]
struct Store {
    inner: Arc<Mutex<StoreInner>>,
}

impl Default for Store {
    fn default() -> Self {
        Self {
            inner: Arc::new(Mutex::new(StoreInner {
                snapshot: None,
                saves: 0,
                fail_after: usize::MAX,
            })),
        }
    }
}

impl Store {
    fn failing_after(fail_after: usize) -> Self {
        let store = Self::default();
        store.inner.lock().expect("store mutex").fail_after = fail_after;
        store
    }

    fn snapshot(&self) -> Option<MachineSnapshot<Ctx, State, Ev>> {
        self.inner.lock().expect("store mutex").snapshot.clone()
    }

    fn save_count(&self) -> usize {
        self.inner.lock().expect("store mutex").saves
    }
}

struct SharedPersister {
    store: Store,
}

impl Persister<Ctx, State, Ev> for SharedPersister {
    fn save(
        &mut self,
        _id: &MachineId,
        expected_revision: u64,
        snapshot: MachineSnapshot<Ctx, State, Ev>,
    ) -> Result<u64, PersistError> {
        let mut inner = self.store.inner.lock().expect("store mutex");
        if inner.saves >= inner.fail_after {
            return Err(PersistError::Backend("offline".to_string()));
        }
        let actual = inner
            .snapshot
            .as_ref()
            .map(MachineSnapshot::revision)
            .unwrap_or(0);
        if actual != expected_revision {
            return Err(PersistError::RevisionConflict {
                expected: expected_revision,
                actual,
            });
        }
        let next = expected_revision + 1;
        inner.snapshot = Some(snapshot.with_revision(next));
        inner.saves += 1;
        Ok(next)
    }

    fn load(
        &mut self,
        _id: &MachineId,
    ) -> Result<Option<MachineSnapshot<Ctx, State, Ev>>, PersistError> {
        Ok(self.store.snapshot())
    }

    fn delete(&mut self, _id: &MachineId) -> Result<(), PersistError> {
        self.store.inner.lock().expect("store mutex").snapshot = None;
        Ok(())
    }
}

fn model() -> CompiledModel<Ctx, State, Ev> {
    CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |s| {
            s.on(Key::Go).to(State::B).action(|cx, _| {
                cx.actions += 1;
                Ok(())
            });
        })
        .state(State::B, |_| {})
        .build()
        .expect("model is valid")
}

fn terminate_model() -> CompiledModel<Ctx, State, Ev> {
    CompiledModel::<Ctx, State, Ev>::builder()
        .initial(State::A)
        .state(State::A, |s| {
            s.on(Key::Go).to(State::End);
        })
        .terminate(State::End)
        .build()
        .expect("terminate model is valid")
}

#[test]
fn commit_hook_persists_start_and_transitions() {
    let store = Store::default();
    let mut machine = StateMachine::uninitialized(model(), Ctx::default()).with_persistence(
        MachineId::new("m-1"),
        SharedPersister {
            store: store.clone(),
        },
        PersistenceMode::CommitHook,
    );

    machine.start().expect("start succeeds");

    assert_eq!(machine.revision(), 1);
    let started = store.snapshot().expect("start snapshot is stored");
    assert_eq!(started.revision(), 1);
    assert_eq!(started.configuration().current_state(), Some(&State::A));
    assert_eq!(started.context().actions, 0);

    machine.send(Ev::Go).expect("go succeeds");

    assert_eq!(machine.current_state(), Some(&State::B));
    assert_eq!(machine.revision(), 2);
    assert_eq!(store.save_count(), 2);

    let transitioned = store.snapshot().expect("transition snapshot is stored");
    assert_eq!(transitioned.revision(), 2);
    assert_eq!(
        transitioned.configuration().current_state(),
        Some(&State::B)
    );
    assert_eq!(transitioned.context().actions, 1);
}

#[test]
fn commit_hook_failure_aborts_transition_but_keeps_action_side_effects() {
    let store = Store::failing_after(1);
    let mut machine = StateMachine::uninitialized(model(), Ctx::default()).with_persistence(
        MachineId::new("m-2"),
        SharedPersister {
            store: store.clone(),
        },
        PersistenceMode::CommitHook,
    );
    machine.start().expect("start succeeds");

    let report = machine.send(Ev::Go).expect("send itself succeeds");

    let error = report
        .ensure_ok()
        .expect_err("persistence failure is reported");
    assert_eq!(error.phase(), ActionPhase::Persistence);
    assert_eq!(machine.current_state(), Some(&State::A));
    assert_eq!(machine.ctx().actions, 1);
    assert_eq!(machine.revision(), 1);

    let stored = store.snapshot().expect("start snapshot remains");
    assert_eq!(stored.revision(), 1);
    assert_eq!(stored.configuration().current_state(), Some(&State::A));
}

#[test]
fn manual_mode_does_not_save_until_requested() {
    let store = Store::default();
    let mut machine = StateMachine::uninitialized(model(), Ctx::default()).with_persistence(
        MachineId::new("m-3"),
        SharedPersister {
            store: store.clone(),
        },
        PersistenceMode::Manual,
    );

    machine.start().expect("start succeeds");
    assert_eq!(machine.revision(), 0);
    assert!(store.snapshot().is_none());

    machine.send(Ev::Go).expect("go succeeds");
    assert_eq!(machine.current_state(), Some(&State::B));
    assert!(store.snapshot().is_none());

    assert_eq!(machine.save().expect("save succeeds"), 1);
    assert_eq!(machine.revision(), 1);

    let stored = store.snapshot().expect("snapshot is stored");
    assert_eq!(stored.configuration().current_state(), Some(&State::B));
}

#[test]
fn manual_save_without_persistence_reports_not_configured() {
    let mut machine = StateMachine::uninitialized(model(), Ctx::default());

    assert_eq!(machine.save(), Err(PersistError::NotConfigured));
}

#[test]
fn commit_hook_persists_terminated_snapshot() {
    let store = Store::default();
    let mut machine = StateMachine::uninitialized(terminate_model(), Ctx::default())
        .with_persistence(
            MachineId::new("m-4"),
            SharedPersister {
                store: store.clone(),
            },
            PersistenceMode::CommitHook,
        );

    machine.start().expect("start succeeds");
    machine.send(Ev::Go).expect("terminate succeeds");

    assert!(machine.is_terminated());

    let stored = store.snapshot().expect("terminated snapshot is stored");
    assert_eq!(
        stored.lifecycle(),
        statengine_core::LifecycleState::Terminated
    );
    assert_eq!(stored.configuration().current_state(), None);
}
