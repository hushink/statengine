# statengine usage guide

This guide takes you from an empty model to a running, persisted machine. It is
task-oriented; the [API guide](api.md) is the reference, and the
[adapter cookbook](adapters.md) covers individual integrations.

- [README](../README.md)
- [API guide](api.md)
- [中文使用指南](guide.zh-CN.md)

## 1. What you build

Three values do most of the work:

- `CompiledModel<Ctx, S, E>`: an immutable, validated statechart.
- `StateMachine<Ctx, S, E>`: one running machine that owns its context.
- `MachineFactory<Ctx, S, E>`: a reusable builder that shares the compiled model
  and applies default clocks, listeners, interceptors, persisters, and timer
  policies.

Adapters (tokio, telemetry, persistence, SCXML, distribution) sit around the
synchronous core. The core never performs I/O.

## 2. Setup

```toml
[dependencies]
statengine = "0.0.1"
```

The defaults are `std` and `macros`. Add features for the adapters you use:

```toml
statengine = { version = "0.0.1", features = ["serde", "tokio"] }
```

## 3. A workflow you can run

The repository contains a complete example covering guards, actions, a timer,
and `CommitHook` persistence:

```sh
cargo run -p statengine --example workflow
```

Expected output:

```text
paid=100 state=Shipped revision=2
```

The model:

```rust
let model = CompiledModel::<Ctx, State, Ev>::builder()
    .initial(State::Created)
    .state(State::Created, |state| {
        state
            .on(Key::Pay)
            .guard(|_, meta| matches!(meta.meta.event, Some(Ev::Pay { amount }) if *amount > 0))
            .action(|cx, meta| {
                if let Some(Ev::Pay { amount }) = meta.meta.event {
                    cx.paid += amount;
                }
                Ok(())
            })
            .to(State::Paid);
        state.on(Key::Cancel).to(State::Cancelled);
    })
    .state(State::Paid, |state| {
        state.after(Duration::from_secs(30)).to(State::Shipped);
        state.on(Key::Ship).to(State::Shipped);
        state.on(Key::Cancel).to(State::Cancelled);
    })
    .state(State::Shipped, |_| {})
    .state(State::Cancelled, |_| {})
    .build()?;
```

`GuardCtx` and `ActionCtx` both expose `meta`; `meta.event` is `Option<&E>`.
Actions mutate the user context and return `Result<(), ActionError>`.

## 4. Drive the machine

```rust
let mut machine = StateMachine::new(model, Ctx::default());
machine.send(Ev::Pay { amount: 100 })?;
assert_eq!(machine.current_state(), Some(&State::Paid));
```

`send` runs one event to completion, including follow-up events enqueued by
actions. Check the report when actions are fallible:

```rust
let report = machine.send(Ev::Pay { amount: 100 })?;
report.ensure_ok()?;
```

Policies decide what a failed action means:

```rust
use statengine::ActionFailurePolicy;

let machine = machine.with_action_failure_policy(ActionFailurePolicy::Abort); // default
```

`Abort` keeps the source configuration. `FailForward` commits the target
configuration but still reports the failure.

## 5. Timers

`after(d)` fires once; `every(d)` re-arms while the source state is active.

```rust
let machine = StateMachine::new(model, Ctx::default()).with_clock(clock);
machine.poll_timers()?;
```

The engine does not sleep or poll on its own. Provide a `Clock`:

- `StdClock` (default) uses `std::time::Instant`.
- `TestHarness` / `VirtualClock` advances time explicitly.
- `TokioMachine` polls automatically inside the driver task.

`TimerPolicy` controls missed periods:

```rust
machine = machine.with_timer_policy(TimerPolicy::CatchUp);
```

`SkipMissed` (default) re-arms from the current time. `CatchUp` re-arms from the
previous deadline, so missed periods fire on subsequent `poll_timers` calls.

## 6. Lifecycle

```rust
let mut machine = StateMachine::uninitialized(model, ctx);
machine.start()?;     // runs the model's initial_action, then entry actions
machine.stop();       // pauses; timers are suspended
machine.start()?;     // resumes; initial_action does not run again
machine.reset();      // clears runtime state; back to Uninitialized
```

Use `uninitialized` + `start()` when initial actions or explicit lifecycle
matter. `StateMachine::new` starts immediately and does not run the initial
action. `reset_with(new_ctx)` replaces the context while resetting.

## 7. Persistence

Attach a persister and choose a mode:

```rust
use statengine::{InMemoryPersister, MachineId, PersistenceMode};

let mut machine = StateMachine::new(model, ctx).with_persistence(
    MachineId::new("order-1"),
    InMemoryPersister::<Ctx, State, Ev>::new(),
    PersistenceMode::CommitHook,
);
machine.send(Ev::Pay { amount: 100 })?;
```

`CommitHook` saves after successful actions and before the configuration
commits. A failed save aborts the transition. `Manual` mode only saves when you
call `machine.save()`.

Snapshots contain the lifecycle, configuration, history, deferred events,
context, timers, and queue capacities. Restore validates the format version and
model fingerprint:

