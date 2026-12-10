# statengine API 指南

本文覆盖 `statengine` 门面包暴露的公共 API。生成签名与 trait 实现的完整参考：

```sh
cargo doc -p statengine --all-features --no-deps --open
```

- [README（中文）](../README.zh-CN.md)
- [使用指南](guide.zh-CN.md)
- [适配器手册](adapters.zh-CN.md)
- [API guide (English)](api.md)

## 1. 类型参数

大多数类型的三个泛型参数顺序固定：

```rust
CompiledModel<Ctx, S, E>
StateMachine<Ctx, S, E>
MachineFactory<Ctx, S, E>
```

| 参数 | 约束 | 含义 |
|---|---|---|
| `Ctx` | `Send + 'static`（快照/service 需要 `Clone`） | 传给 guard 与 action 的用户上下文 |
| `S` | `Clone + Eq + Hash + Debug + Send + Sync + 'static` | 状态标识 |
| `E` | `Event`（`Clone + Debug + Send + Sync + 'static`） | 事件 payload |
| `E::Key` | `Clone + Eq + Hash + Debug + Send + Sync + 'static` | 转移匹配键 |

转移按 `E::Key` 匹配；guard 与 action 收到完整事件值。

## 2. 构建模型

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

`build` 返回 `Result<CompiledModel<Ctx, S, E>, BuildError<S>>`。
`BuildError::issues()` 返回全部模型问题，而不是遇到第一个就停止。

`MachineBuilder` 方法：

| 方法 | 作用 |
|---|---|
| `initial(state)` | 根初始状态 |
| `initial_action(fn)` | 从 `Uninitialized` 启动时执行一次 |
| `state(state, config)` | 声明简单状态 |
| `states(iter, config)` | 用同一配置声明多个简单状态 |
| `composite(state, config)` | 声明带区域的复合状态 |
| `choice(state, config)` / `junction(state, config)` | 带 guard 的分支伪状态 |
| `fork(state, config)` / `join(state, config)` | 正交进入/汇合伪状态 |
| `model_version(text)` | 混入模型指纹的额外版本标识 |
| `build()` | 校验并冻结模型 |

`StateConfig` / `CompositeConfig`：

| 方法 | 作用 |
|---|---|
| `entry(fn)` / `exit(fn)` | 状态进入/退出 action |
| `on(key)` | 事件转移 builder |
| `after(duration)` / `every(duration)` | 一次性 / 周期性 timer 转移 |
| `defer(key)` | 状态活动期间延迟事件 |
| `on_error(fn)` | 状态级 action 失败处理器 |
| `region(name, config)` | 复合状态的正交区域 |
| `initial(state)` / `initial_action(fn)` | 区域初始状态/action |
| `history(state, kind, default)` | shallow / deep history 伪状态 |
| `state` / `composite` / `choice` / `junction` / `fork` / `join` | 声明子状态 |

`TransitionBuilder`：

| 方法 | 作用 |
|---|---|
| `to(target)` | 到 `target` 的 external 转移 |
| `internal()` | 内转移；不退出/进入 |
| `local()` | local 转移 |
| `after(duration)` / `every(duration)` | 附加 timer 触发 |
| `guard(fn)` | `Fn(&Ctx, &GuardCtx) -> bool` |
| `action(fn)` | `Fn(&mut Ctx, &mut ActionCtx) -> Result<(), ActionError>` |
| `on_error(fn)` | 转移级失败处理器 |

`ChoiceConfig::branch(guard, target)` 按声明顺序添加分支；
`ChoiceConfig::else_(target)` 设置必需的兜底。`ForkConfig::to(target)` 添加
fork 目标；`JoinConfig::sources(states).to(target)` 定义自动 join。

### Chart 宏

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

宏展开为 builder 调用并返回 `CompiledModel`，不是 `Result`。结构错误是编译错误；
语义校验仍由 `build()` 完成。宏覆盖扁平状态，不建模层级、区域、伪状态与 timer；
这些请使用 builder。

## 3. 事件与元数据

```rust
use statengine::Event;

#[derive(Clone, Debug, PartialEq, Eq, statengine::Event)]
enum Ev {
    Pay { amount: u64 },
    Ship,
}
```

`#[derive(Event)]` 为每个事件 variant 生成 `EvKey` 的单元 variant。需要自定义匹配时
可手写 `Event`。

