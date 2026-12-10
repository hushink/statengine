# statengine API guide

This guide covers the public API exposed by the `statengine` facade. For generated
signatures and trait implementations, build the Rustdoc:

```sh
cargo doc -p statengine --all-features --no-deps --open
```

- [README](../README.md)
- [Usage guide](guide.md)
- [Adapter cookbook](adapters.md)
- [中文 API 指南](api.zh-CN.md)

## 1. Type parameters

Most types are generic over three parameters, always in this order:

```rust
CompiledModel<Ctx, S, E>
StateMachine<Ctx, S, E>
MachineFactory<Ctx, S, E>
```

| Parameter | Contract | Meaning |
|---|---|---|
| `Ctx` | `Send + 'static` (`Clone` for snapshots/service) | User context passed to guards and actions |
| `S` | `Clone + Eq + Hash + Debug + Send + Sync + 'static` | State identifier |
| `E` | `Event` (`Clone + Debug + Send + Sync + 'static`) | Event payload |
| `E::Key` | `Clone + Eq + Hash + Debug + Send + Sync + 'static` | Transition matching key |

Transitions match on `E::Key`; guards and actions receive the full event value.

## 2. Building a model

### Builder

```rust
use statengine::CompiledModel;

let model = CompiledModel::<(), State, Ev>::builder()
    .initial(State::Idle)
    .state(State::Idle, |state| {
        state.on(EvKey::Start).to(State::Running);
    })
    .state(State::Running, |state| {
        state.on(EvKey::Stop).to(State::Idle);
    })
    .build()?;
```

`build` returns `Result<CompiledModel<Ctx, S, E>, BuildError<S>>`. `BuildError::issues()`
contains every model issue found, not just the first one.

`MachineBuilder` methods:

| Method | Purpose |
|---|---|
| `initial(state)` | Root initial state |
| `initial_action(fn)` | Runs once when the machine starts from `Uninitialized` |
| `state(state, config)` | Declares a simple state |
| `states(iter, config)` | Declares multiple simple states with the same config |
| `composite(state, config)` | Declares a composite state with regions |
| `choice(state, config)` / `junction(state, config)` | Guarded branch pseudostates |
| `fork(state, config)` / `join(state, config)` | Orthogonal entry/exit pseudostates |
| `model_version(text)` | Extra identity mixed into the model fingerprint |
| `build()` | Validates and freezes the model |

`StateConfig` and `CompositeConfig`:

| Method | Purpose |
|---|---|
| `entry(fn)` / `exit(fn)` | State entry/exit actions |
| `on(key)` | Event transition builder |
| `after(duration)` / `every(duration)` | One-shot / periodic timer transition |
| `defer(key)` | Defer an event while this state is active |
| `on_error(fn)` | State-level action failure handler |
| `region(name, config)` | Orthogonal region of a composite state |
| `initial(state)` / `initial_action(fn)` | Region initial state/action |
| `history(state, kind, default)` | Shallow or deep history pseudostate |
| `state` / `composite` / `choice` / `junction` / `fork` / `join` | Declare child states |

`TransitionBuilder`:

| Method | Purpose |
|---|---|
| `to(target)` | External transition to `target` |
| `internal()` | Internal transition; no exit/entry |
| `local()` | Local transition |
| `after(duration)` / `every(duration)` | Attach a timer trigger |
| `guard(fn)` | `Fn(&Ctx, &GuardCtx) -> bool` |
| `action(fn)` | `Fn(&mut Ctx, &mut ActionCtx) -> Result<(), ActionError>` |
| `on_error(fn)` | Transition-level failure handler |

`ChoiceConfig::branch(guard, target)` adds branches in evaluation order;
`ChoiceConfig::else_(target)` sets the required fallback. `ForkConfig::to(target)`
adds fork targets; `JoinConfig::sources(states).to(target)` defines an automatic
join.

### Chart macro

```rust
let model = statengine::statemachine! {
    context: Ctx,
    state: State,
    event: Ev,
    initial: State::Idle,
    initial_action: |cx, _| { Ok(()) },
    states: {
        State::Idle => {
            entry: |cx, _| { Ok(()) },
            defer: EvKey::Ping,
            on EvKey::Start => State::Running {
                action: |cx, _| { Ok(()) },
                on_error: |cx, _| { Ok(()) },
            },
            on EvKey::Note => internal {
                action: |cx, _| { Ok(()) },
            },
        },
    },
};
```