```rust
let snapshot = machine.snapshot(MachineId::new("order-1"));
let restored = StateMachine::restore(model, snapshot)?;
```

Production backends:

| Backend | Feature | Setup |
|---|---|---|
| JSON files | `serde` | `FilePersister::new(path)` |
| redb | `persist-redb` | `RedbPersister::open(path)` |
| Redis | `persist-redis` | `RedisPersister::connect(url, prefix)` |
| MySQL | `persist-mysql` | `MysqlPersister::connect(url)` |
| PostgreSQL | `persist-postgres` | `PostgresPersister::connect(url)` |
| MongoDB | `persist-mongodb` | `MongoPersister::connect(url)` |

For factories and services, see `MachineFactory::with_default_persistence`,
`MachineFactory::build_started_persistent`, and `StateMachineService`.

## 8. Test the workflow

`TestHarness` pairs a machine with a virtual clock:

```rust
use statengine::test::TestHarness;

let mut harness = TestHarness::new(model, Ctx::default());
harness.send(Ev::Pay { amount: 100 })?;
harness.advance(Duration::from_secs(30))?;
harness.assert_state(&State::Shipped);
```

`advance` advances the clock, polls timers, and drains follow-up events.
`assert_active`, `assert_inactive`, `assert_lifecycle`, and `assert_snapshot`
cover the rest of the runtime state.

`TestPlan` drives several machines on one shared clock:

```rust
let mut plan = TestPlan::new();
plan.add("primary", model, Ctx::default());
plan.add("worker", model, Ctx::default());
plan.run([
    PlanStep::send("primary", Ev::Pay { amount: 100 }),
    PlanStep::advance(Duration::from_secs(30)),
])?;
```

## 9. Hierarchy, regions, and pseudostates

Simple states are enough until they are not. The builder adds composites and
regions:

```rust
let model = CompiledModel::<Ctx, State, Ev>::builder()
    .initial(State::Created)
    .state(State::Created, |s| { s.on(Key::Start).to(State::Fulfilling); })
    .composite(State::Fulfilling, |c| {
        c.on(Key::Cancel).to(State::Cancelled);
        c.region("shipping", |r| {
            r.initial(State::Packing);
            r.state(State::Packing, |s| { s.on(Key::Pack).to(State::Ready); });
            r.state(State::Ready, |_| {});
        });
        c.region("billing", |r| {
            r.initial(State::Charging);
            r.state(State::Charging, |s| { s.on(Key::Charge).to(State::Charged); });
            r.state(State::Charged, |_| {});
        });
    })
    .state(State::Cancelled, |_| {})
    .build()?;
```

The engine computes the LCA, runs exit actions inner-to-outer, the transition
action, then entry actions outer-to-inner. Child states win conflicts by default;
switch with `TransitionConflictPolicy::Parent`.

Choice/junction, fork/join, terminate, and history are available on the same
builder. The [API guide](api.md#2-building-a-model) lists every configuration
method.

## 10. Tokio and activities

With the `tokio` feature, the driver owns the machine and serializes commands
and timer wakeups:

```rust
let driver = statengine::tokio::TokioMachine::spawn(machine);
driver.send(Ev::Pay { amount: 100 }).await?;
let machine = driver.shutdown().await?;
```

Long-running work belongs in state activities, not in actions:

```rust
let mut activities = statengine::tokio::StateActivities::<State, Ev>::new();
activities.state_do(State::Paid, |token| async move {
    tokio::select! {
        _ = token.cancelled() => {}
        _ = tokio::time::sleep(Duration::from_secs(30)) => {}
    }
});
machine.add_listener(activities);
```

Activities are cancelled on state exit, stop, reset, or terminate. To feed events
back, construct an `mpsc` channel and start the driver with
`TokioMachine::spawn_with_events`.

## 11. Choose the next adapter

| Need | Feature | Guide |
|---|---|---|
| Reproducible tests | `test` | `TestHarness`, `TestPlan` |
| Async runtime | `tokio` | driver, async service, activities |
| Metrics and tracing | `otel` | `Telemetry`, `TraceContext` |
| Authorization | `auth` | `AuthorizerBuilder` |
| Diagrams / interchange | `scxml` | SCXML, Mermaid, DOT |
| Child machines | `compose` | `SubmachineHost` |
| Audit/replay | `journal` | `JournaledMachine`, `replay_started` |
| Multi-node leases | `distributed` | `DistributedService`, Redis/etcd ensembles |
| Typestate call sites | `typestate` | `TypedMachine` |

The [adapter cookbook](adapters.md) has a complete usage section for each.

## 12. Next steps

- [API reference](api.md) for every type, report, and error.
- [Adapter cookbook](adapters.md) for integration-specific code.
- Rustdoc: `cargo doc -p statengine --all-features --no-deps --open`.
- Runnable examples: `cargo run -p statengine --example quickstart`,
  `cargo run -p statengine --example chart`,
  `cargo run -p statengine --example workflow`.