`EventEnvelope<E>`：

| 字段 / 方法 | 作用 |
|---|---|
| `new(event)` / `From<E>` | 包装 payload |
| `payload()` | 借用事件 |
| `with_header(name, value)` | 附加元数据（`String`、整数、`f64`、`bool`、`Bytes`、`Json`） |
| `with_correlation_id(id)` | correlation id |
| `with_timestamp_millis(ms)` | 时间戳 |
| `headers()` / `headers_mut()` | 访问 `HeaderMap` |

`HeaderMap` 支持 `insert`、`get`、`remove`、`iter`、`len`、`is_empty`。guard 与
action 通过 `ActionCtx::meta` / `GuardCtx::meta` 读取：`event`、`headers`、`from`、
`to`、`transition`、`trigger`。

action 可以入队 follow-up 事件，但不能递归 `send`：

```rust
state.on(EvKey::Go).to(State::Running).action(|cx, action| {
    action.enqueue(Ev::Ship);
    cx.sent += 1;
    Ok(())
});
```

## 4. 运行时

### 构造

```rust
StateMachine::new(model, ctx);                    // Running，不执行 initial action
StateMachine::new_with_clock(model, ctx, clock);  // Running
StateMachine::uninitialized(model, ctx);          // 需要 start()
StateMachine::uninitialized_with_clock(model, ctx, clock);
StateMachine::restore(model, snapshot);           // 校验 fingerprint
StateMachine::restore_with_clock(model, snapshot, clock);
```

`new` / `new_with_clock` 立即初始化配置，但不执行模型的 `initial_action`。
需要生命周期与 initial action 时使用 `uninitialized` + `start()`。

### 生命周期

```rust
machine.start()?;   // Uninitialized -> Running，或 Stopped -> Running
machine.stop();     // Running -> Stopped；timer 挂起
machine.reset();    // 回到 Uninitialized；清空运行态
machine.reset_with(new_ctx);
```

`LifecycleState`：`Uninitialized`、`Running`、`Stopped`、`Terminated`。
进入 `terminate` 伪状态后为 `Terminated`；只有 `reset` 能退出。

### 发送事件

```rust
pub fn send(&mut self, event: impl Into<EventEnvelope<E>>)
    -> Result<SendReport<S>, SendError>;

pub fn drain(&mut self) -> Result<SendReport<S>, SendError>;
```

`send` 处理一个事件到 run-to-completion，包括 action/listener 入队的 follow-up。
`drain` 只处理已入队事件。`SendError` 是致命错误：`NotRunning`、`Terminated`、
`EventQueueFull`、`InternalInvariant`。

`SendReport<S>`：

```rust
report.results();      // 主事件的结果
report.follow_ups();   // follow-up 事件的结果
report.outcome();      // 第一个 region 结果的便捷访问
report.ensure_ok();    // 有失败时返回 Err(&ActionError)
```

`RegionResult<S>` 包含 region key 与 `EventOutcome`：

```rust
EventOutcome::Accepted { transitions, configuration }
EventOutcome::Denied { reason }
EventOutcome::Deferred { position }
EventOutcome::Failed { error }
```

`DeniedReason`：`NoMatchingTransition`、`GuardsRejected`、`AuthorizationDenied`、
`InterceptorBlocked`、`DeferredQueueFull`。

### Timer

```rust
machine.next_deadline();  // Option<Instant>
machine.poll_timers();    // 触发所有到期 timer
```

timer 在源状态活动时 arm；`exit`、`stop`、`reset` 取消或挂起。可以自行调用
`poll_timers`，或使用会自动轮询的 tokio driver。`TimerPolicy` 控制错过周期：

```rust
use statengine::TimerPolicy;

machine = machine.with_timer_policy(TimerPolicy::CatchUp);
```

- `SkipMissed`（默认）：触发后从当前时间重新计时。
- `CatchUp`：从上一 deadline 重新计时；错过的周期在后续 `poll_timers` 中逐个补发。

### 策略与配置

```rust
machine.with_action_failure_policy(ActionFailurePolicy::Abort);        // 默认
machine.with_action_failure_policy(ActionFailurePolicy::FailForward);
machine.with_transition_conflict_policy(TransitionConflictPolicy::Child); // 默认
machine.with_event_queue_capacity(1024);
machine.with_deferred_queue_capacity(1024);
machine.with_timer_policy(TimerPolicy::SkipMissed);
machine.with_clock(clock);
```

