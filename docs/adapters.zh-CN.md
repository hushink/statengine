# statengine 适配器手册

每节给出 feature、前置条件与最小可用模式。完整类型见 [API 指南](api.zh-CN.md)。

- [README（中文）](../README.zh-CN.md)
- [使用指南](guide.zh-CN.md)
- [English cookbook](adapters.md)

## 测试工具（`test`）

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

`advance` 推进虚拟时钟、轮询 timer 并排空 follow-up。`TestPlan` 让多台命名机器共享一个时钟：

```rust
let mut plan = TestPlan::new();
plan.add("primary", model, Ctx::default());
plan.add_uninitialized("worker", model, Ctx::default());
let report = plan.run([
    PlanStep::send("primary", Ev::Pay { amount: 100 }),
    PlanStep::advance(Duration::from_secs(30)),
])?;
```

前置条件：无。`trybuild` / `proptest` re-export 需要 `test-trybuild` / `test-proptest`。

## Tokio（`tokio`）

```toml
statengine = { version = "0.0.1", features = ["tokio"] }
```

driver 拥有机器并串行化 send 与 timer 唤醒：

```rust
let driver = statengine::tokio::TokioMachine::spawn(machine);
let report = driver.send(Ev::Pay { amount: 100 }).await?;
let report = driver.poll_timers().await?;
let machine = driver.shutdown().await?;
```

`DriverError::Machine(SendError)` 表示致命发送错误；`DriverError::Disconnected`
表示 driver task 已退出。

用 `mpsc` 通道把活动事件送回机器：

```rust
let (tx, rx) = tokio::sync::mpsc::channel(64);
let driver = statengine::tokio::TokioMachine::spawn_with_events(machine, rx);
```

状态活动：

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

活动在进入状态时启动，在退出、stop、reset、terminate 时取消。活动不接收 `&Ctx`；
请自行捕获 `Arc` / `mpsc::Sender`。

异步 service 包装：

```rust
let service = statengine::tokio::AsyncStateMachineService::new(
    statengine::StateMachineService::new(factory, persister),
);
let lease = service.acquire(MachineId::new("order-1")).await?;
lease.send(Ev::Ship).await?;
service.release(lease, true).await?;
```

前置条件：tokio runtime。长 action 会阻塞 runtime；长任务请放进活动。

## Telemetry（`otel`）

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

listener 发出 `tracing` 事件与 `statengine.transition` span。状态进入/退出事件嵌套在活动的
transition span 内。接入 OpenTelemetry subscriber 即可导出。

W3C trace context：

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

transition span 从 `TransitionMeta::headers` 读取 `traceparent` / `tracestate`。

## 授权（`auth`）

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

未提供的谓词默认放行。被拒绝的事件上报 `DeniedReason::AuthorizationDenied`；被拒绝的
转移对该 region 上报同一原因，且不会回退到同一 region 的其他候选。

## SCXML 与图（`scxml`）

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

导入器支持 state、parallel 区域、final、history、transition、`type="internal"` 与 timer token
（`__after_<ms>ms` / `__every_<ms>ms`）。guard、action、datamodel、script、eventless
transition 与 DOCTYPE 会被拒绝。choice/junction/fork/join 导出为占位 state，不能忠实往返。

## Submachine（`compose`）

```toml
statengine = { version = "0.0.1", features = ["compose"] }
```

```rust
use statengine::compose::SubmachineHost;

let mut host = SubmachineHost::<ParentCtx, ParentState, ParentEv, ChildEv>::new();
host.entry_point(ParentEv::StartChild, ChildEv::Start);
host.exit_point(ChildState::Done, ParentEv::ChildFinished);

host.enter(child_model, child_ctx)?;
host.forward_parent(&ParentEv::StartChild)?; // 通过 entry_point 路由
host.forward(ChildEv::Tick)?;                // 直接转发子事件
host.poll_timers()?;
host.drain()?;

for event in host.take_routed() {
    // 在父 action 中入队或 flush 到父机器
}
let child = host.exit();
```

