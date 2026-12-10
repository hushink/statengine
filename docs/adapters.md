# statengine adapter cookbook

Each section shows the feature flag, prerequisites, and a minimal working
pattern. The [API guide](api.md) documents the full types.

- [README](../README.md)
- [Usage guide](guide.md)
- [中文适配器手册](adapters.zh-CN.md)

## Test harness (`test`)

```toml
statengine = { version = "0.0.1", features = ["test"] }
```

```rust
use std::time::Duration;
use statengine::test::{PlanStep, TestHarness, TestPlan};

let mut harness = TestHarness::new(model, Ctx::default());
harness.send(Ev::Pay { amount: 100 })?;
harness.advance(Duration::from_secs(30))?;
harness.assert_state(&State::Shipped);

let report = harness.advance(Duration::from_secs(1))?;
assert!(report.timers().ensure_ok().is_ok());
```

`advance` moves the virtual clock, polls timers, and drains follow-ups.
`TestPlan` shares one clock across named machines:

```rust
let mut plan = TestPlan::new();
plan.add("primary", model, Ctx::default());
plan.add_uninitialized("worker", model, Ctx::default());
let report = plan.run([
    PlanStep::send("primary", Ev::Pay { amount: 100 }),
    PlanStep::advance(Duration::from_secs(30)),
])?;
```

Prerequisites: none. `trybuild` and `proptest` re-exports need
`test-trybuild` / `test-proptest`.

## Tokio (`tokio`)

```toml
statengine = { version = "0.0.1", features = ["tokio"] }
```

The driver owns the machine and serializes sends and timer wakeups:

```rust
let driver = statengine::tokio::TokioMachine::spawn(machine);
let report = driver.send(Ev::Pay { amount: 100 }).await?;
let report = driver.poll_timers().await?;
let machine = driver.shutdown().await?;
```

`DriverError::Machine(SendError)` reports fatal sends;
`DriverError::Disconnected` means the driver task is gone.

Feed activity events back through an `mpsc` channel:

```rust
let (tx, rx) = tokio::sync::mpsc::channel(64);
let driver = statengine::tokio::TokioMachine::spawn_with_events(machine, rx);
```

State activities:

```rust
let mut activities = statengine::tokio::StateActivities::<State, Ev>::new();
activities.state_do(State::Paid, |token| async move {
    tokio::select! {
        _ = token.cancelled() => {}
        _ = tokio::time::sleep(std::time::Duration::from_secs(30)) => {
            let _ = tx.send(Ev::Ship).await;
        }
    }
});
machine.add_listener(activities);
```

Activities start on entry and are cancelled on exit, stop, reset, or terminate.
They do not receive `&Ctx`; capture `Arc`/`mpsc::Sender` yourself.

Async service wrappers:

```rust
let service = statengine::tokio::AsyncStateMachineService::new(
    statengine::StateMachineService::new(factory, persister),
);
let lease = service.acquire(MachineId::new("order-1")).await?;
lease.send(Ev::Ship).await?;
service.release(lease, true).await?;
```

Prerequisites: a tokio runtime. Long actions block the runtime; move work into
activities.

## Telemetry (`otel`)

```toml
statengine = { version = "0.0.1", features = ["otel"] }
```

```rust
use statengine::otel::{Telemetry, TraceContext};

let telemetry = Telemetry::new();
machine.add_listener(telemetry.clone());

let health = telemetry.health();
println!("accepted={} failed={}", health.events_accepted, health.action_failures);
```

The listener emits `tracing` events and a `statengine.transition` span. State
enter/exit events are nested inside the active transition span. Attach an
OpenTelemetry subscriber to export spans.

W3C trace context:

```rust
let context = TraceContext::parse_traceparent(
    "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01",
)?;
let mut headers = statengine::HeaderMap::new();
context.inject(&mut headers);

if let Some(parent) = TraceContext::extract(&headers) {
    println!("{}", parent.trace_id_hex());
}
```

The transition span reads `traceparent` / `tracestate` from `TransitionMeta::headers`.

## Authorization (`auth`)