`Abort` 要求全部 action 成功后才提交配置。`FailForward` 会提交目标配置，但仍上报失败，
`SendReport::ensure_ok()` 返回错误。

### 访问 API

```rust
machine.configuration();  // &Configuration<S>
machine.current_state();  // Option<&S>（根区域）
machine.active_states();  // 包含复合祖先的迭代器
machine.is_active(&state);
machine.ctx();            // &Ctx
machine.ctx_mut();        // &mut Ctx
machine.model();          // &CompiledModel<Ctx, S, E>
machine.lifecycle();
machine.revision();
machine.timer_policy();
```

`Configuration` 提供 `current_state`、`active_in(&region)`、`is_active`、
`active_states`、`regions`。

### Listener、Interceptor、Authorizer

`Listener` 只观察、不改变执行：机器生命周期、事件 received/accepted/denied/deferred、
转移 started/completed、状态 entered/exited、action 失败。`ListenerCtx::enqueue`
可以注入 follow-up 事件，但不能 `send`。

`Interceptor` 在 `before_event` 中否决事件，在 `after_event` 中观察结果，并接收
`on_error` 与 `on_restore`。

```rust
machine.add_listener(my_listener);
machine.add_interceptor(my_interceptor);
machine.with_authorizer(my_authorizer);
```

`Authorizer` 默认放行：

```rust
fn authorize_event(&self, cx: &Ctx, event: &E) -> bool;
fn authorize_transition(&self, cx: &Ctx, meta: &TransitionMeta<'_, S, E>) -> bool;
```

### 替换模型

```rust
use statengine::ModelEditor;

ModelEditor::new(new_model).apply(&mut machine)?;
// 或
machine.replace_model(new_model)?;
```

替换是原子的。它会用新模型校验每个活动 region/state 与 history 记录；失败时机器保持
原模型。成功后，Running 机器按新模型重新 arm timer；Stopped 机器的 timer 重新 arm 后
保持挂起，`start` 时恢复。deferred 与事件队列保留。

## 5. 持久化

```rust
pub trait Persister<Ctx, S, E: Event>: Send + 'static {
    fn save(&mut self, id: &MachineId, expected_revision: u64,
            snapshot: MachineSnapshot<Ctx, S, E>) -> Result<u64, PersistError>;
    fn load(&mut self, id: &MachineId)
        -> Result<Option<MachineSnapshot<Ctx, S, E>>, PersistError>;
    fn delete(&mut self, id: &MachineId) -> Result<(), PersistError>;
}
```

`save` 必须分配 `expected_revision + 1`，用 `snapshot.with_revision(next)` 盖版本号，
并以 `PersistError::RevisionConflict` 拒绝过期 revision。

`MachineSnapshot` 包含 format version、模型 fingerprint、machine id、revision、
lifecycle、configuration、history、deferred、context、timers 与队列容量。`restore`
会拒绝 format/fingerprint 不匹配的快照。

附加持久化：

```rust
use statengine::{InMemoryPersister, MachineId, PersistenceMode};

let mut machine = machine.with_persistence(
    MachineId::new("order-42"),
    InMemoryPersister::<Ctx, State, Ev>::new(),
    PersistenceMode::CommitHook,
);
machine.save()?; // 手动保存；CommitHook 模式也可调用
```

- `Manual`：自行调用 `save()`。
- `CommitHook`：每个成功的 RTC 步在 action 之后、配置提交之前保存；保存失败会中止转移。

内置后端：

| Feature | 类型 | 构造 |
|---|---|---|
| core | `InMemoryPersister<Ctx, S, E>` | `new()` |
| `serde` | `FilePersister` | `new(root)` |
| `persist-redb` | `RedbPersister<Ctx, S, E>` | `open(path)` |
| `persist-redis` | `RedisPersister<Ctx, S, E>` | `connect(url, prefix)` |
| `persist-mysql` | `MysqlPersister<Ctx, S, E>` | `connect(url)` / `with_table(url, table)` |
| `persist-postgres` | `PostgresPersister<Ctx, S, E>` | `connect(url)` / `with_table(url, table)` |
| `persist-mongodb` | `MongoPersister<Ctx, S, E>` | `connect(url)` / `with_collection(url, name)` |