The macro expands to builder calls and returns `CompiledModel`, not `Result`.
Structural mistakes are compile errors; semantic validation still happens in
`build()`. The macro covers flat states and does not model hierarchy, regions,
pseudostates, or timers. Use the builder for those.

## 3. Events and metadata

```rust
use statengine::Event;

#[derive(Clone, Debug, PartialEq, Eq, statengine::Event)]
enum Ev {
    Pay { amount: u64 },
    Ship,
}
```

`#[derive(Event)]` generates an `EvKey` enum with one unit variant per event
variant. Implement `Event` manually when you need custom matching.

`EventEnvelope<E>` carries:

| Field / method | Purpose |
|---|---|
| `new(event)` / `From<E>` | Wrap a payload |
| `payload()` | Borrow the event |
| `with_header(name, value)` | Attach metadata (`String`, integers, `f64`, `bool`, `Bytes`, `Json`) |
| `with_correlation_id(id)` | Correlation id |
| `with_timestamp_millis(ms)` | Timestamp |
| `headers()` / `headers_mut()` | Access the `HeaderMap` |

`HeaderMap` supports `insert`, `get`, `remove`, `iter`, `len`, and `is_empty`.
Guards and actions read metadata through `ActionCtx::meta` / `GuardCtx::meta`:
`event`, `headers`, `from`, `to`, `transition`, and `trigger`.

Actions can enqueue follow-up events; they cannot call `send` recursively:

```rust
state.on(EvKey::Go).to(State::Running).action(|cx, action| {
    action.enqueue(Ev::Ship);
    cx.sent += 1;
    Ok(())
});
```

## 4. Runtime

### Constructors

```rust
StateMachine::new(model, ctx);                    // Running, no initial action
StateMachine::new_with_clock(model, ctx, clock);  // Running
StateMachine::uninitialized(model, ctx);          // requires start()
StateMachine::uninitialized_with_clock(model, ctx, clock);
StateMachine::restore(model, snapshot);           // requires matching fingerprint
StateMachine::restore_with_clock(model, snapshot, clock);
```

`new` / `new_with_clock` initialize the configuration immediately and do not run
the model's `initial_action`. Use `uninitialized` + `start()` when lifecycle and
initial actions matter.

### Lifecycle

```rust
machine.start()?;   // Uninitialized -> Running, or Stopped -> Running
machine.stop();     // Running -> Stopped; timers are suspended
machine.reset();    // back to Uninitialized; runtime state is cleared
machine.reset_with(new_ctx);
```

`LifecycleState` is `Uninitialized`, `Running`, `Stopped`, or `Terminated`.
Entering a `terminate` pseudostate moves the machine to `Terminated`; `reset`
is the only way out.

### Sending events

```rust
pub fn send(&mut self, event: impl Into<EventEnvelope<E>>)
    -> Result<SendReport<S>, SendError>;

pub fn drain(&mut self) -> Result<SendReport<S>, SendError>;
```

`send` processes one event to run-to-completion, including follow-up events
enqueued by actions and listeners. `drain` processes events already queued
without adding a primary event. `SendError` is fatal: `NotRunning`,
`Terminated`, `EventQueueFull`, or `InternalInvariant`.

`SendReport<S>`:

```rust
report.results();      // results for the primary event
report.follow_ups();   // results for enqueued follow-up events
report.outcome();      // convenience for the first region result
report.ensure_ok();    // Err(&ActionError) if any action failed
```

`RegionResult<S>` contains the region key and an `EventOutcome`:

```rust
EventOutcome::Accepted { transitions, configuration }
EventOutcome::Denied { reason }
EventOutcome::Deferred { position }
EventOutcome::Failed { error }
```

`DeniedReason`: `NoMatchingTransition`, `GuardsRejected`,
`AuthorizationDenied`, `InterceptorBlocked`, `DeferredQueueFull`.

### Timers

```rust
machine.next_deadline();  // Option<Instant>
machine.poll_timers();    // fires all timers whose deadline is due
```

Timers are armed when their source state is active. `exit`, `stop`, and `reset`
cancel or suspend them. Call `poll_timers` yourself, or use the tokio driver,
which polls automatically. `TimerPolicy` controls missed periods:

```rust
use statengine::TimerPolicy;

machine = machine.with_timer_policy(TimerPolicy::CatchUp);
```

- `SkipMissed` (default): after firing, re-arm from the current time.
- `CatchUp`: re-arm from the previous deadline; missed periods fire on
  subsequent `poll_timers` calls.

### Policies and configuration

