# statengine

`statengine` is a typed, deterministic state machine library for Rust services, with transactional persistence and first-class operational adapters.

[![License: Apache-2.0](https://img.shields.io/badge/license-Apache--2.0-blue.svg)](https://github.com/hushink/statengine/blob/master/LICENSE)
[![MSRV: 1.95](https://img.shields.io/badge/MSRV-1.95-blue.svg)](#compatibility)

> Pre-1.0. The API may change between minor releases; semver is followed.

This is the published facade crate. The `statengine-*` crates are implementation details.

[中文 README](https://github.com/hushink/statengine/blob/master/README.zh-CN.md) ·
[API guide](https://github.com/hushink/statengine/blob/master/docs/api.md) ·
[Repository](https://github.com/hushink/statengine)

## Why statengine

- **Typed by construction.** States and events are Rust enums. The builder reports every model issue at once, and `statemachine!` rejects structural mistakes at compile time.
- **Deterministic core.** Synchronous, I/O-free run-to-completion. Timers use an injectable `Clock`, and `TestHarness` gives you reproducible tests.
- **Real statechart semantics.** Hierarchy, orthogonal regions, LCA, external/internal/local/self transitions, choice/junction/fork/join/terminate, and shallow/deep history.
- **Persistence as a commit point.** `CommitHook` writes a snapshot before the configuration commits; optimistic revisions and `Persister` backends keep multiple nodes honest.
- **Operational adapters.** Tokio driver and state activities, tracing/metrics/health, W3C trace context, SCXML interchange, submachine composition, event journal/replay, lease-based distribution, and a typestate facade.

## Install

```toml
[dependencies]
statengine = { version = "0", features = ["serde", "tokio"] }
```

The default features are `std` and `macros`. Enable adapters only when you need them; `full` turns on everything except the `test-trybuild` and `test-proptest` extras.

The `0` requirement matches every pre-1.0 release, so this snippet stays valid across releases; `cargo add statengine` selects the latest compatible version.

## Quickstart

```rust
use statengine::{CompiledModel, Event, StateMachine};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum State {
    Idle,
    Running,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Ev {
    Start,
    Stop,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum EvKey {
    Start,
    Stop,
}

impl Event for Ev {
    type Key = EvKey;

    fn key(&self) -> EvKey {
        match self {
            Self::Start => EvKey::Start,
            Self::Stop => EvKey::Stop,
        }
    }
}

fn model() -> CompiledModel<(), State, Ev> {
    CompiledModel::<(), State, Ev>::builder()
        .initial(State::Idle)
        .state(State::Idle, |state| {
            state.on(EvKey::Start).to(State::Running);
        })
        .state(State::Running, |state| {
            state.on(EvKey::Stop).to(State::Idle);
        })
        .build()
        .expect("model is valid")
}

fn main() {
    let mut machine = StateMachine::new(model(), ());
    machine.send(Ev::Start).expect("send succeeds");
    println!("{:?}", machine.current_state().expect("state"));

    machine.send(Ev::Stop).expect("send succeeds");
    assert_eq!(machine.current_state(), Some(&State::Idle));
}
```

Expected output:

```text
Running
```

With the default `macros` feature the same chart can be declared with `statemachine!`; see the [API guide](https://github.com/hushink/statengine/blob/master/docs/api.md) and the runnable examples in the repository.

## Features

| Feature | Default | Enables |
|---|---|---|
| `std` | yes | standard clock, default constructors, service layer |
| `no_std` | no | `no_std` + `alloc` core (needs `hashbrown`); disable default features |
| `macros` | yes | `statemachine!` chart macro, `#[derive(Event)]` |
| `serde` | no | snapshot serialization, `FilePersister`, `ExtendedState` |
| `test` | no | `TestHarness`, `TestPlan`, virtual clock |
| `test-trybuild` | no | `test` + `trybuild` re-export |
| `test-proptest` | no | `test` + `proptest` re-export |
| `tokio` | no | timer driver, async service, async activities |
| `otel` | no | tracing metrics, health, W3C trace context |
| `auth` | no | authorizer hooks |
| `scxml` | no | SCXML / Mermaid / DOT import and export |
| `compose` | no | runtime submachine hosting |
| `journal` | no | event journal and replay |
| `distributed` | no | ensembles, leases, distributed service |
| `distributed-redis` | no | `distributed` + `RedisEnsemble` |
| `distributed-etcd` | no | `distributed` + `EtcdEnsemble` |
| `persist-redb` | no | embedded redb snapshot persistence |
| `persist-redis` | no | Redis snapshot persistence |
| `persist-mysql` | no | MySQL snapshot persistence |
| `persist-postgres` | no | PostgreSQL snapshot persistence |
| `persist-mongodb` | no | MongoDB snapshot persistence |
| `typestate` | no | typestate facade |
| `full` | no | all of the above (except `test-trybuild` / `test-proptest`) |

The core API is re-exported at the crate root. Optional crates are exposed as same-named modules, for example `statengine::tokio::TokioMachine`, `statengine::serde::FilePersister`, or `statengine::distributed::EtcdEnsemble`.

## Persistence

```rust
use statengine::{InMemoryPersister, MachineId, PersistenceMode};

let mut machine = machine.with_persistence(
    MachineId::new("order-42"),
    InMemoryPersister::<(), State, Ev>::new(),
    PersistenceMode::CommitHook,
);
machine.send(Ev::Start).expect("send succeeds");
```

`CommitHook` saves after successful actions but before the configuration is committed, so a failed save aborts the transition. `MachineFactory` shares one compiled model and carries default clocks, listeners, interceptors, persisters, and timer policies. Built-in backends: in-memory, JSON files, redb, Redis, MySQL, PostgreSQL, and MongoDB.

## `no_std`

```toml
statengine = { version = "0", default-features = false, features = ["no_std", "macros"] }
```

In `no_std` builds there is no default clock, no `StateMachine::new` / `uninitialized` / `restore`, and no service layer. Provide a `Clock` implementation and use the clock-taking constructors: `new_with_clock`, `uninitialized_with_clock`, `restore_with_clock`, `MachineFactory::build_with_clock`.

## Compatibility

- Rust 2024 edition; MSRV 1.95.
- Core builds on stable `std` and on `no_std + alloc`.
- Tests run on Linux, Windows, and macOS; a Miri job covers the core crate.

## Documentation

- [Documentation index](https://github.com/hushink/statengine/blob/master/docs/README.md)
- [Usage guide](https://github.com/hushink/statengine/blob/master/docs/guide.md)
- [API reference](https://github.com/hushink/statengine/blob/master/docs/api.md)
- [Adapter cookbook](https://github.com/hushink/statengine/blob/master/docs/adapters.md)
- [中文文档](https://github.com/hushink/statengine/blob/master/docs/README.zh-CN.md)
- [Repository README](https://github.com/hushink/statengine/blob/master/README.md)
- Rustdoc: `cargo doc -p statengine --all-features --no-deps --open`

## License

Apache-2.0. See [LICENSE](https://github.com/hushink/statengine/blob/master/LICENSE).