```toml
statengine = { version = "0.0.1", features = ["auth"] }
```

```rust
use statengine::auth::AuthorizerBuilder;

let authorizer = AuthorizerBuilder::new()
    .event(|cx, event| cx.can_send(event))
    .transition(|cx, meta| cx.can_take(meta))
    .build();

let machine = machine.with_authorizer(authorizer);
```

Missing predicates allow. A denied event reports
`DeniedReason::AuthorizationDenied`; a denied transition reports the same reason
for that region and does not fall back to another candidate in the same region.

## SCXML and diagrams (`scxml`)

```toml
statengine = { version = "0.0.1", features = ["scxml"] }
```

```rust
use statengine::scxml::{from_scxml, to_dot, to_mermaid, to_scxml};

let xml = to_scxml(&model, |s| format!("{s:?}"), |k| format!("{k:?}"));
let mermaid = to_mermaid(&model, |s| format!("{s:?}"), |k| format!("{k:?}"));
let dot = to_dot(&model, |s| format!("{s:?}"), |k| format!("{k:?}"));

let imported = from_scxml::<Ctx, State, Ev, _, _>(
    &xml,
    |name| parse_state(name),
    |name| parse_event_key(name),
)?;
```

The importer supports states, parallel regions, final, history, transitions,
`type="internal"`, and timer tokens `__after_<ms>ms` / `__every_<ms>ms`. Guards,
actions, datamodel, script, eventless transitions, and DOCTYPE are rejected.
Choice/junction/fork/join export as placeholder states and do not round-trip
faithfully.

## Submachines (`compose`)

```toml
statengine = { version = "0.0.1", features = ["compose"] }
```

```rust
use statengine::compose::SubmachineHost;

let mut host = SubmachineHost::<ParentCtx, ParentState, ParentEv, ChildEv>::new();
host.entry_point(ParentEv::StartChild, ChildEv::Start);
host.exit_point(ChildState::Done, ParentEv::ChildFinished);

host.enter(child_model, child_ctx)?;
host.forward_parent(&ParentEv::StartChild)?; // routed through entry_point
host.forward(ChildEv::Tick)?;                // direct child event
host.poll_timers()?;
host.drain()?;

for event in host.take_routed() {
    // enqueue or flush into the parent machine from a parent action
}
let child = host.exit();
```

`forward_parent` returns `Ok(None)` when no entry point matches and
`HostError::NotActive` when a match exists but the child is not running.
Exit points fire once per visit to the child state.

## Journal and replay (`journal`)

```toml
statengine = { version = "0.0.1", features = ["journal", "serde"] }
```

```rust
use statengine::journal::{FileTimerJournal, InMemoryJournal, JournaledMachine};

let mut journaled = JournaledMachine::new(machine, InMemoryJournal::<Ev>::new());
journaled.send(Ev::Pay { amount: 100 })?;
let entries = journaled.entries()?;
```

File backends:

```rust
let journal = statengine::journal::FileJournal::<Ev>::new("events.jsonl");
let timer_journal = FileTimerJournal::<State>::new("timers.jsonl");
let mut journaled = JournaledMachine::new(machine, journal)
    .with_timer_journal(timer_journal);
journaled.poll_timers()?;
```

Replay:

```rust
let outcome = statengine::journal::replay_started(model, ctx, &mut journal)?;
println!("replayed={}", outcome.events_replayed());
```

Only explicit `send` calls are journaled. Timer records are written only when
`JournaledMachine::poll_timers` is used; `replay_started` does not replay timer
records.

## Distributed coordination (`distributed`)

```toml
statengine = { version = "0.0.1", features = ["distributed-redis"] }
# or ["distributed-etcd"], or just ["distributed"] for InMemoryEnsemble
```

Synchronous service:

```rust
use statengine::distributed::{
    DistributedService, EtcdEnsemble, InMemoryEnsemble, MemberId, RedisEnsemble,
};

let ensemble = InMemoryEnsemble::<Ctx, State, Ev>::new(MemberId::new("node-a"));
let mut service = DistributedService::new(factory, ensemble, Duration::from_secs(30));

let lease = service.acquire(MachineId::new("order-1"), ctx)?;
lease.send(Ev::Pay { amount: 100 })?;
service.renew(&MachineId::new("order-1"))?;
service.release(&MachineId::new("order-1"), true)?;
```

