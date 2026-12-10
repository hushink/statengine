# statengine 使用指南

本指南带你从空模型走到可运行、可持久化的机器。它按任务组织；
[API 指南](api.zh-CN.md) 是参考手册，[适配器手册](adapters.zh-CN.md) 覆盖各个集成。

- [README（中文）](../README.zh-CN.md)
- [API 指南](api.zh-CN.md)
- [English guide](guide.md)

## 1. 你在构建什么

三个值承担主要工作：

- `CompiledModel<Ctx, S, E>`：不可变、已校验的状态图。
- `StateMachine<Ctx, S, E>`：单所有者、拥有上下文的运行中机器。
- `MachineFactory<Ctx, S, E>`：可复用的构建器，共享编译模型，并可携带默认时钟、
  listener、interceptor、persister 与 timer 策略。

适配器（tokio、telemetry、持久化、SCXML、分布式）围绕同步内核；内核不做任何 I/O。

## 2. 安装

```toml
[dependencies]
statengine = "0.0.1"
```

默认 feature 为 `std` 与 `macros`。按需添加适配器：

```toml
statengine = { version = "0.0.1", features = ["serde", "tokio"] }
```

## 3. 可直接运行的订单流程

仓库包含完整示例，覆盖 guard、action、timer 与 `CommitHook` 持久化：

```sh
cargo run -p statengine --example workflow
```

预期输出：

```text
paid=100 state=Shipped revision=2
```

模型：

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

`GuardCtx` 与 `ActionCtx` 都暴露 `meta`；`meta.event` 是 `Option<&E>`。
action 修改用户上下文并返回 `Result<(), ActionError>`。

## 4. 驱动机器

```rust
let mut machine = StateMachine::new(model, Ctx::default());
machine.send(Ev::Pay { amount: 100 })?;
assert_eq!(machine.current_state(), Some(&State::Paid));
```

`send` 处理一个事件到 run-to-completion，包括 action 入队的 follow-up。action 可能失败时
检查报告：

```rust
let report = machine.send(Ev::Pay { amount: 100 })?;
report.ensure_ok()?;
```

策略决定 action 失败的含义：

```rust
use statengine::ActionFailurePolicy;

let machine = machine.with_action_failure_policy(ActionFailurePolicy::Abort); // 默认
```

`Abort` 保持源配置；`FailForward` 提交目标配置，但仍上报失败。

## 5. Timer

`after(d)` 触发一次；`every(d)` 在源状态活动期间重复 arm。

```rust
let machine = StateMachine::new(model, Ctx::default()).with_clock(clock);
machine.poll_timers()?;
```

内核不会自行 sleep 或轮询。请提供 `Clock`：

- `StdClock`（默认）使用 `std::time::Instant`。
- `TestHarness` / `VirtualClock` 显式推进时间。
- `TokioMachine` 在 driver task 内自动轮询。

`TimerPolicy` 控制错过的周期：

```rust
machine = machine.with_timer_policy(TimerPolicy::CatchUp);
```

`SkipMissed`（默认）从当前时间重新计时；`CatchUp` 从上一 deadline 重新计时，错过的周期
在后续 `poll_timers` 中补发。

## 6. 生命周期

```rust
let mut machine = StateMachine::uninitialized(model, ctx);
machine.start()?;     // 执行 initial_action，再执行 entry action
machine.stop();       // 暂停；timer 挂起
machine.start()?;     // 恢复；initial_action 不重复执行
machine.reset();      // 清空运行态；回到 Uninitialized
```

需要 initial action 或显式生命周期时使用 `uninitialized` + `start()`。
`StateMachine::new` 立即启动且不执行 initial action。`reset_with(new_ctx)` 在重置时替换上下文。

## 7. 持久化

附加 persister 并选择模式：

```rust
use statengine::{InMemoryPersister, MachineId, PersistenceMode};

let mut machine = StateMachine::new(model, ctx).with_persistence(
    MachineId::new("order-1"),
    InMemoryPersister::<Ctx, State, Ev>::new(),
    PersistenceMode::CommitHook,
);
machine.send(Ev::Pay { amount: 100 })?;
```

`CommitHook` 在 action 成功后、配置提交前保存；保存失败会中止转移。`Manual` 模式只在
调用 `machine.save()` 时保存。

