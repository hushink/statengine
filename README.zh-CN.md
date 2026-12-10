# statengine

`statengine` 是面向 Rust 服务的类型安全、确定性状态机库，提供事务型持久化与完整的运维适配器。

[![License: Apache-2.0](https://img.shields.io/badge/license-Apache--2.0-blue.svg)](https://github.com/hushink/statengine/blob/master/LICENSE)
[![MSRV: 1.95](https://img.shields.io/badge/MSRV-1.95-blue.svg)](#兼容性)

> pre-1.0：API 可能在次版本间调整；仍遵守 semver。

[English README](https://github.com/hushink/statengine/blob/master/README.md) · [API 指南](https://github.com/hushink/statengine/blob/master/docs/api.zh-CN.md)

## 为什么选择 statengine

- **类型安全**：状态与事件都是 Rust 枚举。builder 一次性返回全部模型问题，`statemachine!` 在编译期拒绝结构性错误。
- **确定性内核**：同步、无 I/O 的 run-to-completion；timer 使用可注入的 `Clock`，`TestHarness` 让测试可复现。
- **完整状态图语义**：层级、正交区域、LCA、external/internal/local/self 转移、choice/junction/fork/join/terminate、shallow/deep history。
- **持久化即提交点**：`CommitHook` 在配置提交前写快照；乐观 revision 与 `Persister` 后端保证多节点一致。
- **运维适配器**：tokio driver 与状态活动、tracing/metrics/health、W3C trace context、SCXML 互转、submachine 组合、事件日志/replay、租约式分布式服务、typestate 门面。

## 安装

请依赖 `statengine` 门面包；`statengine-*` 是实现细节。

```toml
[dependencies]
statengine = { version = "0", features = ["serde", "tokio"] }
```

默认 feature 为 `std` 与 `macros`。按需启用适配器；`full` 会启用除 `test-trybuild`、`test-proptest` 以外的全部 feature。

`0` 版本要求匹配所有 pre-1.0 版本，因此该片段不会随发版失效；`cargo add statengine` 会选择最新的兼容版本。

## 快速开始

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

预期输出：

```text
Running
```

在本仓库中可直接运行：

```sh
cargo run -p statengine --example quickstart
```

下一步：[用 chart 宏描述模型](#chart-宏)，或阅读 [API 指南](https://github.com/hushink/statengine/blob/master/docs/api.zh-CN.md)。

## Chart 宏

启用默认的 `macros` feature 后，扁平状态图可以用 `statemachine!` 声明。宏会展开为 builder 调用，并返回 `CompiledModel`。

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

`statemachine!` 覆盖扁平状态、internal/external 转移、guard、action、`on_error`、`entry`/`exit`、`defer` 与 `initial_action`。层级、区域、伪状态与 timer 请使用 builder；builder 始终是逃生通道。

## Feature 一览

| Feature | 默认 | 作用 |
|---|---|---|
| `std` | 是 | 标准时钟、默认构造、service 层 |
| `no_std` | 否 | `no_std` + `alloc` 内核（依赖 `hashbrown`）；需关闭默认 feature |
| `macros` | 是 | `statemachine!` chart 宏、`#[derive(Event)]` |
| `serde` | 否 | 快照序列化、`FilePersister`、`ExtendedState` |
| `test` | 否 | `TestHarness`、`TestPlan`、虚拟时钟 |
| `test-trybuild` | 否 | `test` + `trybuild` re-export |
| `test-proptest` | 否 | `test` + `proptest` re-export |
| `tokio` | 否 | timer driver、async service、异步活动 |
| `otel` | 否 | tracing metrics、health、W3C trace context |
| `auth` | 否 | 授权钩子 |
| `scxml` | 否 | SCXML / Mermaid / DOT 导入导出 |
| `compose` | 否 | 运行时 submachine 宿主 |
| `journal` | 否 | 事件日志与 replay |
| `distributed` | 否 | ensemble、租约、分布式服务 |
| `distributed-redis` | 否 | `distributed` + `RedisEnsemble` |
| `distributed-etcd` | 否 | `distributed` + `EtcdEnsemble` |
| `persist-redb` | 否 | redb 嵌入式快照持久化 |
| `persist-redis` | 否 | Redis 快照持久化 |
| `persist-mysql` | 否 | MySQL 快照持久化 |
| `persist-postgres` | 否 | PostgreSQL 快照持久化 |
| `persist-mongodb` | 否 | MongoDB 快照持久化 |
| `typestate` | 否 | typestate 门面 |
| `full` | 否 | 以上全部（不含 `test-trybuild` / `test-proptest`） |

core API 在 crate 根级 re-export；可选 crate 按同名模块暴露，例如 `statengine::tokio::TokioMachine`、`statengine::serde::FilePersister`、`statengine::distributed::EtcdEnsemble`。

## 一页了解持久化

为机器附加 persister 并选择模式。`CommitHook` 在 action 成功后、配置提交前保存；保存失败会中止本次转移。

```rust
use statengine::{InMemoryPersister, MachineId, PersistenceMode};

let mut machine = machine.with_persistence(
    MachineId::new("order-42"),
    InMemoryPersister::<(), State, Ev>::new(),
    PersistenceMode::CommitHook,
);
machine.send(Ev::Start).expect("send succeeds");
```

`MachineFactory` 共享一份编译模型，并可携带默认时钟、listener、interceptor、persister 与 timer 策略。`StateMachineService` 按 machine id 提供租约式 acquire/release。内置后端：内存、JSON 文件、redb、Redis、MySQL、PostgreSQL、MongoDB。

完整契约、错误类型与适配器 API 见 [API 指南](https://github.com/hushink/statengine/blob/master/docs/api.zh-CN.md)。

## `no_std`

核心引擎可在无 `std` 环境构建（仍需要 `alloc`）：

```toml
statengine = { version = "0", default-features = false, features = ["no_std", "macros"] }
```

`no_std` 下没有默认时钟、`StateMachine::new` / `uninitialized` / `restore` 与 service 层。请自行实现 `Clock`，并使用带时钟的构造：`new_with_clock`、`uninitialized_with_clock`、`restore_with_clock`、`MachineFactory::build_with_clock`。`Instant` 变为由时钟提供的、基于 `Duration` 的单调时间类型。

## 兼容性

- Rust 2024 edition；MSRV 1.95。
- core 支持稳定版 `std` 与 `no_std + alloc`。
- CI 在 Linux / Windows / macOS 上运行测试，并为核心 crate 提供 Miri 任务。

## 文档

- [文档索引](https://github.com/hushink/statengine/blob/master/docs/README.zh-CN.md)
- [使用指南（中文）](https://github.com/hushink/statengine/blob/master/docs/guide.zh-CN.md)
- [API 指南（中文）](https://github.com/hushink/statengine/blob/master/docs/api.zh-CN.md)
- [适配器手册（中文）](https://github.com/hushink/statengine/blob/master/docs/adapters.zh-CN.md)
- [Usage guide (English)](https://github.com/hushink/statengine/blob/master/docs/guide.md)
- [API reference (English)](https://github.com/hushink/statengine/blob/master/docs/api.md)
- [Adapter cookbook (English)](https://github.com/hushink/statengine/blob/master/docs/adapters.md)
- Rustdoc：`cargo doc -p statengine --all-features --no-deps --open`
- 设计基线与里程碑记录：[AGENTS.md](https://github.com/hushink/statengine/blob/master/AGENTS.md)

## 开发

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo test -p statengine --all-features
cargo check -p statengine-core --no-default-features --features no_std
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps
cargo bench -p statengine-core --bench simple_transition
```

扁平热路径基准目标为亚微秒级外部转移；预热后，扁平外部转移在内联容量范围内零堆分配。

## License

Apache-2.0。见 [LICENSE](https://github.com/hushink/statengine/blob/master/LICENSE)。