### Factory 与 Service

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

默认持久化需要 per-machine persister provider，并使用 persistent 构建方法：

```rust
let factory = MachineFactory::new(model)
    .with_default_persistence(|| InMemoryPersister::<Ctx, State, Ev>::new(),
                              PersistenceMode::CommitHook);

let machine = factory.build_started_persistent(ctx, MachineId::new("order-42"))?;
let restored = factory.restore_persistent(snapshot)?;
```

`StateMachineService::new(factory, persister)` 提供按 machine id 的 `create`、
`acquire`、`release`、`delete`。acquire 的机器会附加 CommitHook persister 并缓存在内存。

## 6. 适配器

| Feature | 模块 | 主要 API |
|---|---|---|
| `test` | `statengine::test` | `TestHarness`、`TestPlan`、`VirtualClock` |
| `tokio` | `statengine::tokio` | `TokioMachine`、`TokioClock`、`StateActivities`、async service |
| `otel` | `statengine::otel` | `Telemetry`、`TelemetryHealth`、`TraceContext` |
| `auth` | `statengine::auth` | `AllowAll`、`FnAuthorizer`、`AuthorizerBuilder` |
| `scxml` | `statengine::scxml` | `to_scxml`、`to_mermaid`、`to_dot`、`from_scxml` |
| `compose` | `statengine::compose` | `SubmachineHost` |
| `journal` | `statengine::journal` | `InMemoryJournal`、`FileJournal`、`JournaledMachine`、`replay_started` |
| `distributed` | `statengine::distributed` | `Ensemble`、`InMemoryEnsemble`、`DistributedService` |
| `distributed-redis` | `statengine::distributed` | `RedisEnsemble` |
| `distributed-etcd` | `statengine::distributed` | `EtcdEnsemble` |
| `typestate` | `statengine::typestate` | `TypedMachine`、`StateTag`、`state_tag!` |

### 测试工具

```rust
let mut harness = TestHarness::new(model, ctx);
harness.send(Ev::Start)?;
harness.advance(Duration::from_secs(5))?; // timer + drain
harness.assert_state(&State::Running);
harness.assert_active(&State::Running);
harness.assert_lifecycle(LifecycleState::Running);
harness.assert_snapshot(MachineId::new("m"), |snapshot| {
    assert_eq!(snapshot.revision(), 1);
});
```

`AdvanceReport` 暴露 `timers()` 与 `follow_ups()`。`TestPlan::add(name, model, ctx)`
注册共享同一虚拟时钟的机器；`PlanStep::send` 与 `PlanStep::advance` 驱动执行。

### Tokio

```rust
let driver = statengine::tokio::TokioMachine::spawn(machine);
let report = driver.send(Ev::Start).await?;
let report = driver.poll_timers().await?;
let machine = driver.shutdown().await?;
```

`TokioMachine::spawn_with_events(machine, receiver)` 转发活动事件。
`StateActivities::state_do(state, |token| async move { ... })` 注册状态活动；用
`machine.add_listener(activities)` 将其挂到机器上。状态退出、stop、reset、terminate
时取消。活动不直接接收 `&Ctx`，共享状态由闭包自行持有。

`AsyncStateMachineService` 用 tokio mutex 包装 `StateMachineService`；
`AsyncDistributedService` 包装 `DistributedService` 并提供 `acquire_with_renewal`。

### Telemetry

```rust
machine.add_listener(statengine::otel::Telemetry::new());
```

listener 发出 `tracing` 事件与 span，并维护 `health()` 计数。
`TraceContext::extract(&headers)` 读取 W3C `traceparent` / `tracestate`；
`inject(&mut headers)` 写入。

### 授权

```rust
let authorizer = statengine::auth::AuthorizerBuilder::new()
    .event(|cx, event| allowed(cx, event))
    .transition(|cx, meta| allowed_transition(cx, meta))
    .build();
machine.with_authorizer(authorizer);
```

未提供的谓词默认放行。被拒绝的事件上报 `DeniedReason::AuthorizationDenied`；
被拒绝的转移对该 region 上报同一原因。

### SCXML 与图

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