快照包含 lifecycle、configuration、history、deferred、context、timers 与队列容量。
restore 会校验 format version 与模型 fingerprint：

```rust
let snapshot = machine.snapshot(MachineId::new("order-1"));
let restored = StateMachine::restore(model, snapshot)?;
```

生产后端：

| 后端 | Feature | 初始化 |
|---|---|---|
| JSON 文件 | `serde` | `FilePersister::new(path)` |
| redb | `persist-redb` | `RedbPersister::open(path)` |
| Redis | `persist-redis` | `RedisPersister::connect(url, prefix)` |
| MySQL | `persist-mysql` | `MysqlPersister::connect(url)` |
| PostgreSQL | `persist-postgres` | `PostgresPersister::connect(url)` |
| MongoDB | `persist-mongodb` | `MongoPersister::connect(url)` |

Factory 与 service 见 `MachineFactory::with_default_persistence`、
`MachineFactory::build_started_persistent`、`StateMachineService`。

## 8. 测试订单流程

`TestHarness` 把机器与虚拟时钟配对：

```rust
use statengine::test::TestHarness;

let mut harness = TestHarness::new(model, Ctx::default());
harness.send(Ev::Pay { amount: 100 })?;
harness.advance(Duration::from_secs(30))?;
harness.assert_state(&State::Shipped);
```

`advance` 推进时钟、轮询 timer 并排空 follow-up。`assert_active`、`assert_inactive`、
`assert_lifecycle`、`assert_snapshot` 覆盖其余运行态断言。

`TestPlan` 在同一时钟上驱动多台机器：

```rust
let mut plan = TestPlan::new();
plan.add("primary", model, Ctx::default());
plan.add("worker", model, Ctx::default());
plan.run([
    PlanStep::send("primary", Ev::Pay { amount: 100 }),
    PlanStep::advance(Duration::from_secs(30)),
])?;
```

## 9. 层级、区域与伪状态

简单状态不够时，builder 可以加入复合状态与区域：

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

引擎计算 LCA，按内外顺序执行 exit action、转移 action、再由外向内执行 entry action。
默认子状态优先；用 `TransitionConflictPolicy::Parent` 切换。

choice/junction、fork/join、terminate、history 都在同一 builder 上。
[API 指南](api.zh-CN.md#2-构建模型) 列出了全部配置方法。

## 10. Tokio 与活动

启用 `tokio` 后，driver 拥有机器并串行化命令与 timer 唤醒：

```rust
let driver = statengine::tokio::TokioMachine::spawn(machine);
driver.send(Ev::Pay { amount: 100 }).await?;
let machine = driver.shutdown().await?;
```

长任务应放在状态活动中，而不是 action：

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

状态退出、stop、reset、terminate 时活动被取消。需要把事件送回机器时，创建 `mpsc`
通道并用 `TokioMachine::spawn_with_events` 启动 driver。

## 11. 选择下一个适配器

| 需求 | Feature | 指南 |
|---|---|---|
| 可复现测试 | `test` | `TestHarness`、`TestPlan` |
| 异步运行时 | `tokio` | driver、async service、活动 |
| 指标与追踪 | `otel` | `Telemetry`、`TraceContext` |
| 授权 | `auth` | `AuthorizerBuilder` |
| 图与交换格式 | `scxml` | SCXML、Mermaid、DOT |
| 子机器 | `compose` | `SubmachineHost` |
| 审计/replay | `journal` | `JournaledMachine`、`replay_started` |
| 多节点租约 | `distributed` | `DistributedService`、Redis/etcd ensemble |
| 调用点 typestate | `typestate` | `TypedMachine` |

[适配器手册](adapters.zh-CN.md) 为每个适配器提供完整用法。

## 12. 下一步

- [API 参考](api.zh-CN.md)：每个类型、报告与错误。
- [适配器手册](adapters.zh-CN.md)：各集成的具体代码。
- Rustdoc：`cargo doc -p statengine --all-features --no-deps --open`。
- 可运行示例：`cargo run -p statengine --example quickstart`、
  `cargo run -p statengine --example chart`、
  `cargo run -p statengine --example workflow`。
