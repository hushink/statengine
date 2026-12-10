# statengine

`statengine` is a typed, deterministic state machine library for Rust services, with transactional persistence and first-class operational adapters.

[![License: Apache-2.0](https://img.shields.io/badge/license-Apache--2.0-blue.svg)](https://github.com/hushink/statengine/blob/master/LICENSE)
[![MSRV: 1.95](https://img.shields.io/badge/MSRV-1.95-blue.svg)](#compatibility)

> Pre-1.0. The API may change between minor releases; semver is followed.

[中文 README](https://github.com/hushink/statengine/blob/master/README.zh-CN.md) · [API guide](https://github.com/hushink/statengine/blob/master/docs/api.md)

## Why statengine

- **Typed by construction.** States and events are Rust enums. The builder reports every model issue at once, and `statemachine!` rejects structural mistakes at compile time.
- **Deterministic core.** Synchronous, I/O-free run-to-completion. Timers use an injectable `Clock`, and `TestHarness` gives you reproducible tests.
- **Real statechart semantics.** Hierarchy, orthogonal regions, LCA, external/internal/local/self transitions, choice/junction/fork/join/terminate, and shallow/deep history.
- **Persistence as a commit point.** `CommitHook` writes a snapshot before the configuration commits; optimistic revisions and `Persister` backends keep multiple nodes honest.
- **Operational adapters.** Tokio driver and state activities, tracing/metrics/health, W3C trace context, SCXML interchange, submachine composition, event journal/replay, lease-based distribution, and a typestate facade.

## Install

Depend on the `statengine` facade. The `statengine-*` crates are implementation details.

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

From a checkout of this repository, the same example runs with:

```sh
cargo run -p statengine --example quickstart
```

Next: [build a model with the chart macro](#chart-macro), or read the [API guide](https://github.com/hushink/statengine/blob/master/docs/api.md).

## Chart macro

With the default `macros` feature, the same flat chart can be declared with `statemachine!`. The macro expands to builder calls and returns a `CompiledModel`.

```rust
use statengine::{CompiledModel, Event};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum State {
    Idle,
    Running,
}

#[derive(Clone, Debug, PartialEq, Eq, statengine::Event)]
enum Ev {
    Start,
    Stop,
}

#[derive(Clone, Debug, Default)]
struct Ctx;

fn model() -> CompiledModel<Ctx, State, Ev> {
    statengine::statemachine! {
        context: Ctx,
        state: State,
        event: Ev,
        initial: State::Idle,
        states: {
            State::Idle => {
                on EvKey::Start => State::Running,
            },
            State::Running => {
                on EvKey::Stop => State::Idle,
            },
        },
    }
}
```

`statemachine!` covers flat states, internal/external transitions, guards, actions, `on_error`, `entry`/`exit`, `defer`, and `initial_action`. Use the builder for hierarchy, regions, pseudostates, and timers; it is always the escape hatch.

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

## Persistence in one page

Attach a persister and choose a mode. `CommitHook` saves after successful actions but before the configuration is committed, so a failed save aborts the transition.

```rust
use statengine::{InMemoryPersister, MachineId, PersistenceMode};

let mut machine = machine.with_persistence(
    MachineId::new("order-42"),
    InMemoryPersister::<(), State, Ev>::new(),
    PersistenceMode::CommitHook,
);
machine.send(Ev::Start).expect("send succeeds");
```

`MachineFactory` shares one compiled model and carries default clocks, listeners, interceptors, persisters, and timer policies. `StateMachineService` adds lease-based acquire/release by machine id. Built-in backends: in-memory, JSON files, redb, Redis, MySQL, PostgreSQL, and MongoDB.

Full contracts, error types, and adapter APIs are in the [API guide](https://github.com/hushink/statengine/blob/master/docs/api.md).

## `no_std`

The core engine builds without `std` (it still needs `alloc`):

```toml
statengine = { version = "0", default-features = false, features = ["no_std", "macros"] }
```

In `no_std` builds there is no default clock, no `StateMachine::new` / `uninitialized` / `restore`, and no service layer. Provide a `Clock` implementation and use the clock-taking constructors: `new_with_clock`, `uninitialized_with_clock`, `restore_with_clock`, `MachineFactory::build_with_clock`. `Instant` becomes a monotonic, `Duration`-based type supplied by your clock.

## Compatibility

- Rust 2024 edition; MSRV 1.95.
- Core builds on stable `std` and on `no_std + alloc`.
- CI runs tests on Linux, Windows, and macOS, with a Miri job for the core crate.

## Documentation

- [Documentation index](https://github.com/hushink/statengine/blob/master/docs/README.md)
- [Usage guide (English)](https://github.com/hushink/statengine/blob/master/docs/guide.md)
- [API reference (English)](https://github.com/hushink/statengine/blob/master/docs/api.md)
- [Adapter cookbook (English)](https://github.com/hushink/statengine/blob/master/docs/adapters.md)
- [使用指南（中文）](https://github.com/hushink/statengine/blob/master/docs/guide.zh-CN.md)
- [API 指南（中文）](https://github.com/hushink/statengine/blob/master/docs/api.zh-CN.md)
- [适配器手册（中文）](https://github.com/hushink/statengine/blob/master/docs/adapters.zh-CN.md)
- Rustdoc: `cargo doc -p statengine --all-features --no-deps --open`
- Design baseline and milestone log: [AGENTS.md](https://github.com/hushink/statengine/blob/master/AGENTS.md)

## Development

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo test -p statengine --all-features
cargo check -p statengine-core --no-default-features --features no_std
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps
cargo bench -p statengine-core --bench simple_transition
```

The flat-path benchmarks target sub-microsecond external transitions. After warm-up, a flat external transition is allocation free within the inline capacities.

## License

Apache-2.0. See [LICENSE](https://github.com/hushink/statengine/blob/master/LICENSE).