导入器支持实用 SCXML 子集：state、parallel 区域、final、history、transition、
internal/local 类型与 timer 事件 token（`__after_<ms>ms`、`__every_<ms>ms`）。
guard、action、datamodel、script、eventless transition 会被拒绝。

### Submachine

```rust
let mut host = statengine::compose::SubmachineHost::<Ctx, State, Ev>::new();
host.enter(child_model, child_ctx)?;
host.forward(child_event)?;
host.poll_timers()?;
host.drain()?;
let child = host.exit();
```

`entry_point(parent_event, child_event)` 与 `exit_point(child_state,
parent_event)` 自动路由；`take_routed()` 取走待处理父事件，`flush(action_ctx)` 注入
父机器 RTC。

### Journal 与 replay

```rust
let mut journaled = JournaledMachine::new(machine, InMemoryJournal::<Ev>::new());
journaled.send(Ev::Start)?;
let entries = journaled.entries()?;

let outcome = replay_started(model, ctx, &mut journal)?;
```

`FileJournal` 写 JSON Lines。`TimerJournal` / `FileTimerJournal` 在
`JournaledMachine::poll_timers` 时记录 timer 转移。

### 分布式

```rust
let ensemble = InMemoryEnsemble::<Ctx, State, Ev>::new(MemberId::new("node-a"));
let mut service = DistributedService::new(factory, ensemble, Duration::from_secs(30));
let lease = service.acquire(MachineId::new("order-42"), ctx)?;
lease.send(Ev::Start)?;
service.renew(&id)?;
service.release(&id, true)?;
```

`RedisEnsemble::connect(member, url, prefix)` 与
`EtcdEnsemble::connect(member, endpoint, prefix)` 提供共享租约、快照与广播。
分布式服务附加 CommitHook `EnsemblePersister`；只有租约持有者能 acquire。

### Typestate

```rust
use statengine::typestate::{TypedMachine, state_tag};

state_tag!(IdleTag => State, Idle);
state_tag!(RunningTag => State, Running);

let machine = TypedMachine::<Ctx, State, Ev, IdleTag>::started(model, ctx)?;
let (machine, report) = machine.fire::<RunningTag>(Ev::Start)?;
assert_eq!(machine.state(), Some(&State::Running));
```

运行时枚举仍是真源；tag 为根区域状态变化增加编译期调用约束。

## 7. 错误一览

| 类型 | Variants |
|---|---|
| `BuildError<S>` | `issues()` 暴露全部 `ModelIssue` |
| `SendError` | `NotRunning`、`Terminated`、`EventQueueFull`、`InternalInvariant` |
| `StartError` | `AlreadyRunning`、`Terminated`、`Action(ActionError)` |
| `RestoreError` | `FormatVersion`、`ModelFingerprint` |
| `PersistError` | `RevisionConflict`、`NotConfigured`、`Backend` |
| `ServiceError` | `NotFound`、`AlreadyExists`、`Persist`、`Restore`、`Start` |
| `ModelReplaceError<S>` | `InactiveState`、`UnknownRegion`、`UnknownHistoryState`、`UnknownHistoryRegion` |
| `FactoryError` | `PersistenceNotConfigured`、`Restore`、`Start` |
| `DriverError` | `Disconnected`、`Machine(SendError)` |
| `HostError` | `NotActive`、`AlreadyActive`、`Start`、`Send` |
| `JournalError` / `JournaledError` / `ReplayError` | 后端、发送、启动与 action 失败 |
| `EnsembleError` | `Backend`、`RevisionConflict` |
| `DistributedError` | 租约、持有、ensemble、持久化、restore、start、send、backend |

`ActionError` 暴露 `phase()`、`transition()`、`message()`、`source_error()`。

## 8. `no_std`

```toml
statengine = { version = "0.0.1", default-features = false, features = ["no_std", "macros"] }
```

`no_std + alloc` 可用：core 模型/builder/运行时、事件、timer、持久化 trait、
`MachineFactory` 的带时钟构建。不可用：`StdClock`、默认构造、service 层。请自行实现
`Clock`，并使用 `new_with_clock`、`uninitialized_with_clock`、
`restore_with_clock` 或 `MachineFactory::build_with_clock`。

## 9. 构建文档

```sh
cargo doc -p statengine --all-features --no-deps --open
```

API 文档为英文；本指南提供中文翻译。底层 `statengine-*` crate 是实现细节，不建议直接使用。