无匹配 entry point 时 `forward_parent` 返回 `Ok(None)`；有匹配但子机器未运行时返回
`HostError::NotActive`。exit point 每次进入该子状态只触发一次。

## Journal 与 replay（`journal`）

```toml
statengine = { version = "0.0.1", features = ["journal", "serde"] }
```

```rust
use statengine::journal::{FileTimerJournal, InMemoryJournal, JournaledMachine};

let mut journaled = JournaledMachine::new(machine, InMemoryJournal::<Ev>::new());
journaled.send(Ev::Pay { amount: 100 })?;
let entries = journaled.entries()?;
```

文件后端：

```rust
let journal = statengine::journal::FileJournal::<Ev>::new("events.jsonl");
let timer_journal = FileTimerJournal::<State>::new("timers.jsonl");
let mut journaled = JournaledMachine::new(machine, journal)
    .with_timer_journal(timer_journal);
journaled.poll_timers()?;
```

Replay：

```rust
let outcome = statengine::journal::replay_started(model, ctx, &mut journal)?;
println!("replayed={}", outcome.events_replayed());
```

只记录显式 `send`。只有通过 `JournaledMachine::poll_timers` 才会写 timer 记录；
`replay_started` 不重放 timer 记录。

## 分布式协调（`distributed`）

```toml
statengine = { version = "0.0.1", features = ["distributed-redis"] }
# 或 ["distributed-etcd"]，或仅 ["distributed"] 使用 InMemoryEnsemble
```

同步 service：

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

远端 ensemble：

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

`RedisEnsemble` 使用 `SET NX PX` 与 Lua compare-and-swap；`EtcdEnsemble` 通过 v3
HTTP/JSON gateway 使用 etcd 租约与事务。两者都以乐观 revision 存快照，并按成员游标一次性
投递广播。

异步包装：

```rust
let service = statengine::tokio::AsyncDistributedService::new(distributed_service);
let lease = service
    .acquire_with_renewal(MachineId::new("order-1"), ctx, Duration::from_secs(10))
    .await?;
lease.send(Ev::Pay { amount: 100 }).await?;
service.release(&MachineId::new("order-1"), true).await?;
```

只有租约持有者能 acquire。renew 失败会把机器从本地 service 移除。

## 快照持久化后端

```toml
statengine = { version = "0.0.1", features = ["persist-redb"] }
# persist-redis、persist-mysql、persist-postgres、persist-mongodb、serde
```

| 后端 | 构造 |
|---|---|
| JSON 文件（`serde`） | `statengine::serde::FilePersister::new(path)` |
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

所有后端实现同一 `Persister` 契约：`save` 推进 `revision + 1`，过期 revision 返回
`RevisionConflict`，`delete` 幂等。MySQL/PostgreSQL/MongoDB 在 connect 时创建表/集合；
Redis key 以传入 prefix 命名空间化。凭据与数据库名通过 URL 提供。

## Typestate（`typestate`）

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

`fire` 要求事件落在声明的下一个 tag；`send` 要求根状态不变（internal/self 转移）。
`FacadeError` 会返回机器与报告以便恢复。tag 只跟踪根区域。

## Feature 与前置条件

| Feature | 前置条件 |
|---|---|
| `test` | 无 |
| `tokio` | tokio runtime |
| `otel` | 用于导出的 tracing subscriber |
| `auth` | 无 |
| `scxml` | 无 |
| `compose` | 无 |
| `journal` | 文件后端需要 `serde` |
| `distributed` | 无（内存） |
| `distributed-redis` | Redis 服务 |
| `distributed-etcd` | etcd v3 服务 |
| `persist-redb` | 本地文件系统 |
| `persist-redis` | Redis 服务 |
| `persist-mysql` | MySQL 服务 |
| `persist-postgres` | PostgreSQL 服务 |
| `persist-mongodb` | MongoDB 服务 |
| `typestate` | 无 |