```rust
machine.with_action_failure_policy(ActionFailurePolicy::Abort);        // default
machine.with_action_failure_policy(ActionFailurePolicy::FailForward);
machine.with_transition_conflict_policy(TransitionConflictPolicy::Child); // default
machine.with_event_queue_capacity(1024);
machine.with_deferred_queue_capacity(1024);
machine.with_timer_policy(TimerPolicy::SkipMissed);
machine.with_clock(clock);
```

With `Abort`, actions must all succeed before the configuration commits. With
`FailForward`, the target configuration commits but the failure is still
reported and `SendReport::ensure_ok()` returns the error.

### Accessors

```rust
machine.configuration();  // &Configuration<S>
machine.current_state();  // Option<&S> (root region)
machine.active_states();  // iterator including composite ancestors
machine.is_active(&state);
machine.ctx();            // &Ctx
machine.ctx_mut();        // &mut Ctx
machine.model();          // &CompiledModel<Ctx, S, E>
machine.lifecycle();
machine.revision();
machine.timer_policy();
```

`Configuration` exposes `current_state`, `active_in(&region)`, `is_active`,
`active_states`, and `regions`.

### Listeners, interceptors, authorizers

`Listener` observes without changing execution: machine lifecycle, event
received/accepted/denied/deferred, transition started/completed, state
entered/exited, and action failures. `ListenerCtx::enqueue` can inject a
follow-up event but cannot call `send`.

`Interceptor` can veto an event in `before_event` and observes results in
`after_event`; it also receives `on_error` and `on_restore`.

```rust
machine.add_listener(my_listener);
machine.add_interceptor(my_interceptor);
machine.with_authorizer(my_authorizer);
```

`Authorizer` has default-allow methods:

```rust
fn authorize_event(&self, cx: &Ctx, event: &E) -> bool;
fn authorize_transition(&self, cx: &Ctx, meta: &TransitionMeta<'_, S, E>) -> bool;
```

### Replacing the model

```rust
use statengine::ModelEditor;

ModelEditor::new(new_model).apply(&mut machine)?;
// or
machine.replace_model(new_model)?;
```

Replacement is atomic. It validates every active region/state and recorded
history entry against the new model. On error the machine keeps its previous
model. On success, running machines re-arm timers from the new model; stopped
machines keep the re-armed timers suspended until `start`. Deferred events and
the pending event queue are preserved.

## 5. Persistence

```rust
pub trait Persister<Ctx, S, E: Event>: Send + 'static {
    fn save(&mut self, id: &MachineId, expected_revision: u64,
            snapshot: MachineSnapshot<Ctx, S, E>) -> Result<u64, PersistError>;
    fn load(&mut self, id: &MachineId)
        -> Result<Option<MachineSnapshot<Ctx, S, E>>, PersistError>;
    fn delete(&mut self, id: &MachineId) -> Result<(), PersistError>;
}
```

`save` must assign `expected_revision + 1`, stamp the snapshot with
`snapshot.with_revision(next)`, and reject stale revisions with
`PersistError::RevisionConflict`.

`MachineSnapshot` contains format version, model fingerprint, machine id,
revision, lifecycle, configuration, history, deferred events, context, timers,
and queue capacities. `restore` rejects format or fingerprint mismatches.

Attach persistence:

```rust
use statengine::{InMemoryPersister, MachineId, PersistenceMode};

let mut machine = machine.with_persistence(
    MachineId::new("order-42"),
    InMemoryPersister::<Ctx, State, Ev>::new(),
    PersistenceMode::CommitHook,
);
machine.save()?; // manual save; also works in CommitHook mode
```

- `Manual`: call `save()` yourself.
- `CommitHook`: every successful RTC step saves after actions and before
  configuration commit. A failed save aborts the transition.

Built-in backends:

| Feature | Type | Constructor |
|---|---|---|
| core | `InMemoryPersister<Ctx, S, E>` | `new()` |
| `serde` | `FilePersister` | `new(root)` |
| `persist-redb` | `RedbPersister<Ctx, S, E>` | `open(path)` |
| `persist-redis` | `RedisPersister<Ctx, S, E>` | `connect(url, prefix)` |
| `persist-mysql` | `MysqlPersister<Ctx, S, E>` | `connect(url)` / `with_table(url, table)` |
| `persist-postgres` | `PostgresPersister<Ctx, S, E>` | `connect(url)` / `with_table(url, table)` |
| `persist-mongodb` | `MongoPersister<Ctx, S, E>` | `connect(url)` / `with_collection(url, name)` |

### Factory and service