Remote ensembles:

```rust
let redis = RedisEnsemble::<Ctx, State, Ev>::connect(
    MemberId::new("node-a"),
    "redis://127.0.0.1:6379",
    "statengine",
)?;
let etcd = EtcdEnsemble::<Ctx, State, Ev>::connect(
    MemberId::new("node-a"),
    "http://127.0.0.1:2379",
    "statengine",
)?;
```

`RedisEnsemble` uses `SET NX PX` plus Lua compare-and-swap; `EtcdEnsemble` uses
etcd leases and transactions over the v3 HTTP/JSON gateway. Both store snapshots
with optimistic revisions and deliver broadcasts once per member cursor.

Async wrapper:

```rust
let service = statengine::tokio::AsyncDistributedService::new(distributed_service);
let lease = service
    .acquire_with_renewal(MachineId::new("order-1"), ctx, Duration::from_secs(10))
    .await?;
lease.send(Ev::Pay { amount: 100 }).await?;
service.release(&MachineId::new("order-1"), true).await?;
```

The lease holder is the only member allowed to acquire the machine. A failed
renew removes the machine from the local service.

## Snapshot persistence backends

```toml
statengine = { version = "0.0.1", features = ["persist-redb"] }
# persist-redis, persist-mysql, persist-postgres, persist-mongodb, serde
```

| Backend | Constructor |
|---|---|
| JSON files (`serde`) | `statengine::serde::FilePersister::new(path)` |
| redb | `statengine::persist_redb::RedbPersister::open(path)` |
| Redis | `statengine::persist_redis::RedisPersister::connect(url, prefix)` |
| MySQL | `statengine::persist_mysql::MysqlPersister::connect(url)` |
| PostgreSQL | `statengine::persist_postgres::PostgresPersister::connect(url)` |
| MongoDB | `statengine::persist_mongodb::MongoPersister::connect(url)` |

```rust
let persister = statengine::persist_redb::RedbPersister::<Ctx, State, Ev>::open("orders.redb")?;
let mut machine = machine.with_persistence(
    MachineId::new("order-1"),
    persister,
    PersistenceMode::CommitHook,
);
```

All backends implement the same `Persister` contract: `save` advances
`revision + 1`, stale revisions fail with `RevisionConflict`, and `delete` is
idempotent. MySQL/PostgreSQL/MongoDB create their table/collection on connect;
Redis keys are namespaced by the supplied prefix. Provision credentials and
database names via the URL.

## Typestate (`typestate`)

```toml
statengine = { version = "0.0.1", features = ["typestate"] }
```

```rust
use statengine::typestate::{TypedMachine, state_tag};

state_tag!(DraftTag => State, Draft);
state_tag!(PaidTag => State, Paid);

let machine = TypedMachine::<Ctx, State, Ev, DraftTag>::started(model, ctx)?;
let (machine, report) = machine.fire::<PaidTag>(Ev::Pay { amount: 100 })?;
assert_eq!(machine.state(), Some(&State::Paid));
```

`fire` requires the event to land in the declared next tag. `send` requires the
root state to stay unchanged (internal/self transitions). `FacadeError` returns
the machine and report so callers can recover. Tags track the root region only.

## Feature summary

| Feature | Prerequisites |
|---|---|
| `test` | none |
| `tokio` | tokio runtime |
| `otel` | a tracing subscriber for export |
| `auth` | none |
| `scxml` | none |
| `compose` | none |
| `journal` | `serde` for file backends |
| `distributed` | none (in-memory) |
| `distributed-redis` | Redis server |
| `distributed-etcd` | etcd v3 server |
| `persist-redb` | local file system |
| `persist-redis` | Redis server |
| `persist-mysql` | MySQL server |
| `persist-postgres` | PostgreSQL server |
| `persist-mongodb` | MongoDB server |
| `typestate` | none |