```rust
let factory = MachineFactory::new(model)
    .with_default_clock(clock)
    .with_default_timer_policy(TimerPolicy::CatchUp)
    .with_listener(listener)
    .with_interceptor(interceptor);

let mut machine = factory.build_started(ctx)?;
let running = factory.build(ctx);
let restored = factory.restore(snapshot)?;
```

For default persistence, provide a per-machine persister factory and use the
persistent build methods:

```rust
let factory = MachineFactory::new(model)
    .with_default_persistence(|| InMemoryPersister::<Ctx, State, Ev>::new(),
                              PersistenceMode::CommitHook);

let machine = factory.build_started_persistent(ctx, MachineId::new("order-42"))?;
let restored = factory.restore_persistent(snapshot)?;
```

`StateMachineService::new(factory, persister)` adds `create`, `acquire`,
`release`, and `delete` by machine id. Acquired machines attach a CommitHook
persister and are cached in memory.

## 6. Adapters

| Feature | Module | Key API |
|---|---|---|
| `test` | `statengine::test` | `TestHarness`, `TestPlan`, `VirtualClock` |
| `tokio` | `statengine::tokio` | `TokioMachine`, `TokioClock`, `StateActivities`, async services |
| `otel` | `statengine::otel` | `Telemetry`, `TelemetryHealth`, `TraceContext` |
| `auth` | `statengine::auth` | `AllowAll`, `FnAuthorizer`, `AuthorizerBuilder` |
| `scxml` | `statengine::scxml` | `to_scxml`, `to_mermaid`, `to_dot`, `from_scxml` |
| `compose` | `statengine::compose` | `SubmachineHost` |
| `journal` | `statengine::journal` | `InMemoryJournal`, `FileJournal`, `JournaledMachine`, `replay_started` |
| `distributed` | `statengine::distributed` | `Ensemble`, `InMemoryEnsemble`, `DistributedService` |
| `distributed-redis` | `statengine::distributed` | `RedisEnsemble` |
| `distributed-etcd` | `statengine::distributed` | `EtcdEnsemble` |
| `typestate` | `statengine::typestate` | `TypedMachine`, `StateTag`, `state_tag!` |

### Test harness

```rust
let mut harness = TestHarness::new(model, ctx);
harness.send(Ev::Start)?;
harness.advance(Duration::from_secs(5))?; // timers + drain
harness.assert_state(&State::Running);
harness.assert_active(&State::Running);
harness.assert_lifecycle(LifecycleState::Running);
harness.assert_snapshot(MachineId::new("m"), |snapshot| {
    assert_eq!(snapshot.revision(), 1);
});
```

`AdvanceReport` exposes `timers()` and `follow_ups()`. `TestPlan::add(name,
model, ctx)` registers machines sharing one virtual clock; `PlanStep::send`
and `PlanStep::advance` drive them.

### Tokio

```rust
let driver = statengine::tokio::TokioMachine::spawn(machine);
let report = driver.send(Ev::Start).await?;
let report = driver.poll_timers().await?;
let machine = driver.shutdown().await?;
```

`TokioMachine::spawn_with_events(machine, receiver)` forwards activity events.
`StateActivities::state_do(state, |token| async move { ... })` registers a state
activity; add the activities value as a listener with `machine.add_listener(activities)`.
Activities are cancelled on state exit, stop, reset, or terminate. They do not
receive `&Ctx`; share state through your own handles.

`AsyncStateMachineService` wraps `StateMachineService` with a tokio mutex;
`AsyncDistributedService` wraps `DistributedService` and offers
`acquire_with_renewal`.

### Telemetry

```rust
machine.add_listener(statengine::otel::Telemetry::new());
```

The listener emits `tracing` events and spans and maintains `health()` counters.
`TraceContext::extract(&headers)` reads W3C `traceparent` / `tracestate`;
`inject(&mut headers)` writes them.

### Authorization

```rust
let authorizer = statengine::auth::AuthorizerBuilder::new()
    .event(|cx, event| allowed(cx, event))
    .transition(|cx, meta| allowed_transition(cx, meta))
    .build();
machine.with_authorizer(authorizer);
```

Missing predicates allow by default. Denied events report
`DeniedReason::AuthorizationDenied`; denied transitions report the same reason
for that region.

### SCXML and diagrams

```rust
let xml = statengine::scxml::to_scxml(&model, |s| format!("{s:?}"), |k| format!("{k:?}"));
let mermaid = statengine::scxml::to_mermaid(&model, |s| format!("{s:?}"), |k| format!("{k:?}"));
let dot = statengine::scxml::to_dot(&model, |s| format!("{s:?}"), |k| format!("{k:?}"));

let model = statengine::scxml::from_scxml::<Ctx, State, Ev, _, _>(
    &xml,
    |name| parse_state(name),
    |name| parse_event_key(name),
)?;
```

The importer supports a practical SCXML subset: states, parallel regions,
final, history, transitions, internal/local types, and timer event tokens
(`__after_<ms>ms`, `__every_<ms>ms`). Guards, actions, datamodel, script, and
eventless transitions are rejected.

### Submachines

```rust
let mut host = statengine::compose::SubmachineHost::<Ctx, State, Ev>::new();
host.enter(child_model, child_ctx)?;
host.forward(child_event)?;
host.poll_timers()?;
host.drain()?;
let child = host.exit();
```

`entry_point(parent_event, child_event)` and `exit_point(child_state,
parent_event)` route events automatically; `take_routed()` drains pending parent
events and `flush(action_ctx)` injects them into the parent RTC.

### Journal and replay

```rust
let mut journaled = JournaledMachine::new(machine, InMemoryJournal::<Ev>::new());
journaled.send(Ev::Start)?;
let entries = journaled.entries()?;

let outcome = replay_started(model, ctx, &mut journal)?;
```

`FileJournal` writes JSON Lines. `TimerJournal` / `FileTimerJournal` record timer
transitions when `JournaledMachine::poll_timers` is used.

### Distributed

```rust
let ensemble = InMemoryEnsemble::<Ctx, State, Ev>::new(MemberId::new("node-a"));
let mut service = DistributedService::new(factory, ensemble, Duration::from_secs(30));
let lease = service.acquire(MachineId::new("order-42"), ctx)?;
lease.send(Ev::Start)?;
service.renew(&id)?;
service.release(&id, true)?;
```

`RedisEnsemble::connect(member, url, prefix)` and
`EtcdEnsemble::connect(member, endpoint, prefix)` provide shared leases,
snapshots, and broadcasts. The distributed service attaches a CommitHook
`EnsemblePersister`; only the lease holder can acquire the machine.

### Typestate

```rust
use statengine::typestate::{TypedMachine, state_tag};

state_tag!(IdleTag => State, Idle);
state_tag!(RunningTag => State, Running);

let machine = TypedMachine::<Ctx, State, Ev, IdleTag>::started(model, ctx)?;
let (machine, report) = machine.fire::<RunningTag>(Ev::Start)?;
assert_eq!(machine.state(), Some(&State::Running));
```

The runtime enum remains the source of truth; tags add compile-time call-site
discipline for root-region state changes.

## 7. Errors

| Type | Variants |
|---|---|
| `BuildError<S>` | `issues()` exposes every `ModelIssue` |
| `SendError` | `NotRunning`, `Terminated`, `EventQueueFull`, `InternalInvariant` |
| `StartError` | `AlreadyRunning`, `Terminated`, `Action(ActionError)` |
| `RestoreError` | `FormatVersion`, `ModelFingerprint` |
| `PersistError` | `RevisionConflict`, `NotConfigured`, `Backend` |
| `ServiceError` | `NotFound`, `AlreadyExists`, `Persist`, `Restore`, `Start` |
| `ModelReplaceError<S>` | `InactiveState`, `UnknownRegion`, `UnknownHistoryState`, `UnknownHistoryRegion` |
| `FactoryError` | `PersistenceNotConfigured`, `Restore`, `Start` |
| `DriverError` | `Disconnected`, `Machine(SendError)` |
| `HostError` | `NotActive`, `AlreadyActive`, `Start`, `Send` |
| `JournalError` / `JournaledError` / `ReplayError` | Backend, send, start, and action failures |
| `EnsembleError` | `Backend`, `RevisionConflict` |
| `DistributedError` | Lease, hold, ensemble, persist, restore, start, send, backend |

`ActionError` exposes `phase()`, `transition()`, `message()`, and
`source_error()`.

## 8. `no_std`

```toml
statengine = { version = "0.0.1", default-features = false, features = ["no_std", "macros"] }
```

Available in `no_std + alloc`: core model/builder/runtime, events, timers,
persistence traits, and `MachineFactory` clock-taking builds. Not available:
`StdClock`, default constructors, and the service layer. Implement `Clock`
yourself and use `new_with_clock`, `uninitialized_with_clock`,
`restore_with_clock`, or `MachineFactory::build_with_clock`.

## 9. Building documentation

```sh
cargo doc -p statengine --all-features --no-deps --open
```

API documentation is English; this guide has a Chinese translation. The
underlying `statengine-*` crates are implementation details and are not meant to
be consumed directly.
