# AGENTS.md — statengine

本文件是 statengine 的实现基线。所有 AI/人类协作者在写代码前必须先读本文件；不得在未确认的情况下偏离这里的决策。

## 1. 项目定位

Rust 原生状态机库。以 **Spring Statemachine 4.0.2**（已归档）为概念能力基线，在以下方面做得更好：

- 类型安全：枚举状态/事件、`EventKey`、构建期模型校验、宏的编译期结构校验
- 事务型转移：`CommitHook` 持久化提交点，保存失败可回滚机器配置
- 确定性：同步无 I/O 内核、虚拟时钟、RTC、可复现测试
- 运维能力：Listener/Interceptor、tracing/metrics、Factory/Service、snapshot
- 可持续：严格 semver、性能门禁、完整 TestPlan

目标场景：后端业务服务（tokio/axum/sqlx），核心保持同步、可单机嵌入。

## 2. 不可违反的规则

1. **严格 TDD**：Red → Green → Refactor。先写失败测试，再写最小实现。
2. **测试是规格**：不得编辑、删除、重命名或弱化已有测试来迁就实现。
3. 新行为必须有新测试覆盖；不添加未被测试要求的生产代码。
4. 测试失败默认认为是实现错误；若确认测试本身有误，先解释并等待用户批准，不得擅自修改。
5. 每个有意义的改动后运行相关测试；完成前必须让相关测试全绿。
6. 不得使用 shell 技巧绕过 Edit/Write 修改测试文件。
7. 不修改 `conftest`/全局测试配置来掩盖失败；本项目为 Rust，等价规则同样适用。

## 3. 设计基线

### 3.1 非目标

- 不复刻 Spring 容器、注解、SpEL、Boot 自动配置、Actuator endpoint
- 不兼容 Java/Kryo 二进制格式
- 不支持运行期增删状态/转移（动态模型用重建 + 原子替换）
- v1 不做真正并行的 region 执行、不做 cron/日历调度、core 不做 `stateDo`
- 不做完整 SCXML 解释器、不支持 Eclipse Papyrus XMI
- 不内置分布式共识、不内置认证/加密；分别用 etcd / `Authorizer`
- 不自动回滚 action 的外部副作用；幂等/补偿由用户负责
- 不做 UI/建模工具

“对齐”的定义：**概念能力对齐 + 文档化映射 + 行为兼容测试**，不是 API 形状或序列化格式兼容。

### 3.2 核心原则

1. **抽象优先，热路径具体化**：扩展点用 trait（`Guard`/`Action`/`Listener`/`Interceptor`/`Persister`/`Clock`），引擎直接跑编译模型。
2. **同步内核，异步边缘**：core 无 I/O、无线程、无 tokio；async/timer/distributed 在适配层。
3. **单所有者**：`StateMachine::send(&mut self, ...)`；共享用 `Arc<Mutex>` 或 service lease。
4. **闭包契约**：guard 纯 `Fn`；action `Fn` 且拿 `&mut Ctx`；listener 只读；interceptor 受控。统一 `TransitionMeta`，能力用 wrapper 限制。
5. **事件身份与 payload 分离**：转移按 `E::Key` 匹配；guard/action 收到完整 `&E`。
6. **一次返回全部模型问题**：build 失败时返回全部 `ModelIssue`，不是第一个错误就停。

### 3.3 Crate 布局

| Crate | v1 | 职责 |
|---|---|---|
| `statengine` | ✅ | 对外门面包：core 根级 re-export；可选 feature 模块 macros/serde/test/tokio/otel/auth/scxml/compose/journal/distributed/distributed_redis/distributed_etcd/persist_redb/persist_redis/persist_mysql/persist_postgres/persist_mongodb/typestate |
| `statengine-core` | ✅ | 模型、builder、引擎、语义、生命周期、结果、校验、listener/interceptor、Clock/timer 抽象、`Persister` trait、`InMemoryPersister` |
| `statengine-macros` | ✅ | `statemachine!` chart proc macro；生成 builder 调用；compile-time 结构校验 |
| `statengine-serde` | ✅ | serde 支持、`MachineSnapshot` 序列化、`FilePersister`、`ExtendedState`、HeaderValue |
| `statengine-test` | ✅ | `TestHarness`、`TestPlan`、虚拟时钟、snapshot 断言、`trybuild`、proptest feature |
| `statengine-tokio` | ✅ | tokio timer driver、async effect/do-activity 执行、service 的 async 包装 |
| `statengine-otel` | ✅ | tracing spans、metrics、health 查询；OpenTelemetry 适配 |
| `statengine-auth` | 可选 | `Authorizer` 授权钩子；RBAC/ABAC/OPA 适配后续 |
| `statengine-journal` | 后续 | 事件日志 + replay harness |
| `statengine-persist-*` | 后续 | Redis/Postgres/Mongo 等后端 |
| `statengine-persist-redb` | ✅ | redb 嵌入式快照持久化；JSON 快照 + 乐观 revision |
| `statengine-persist-redis` | ✅ | Redis 快照持久化；Lua 乐观 revision |
| `statengine-persist-mysql` | ✅ | MySQL 快照持久化；条件 UPDATE + 主键冲突的乐观 revision |
| `statengine-persist-postgres` | ✅ | PostgreSQL 快照持久化；条件 UPDATE + `ON CONFLICT DO NOTHING` 的乐观 revision |
| `statengine-persist-mongodb` | ✅ | MongoDB 快照持久化；条件 `update_one` + `_id` 唯一索引的乐观 revision |
| `statengine-distributed` | ✅ | `Ensemble` trait、`InMemoryEnsemble`、`RedisEnsemble`、`EtcdEnsemble` |
| `statengine-scxml` | 后续 | SCXML 实用子集导入/导出 + Mermaid/DOT |
| `statengine-compose` | 后续 | submachine reference + entry/exit point |
| `statengine-typestate` | ✅ | typestate 门面：`TypedMachine`、`StateTag`、`state_tag!`；运行时枚举为真源 |

> 对外默认只依赖 `statengine`；`statengine-*` 为实现细节。Cargo 要求 path 依赖也发布到 registry，因此底层 crate 仍需随门面包一起发布（文档层面不再推荐直接使用）。


### 3.4 类型契约

```rust
S: Clone + Eq + Hash + Debug + Send + Sync + 'static   // 状态 ID
E: Clone + Debug + Send + Sync + 'static              // 事件 payload
E::Key: Clone + Eq + Hash + Debug + Send + Sync + 'static
Ctx: Send + 'static                                    // 用户上下文
```

- 类型参数顺序统一为 `<Ctx, S, E>`；聊天规格中 `CompiledModel<S,E>` 省略了 `Ctx`，实现以本文件为准。
- `MachineId`：稳定 newtype
- `RegionKey<S> = (S, RegionId)`；`RegionId` 是显式稳定名称
- `TransitionId`：声明顺序生成的稳定 ID
- `ModelFingerprint`：模型结构 hash + 用户 `model_version`
- `Configuration<S>`：活动配置树；`is_active` / `active_in` / `active_states`；单区域便捷 `current_state`
- `StateInstancePath`：为后续 submachine 组合预留的实例路径类型

### 3.5 编译模型与运行时

```rust
CompiledModel<Ctx, S, E>   // 不可变；状态树/区域/转移表/闭包/初始配置/校验/fingerprint
MachineFactory<Ctx, S, E>  // Arc<CompiledModel> + 默认 listeners/interceptors/Clock/Persister/TimerPolicy
StateMachine<Ctx, S, E>    // 运行时：configuration/history/defer/timer/event queues/Ctx/state
```

- 引擎直接持有 `Arc<CompiledModel>`，静态分发
- 运行期不做拓扑变更；支持 `reset` / `restore` / `stop`
- 动态编辑后续通过 `ModelEditor` 重建并原子替换

### 3.6 事件

```rust
#[derive(Clone, Debug, Event)]
enum OrderEvent {
    Pay { amount: u64 },
    Ship,
}

// derive 生成 OrderEventKey { Pay, Ship }
event.key() -> OrderEventKey
```

- `EventEnvelope<E>`：payload + `HeaderMap` + correlation id + timestamp
- `HeaderValue` 是封闭、可序列化枚举：String / I64 / U64 / F64 / Bool / Bytes / Json
- 转移按 `E::Key` 匹配；guard/action 收到完整 `&E`
- unit variant 可直接 `.on(OrderEvent::Ship)`；有 payload 的 variant 用 `.on(OrderEventKey::Pay)`
- defer/持久化要求 `E` 可克隆、可序列化（按 feature）

### 3.7 Builder 与宏

- 状态中心 + 顶层多源转移；状态配置放在状态块内
- v1 精确形态以 M1 测试为准；当前采用状态块闭包：

```rust
let model = CompiledModel::<(), State, Ev>::builder()
    .initial(State::A)
    .state(State::A, |s| {
        s.on(EvKey::Go).to(State::B);
        s.on(EvKey::Note).internal();
    })
    .state(State::B, |_| {})
    .states([State::A, State::B], |t| {
        t.on(EvKey::Reset).to(State::A);
    })
    .build()?;
```

- `statemachine!` 是 chart DSL proc macro，生成 builder 调用，不引入第二套运行时语义
- 编译期做结构性硬错误校验；运行期 `build()` 做完整语义校验与警告
- builder 始终是宏的逃生通道

### 3.8 语义规则

- **RTC**：一个事件处理完（exit/transition/entry、自动转移、deferred recall）才处理下一个；action/listener/interceptor 只能 enqueue，不能递归 send；timer 事件走同一队列
- **失败停止**：任一 action 失败会停止当前 `send` 的 RTC，并清空尚未处理的 follow-up 队列；已提交的 region 结果保留
- **转移选择**：默认 `TransitionConflictPolicy::CHILD`，更深源状态优先，同深度按声明顺序；可选 `PARENT`；region 独立；v1 顺序执行
- **区域顺序**：entry 按 region 声明顺序，exit 按逆声明顺序；每个 event 的 `SendReport` 包含所有当时活动 region 的结果
- **转移种类**：external / internal / local / self；external 退出源到 LCA 再进入目标；internal 不退出/进入；local 目标在源内部时不退出源
- **动作顺序**：计算 LCA → exit（内→外）→ transition action → entry（外→内）→ 成功后提交配置
- **动作槽位**：entry / exit / transition / guard / on_error；core 不提供 `stateDo`，由 tokio adapter 用 `CancellationToken` 实现
- **失败策略**：默认 `Abort`（全部 action 成功才提交配置，失败保持源配置）；可选 `FailForward`；副作用不回滚；多 region 按 region fail-fast
- **Deferred**：活动状态可 defer；子状态 defer 优先于父状态 transition；region accept 优先；FIFO 重放；默认有界 1024 + `Reject`；可选进入 snapshot
- **History**：shallow / deep / default，按 region；退出复合状态时记录；reset 清空；snapshot 包含
- **Timers**：`after(d)` 一次、`every(d)` 周期；绑定 source state visit；exit/stop/reset 取消；stop 保存 remaining 并按 remaining 恢复；`poll_timers(now)` + `next_deadline()`；可选进入 snapshot
- **生命周期**：`Uninitialized` → `Running` → `Stopped` / `Terminated`；显式 `start`；`stop` 暂停；`reset` 清空运行态；`restore` 只在 stopped/uninitialized；`terminate` 只能 reset 退出
- **结果**：`send(...) -> Result<SendReport, SendError>`；`RegionResult` 内含 `Accepted/Denied/Deferred/Failed`；`SendError` 只放致命错误
- **校验**：硬错误见下；警告包括不可达状态/可能被遮住的转移；`ModelVerifier` 可追加规则；`strict()` 升级警告

硬错误（v1 core）：

- 根/区域无 initial；重复 state/region ID；未知 source/target
- history 目标越界；choice 无兜底；junction guard 不完整
- fork/join 区域不匹配；timer 配置非法
- 无 guard 转移之后又出现 guard 转移（死转移）
- 跨 region 直接转移；伪状态配置 entry/exit

### 3.9 持久化、Factory、Service

```rust
MachineSnapshot<S, E, Ctx> {
    format_version, model_fingerprint, machine_id, revision,
    lifecycle, configuration, history, deferred, context, timers
}

trait Persister {
    fn save(&mut self, id, expected_revision, snapshot) -> Result<u64, PersistError>;
    fn load(&mut self, id) -> Result<Option<Snapshot>, PersistError>;
    fn delete(&mut self, id) -> Result<(), PersistError>;
}
```

- `PersistenceMode::{Manual, CommitHook}`
- `CommitHook`：成功 action 后、提交 configuration 前 save；失败则 abort
- revision 乐观并发；`format_version` + `model_fingerprint` 校验；migration hook
- v1：`InMemoryPersister` + serde file persister；Redis/Postgres 后续
- `MachineFactory`：`build(ctx)` / `build_started(ctx)` / `restore(snapshot)`
- `StateMachineService`：`acquire(id) -> MachineLease`（内存复用 / persister load / per-id lease），`release(lease, save)`，`create` / `delete`
- 内部 `Arc<Mutex<StateMachine>>`；sync core，async 包装
- acquire 按 snapshot lifecycle 决定是否自动 start

### 3.10 测试、可观测性、安全、分布式、模型交换

- `statengine-test`：TestHarness（虚拟时钟、send/advance/assert）、TestPlan DSL（多机器、step 报告）、snapshot 断言、`trybuild`、proptest feature
- `statengine-otel`：Listener → tracing spans + metrics + health；OpenTelemetry context 从 HeaderMap 提取/注入
- `statengine-journal`：后续事件日志/replay
- `statengine-auth`：`Authorizer` 钩子（event/transition/action）；默认放行；RBAC/ABAC 适配后续
- `statengine-distributed`：`Ensemble` trait + etcd 首选；leader/lease、共享 snapshot/revision、事件广播；core 单机
- `statengine-scxml`：SCXML 实用子集导入/导出 + Mermaid/DOT；不做 Papyrus XMI/完整解释器
- submachine reference + entry/exit point：后续 `statengine-compose`；v1 预留 `StateInstancePath`

### 3.11 质量基线

- core v1 默认 std，可选 `no_std`（`alloc` + `hashbrown`）；依赖最小化；serde/tracing/tokio/otel 全部 optional 或独立 crate
- API docs 英文；README 与设计说明中英双语
- CI：fmt、clippy -D warnings、test、doc、trybuild、proptest、Miri；Linux/Windows/macOS + MSRV 1.95
- criterion 基准：简单转移热路径零堆分配（无 header/defer/timer），本机 <1µs
- pre-1.0 也遵守 semver；公共 enum `#[non_exhaustive]`；弃用策略 + changelog
- Apache-2.0

## 4. 实现路线图（TDD）

| 里程碑 | 内容 |
|---|---|
| M0 | workspace、CI 骨架、AGENTS.md、测试结构；不写生产行为 |
| M1 | 核心类型、CompiledModel、builder、扁平 external/internal、模型校验；先写规格测试 |
| M2 | RTC、事件队列、send/结果/错误、guard/action/on_error、Abort/FailForward |
| M3 | 层级、区域、LCA、external/local/internal/self、冲突策略（fork/join 顺延到 M4，与伪状态一起） |
| M4a | terminate、choice/junction 及分支校验（已完成） |
| M4b | fork/join、history（已完成）；initial action 顺延到 M5 |
| M4c | deferred events、timer（已完成） |
| M5a | 生命周期、initial action（已完成） |
| M5b | Listener/Interceptor、访问 API 补齐（已完成） |
| M6 | `statemachine!` 宏、trybuild、编译期校验（已完成） |
| M7a | snapshot、ModelFingerprint、Persister、InMemoryPersister、restore（已完成） |
| M7b | CommitHook、MachineFactory、StateMachineService、`on_restore`（已完成） |
| M8a | `statengine-tokio`：TokioClock、timer driver、drain、async service 包装（已完成） |
| M8b | async effects / stateDo（CancellationToken）（已完成） |
| M9 | `statengine-test`：TestHarness、TestPlan、snapshot 断言、trybuild/proptest feature（已完成） |
| M10a | `statengine-otel`：tracing、metrics、health（已完成） |
| M10b | `statengine-auth`：`Authorizer` 授权钩子（已完成） |
| M11a | HeaderMap/EventEnvelope 元数据、core serde feature、`statengine-serde`、FilePersister（已完成） |
| M11b | `#[derive(Event)]`、EventQueue 容量策略（已完成） |
| M11c | stop/start 保留 timer remaining（已完成） |
| M12a | `statengine-scxml` 导出：SCXML / Mermaid / DOT（已完成） |
| M12b | `statengine-scxml` 导入：SCXML 实用子集 → builder（已完成） |
| M13 | `statengine-compose`：runtime submachine host + entry/exit 点（已完成） |
| M14 | `statengine-journal`：事件日志 + replay harness（已完成） |
| M15 | `statengine-distributed`：Ensemble 抽象 + InMemoryEnsemble（已完成） |
| M16a | Deferred 队列容量 + Reject 策略（已完成） |
| M16b | SCXML 层级导出（已完成） |
| M16c | compose 自动事件路由（已完成） |
| M17a | 分布式 service 整合：Ensemble 持久化 + 租约服务（已完成） |
| M17b | typestate 门面 `statengine-typestate`（已完成） |
| M18a | 层级 SCXML round-trip（已完成） |
| M18b | W3C trace context 传播（OTel HeaderMap）（已完成） |
| M19a | FileJournal 后端（已完成） |
| M19b | journal timer 记录（已完成） |
| M20a | tokio 异步分布式服务 + 自动续约（已完成） |
| M21a | `statengine-persist-redb` 嵌入式后端（已完成） |
| M22a | choice/junction 链式解析（已完成） |
| M22b | 队列容量进入 snapshot（已完成） |
| M22c | timer 触发的 choice guard 元数据（已完成） |
| M23a | join 在 start 时扫描（已完成） |
| M23b | FileTimerJournal 文件后端（已完成） |
| M24a | state-slot `on_error`（已完成） |
| M24b | `statengine` 门面包（已完成） |
| M24c | README + CI 基线（已完成） |
| M25a | core `no_std`（alloc + hashbrown）（已完成） |
| M26a | `RedisEnsemble`（Redis 租约/快照/广播）（已完成） |
| M27a | `statengine-persist-redis` 后端（已完成） |
| M28a | `statengine-persist-mysql` 后端（已完成） |
| M28b | `statengine-persist-postgres` 后端（已完成） |
| M28c | `statengine-persist-mongodb` 后端（已完成） |
| M29a | `statengine-distributed` etcd ensemble（已完成） |
| M30a | criterion 热路径基准（已完成） |
| M31a | Factory 默认 Clock（已完成） |
| M32a | Factory 默认 Persister（已完成） |
| M33a | TimerPolicy（周期性 timer 补发策略）（已完成） |
| M34a | ModelEditor / 原子模型替换（已完成） |
| M35a | OTel transition span 嵌套（已完成） |
| M36a | 零分配热路径（SmallVec）（已完成） |
| M37a | 门面完善 + 依赖升级适配（已完成） |
| M38a | 中英 README + API/SDK 文档 + 可运行示例（已完成） |
| M39a | 使用指南 + 适配器手册 + 文档索引（已完成） |
| M40a | GitHub labels 清单 + 同步 workflow（已完成） |
| M41a | GitHub PR 模板（已完成） |
| M42a | GitHub issue 表单（已完成） |
| M43a | release-plz（合 PR 发布 + 首次 token bootstrap + 后续信任发布）（已完成） |
| M44a | 许可证合规：cargo-deny/cargo-about、逐 crate LICENSE/NOTICE、CI 检查/同步（已完成） |
| 后续 | 首次发布与 trusted publishing 实跑（待排期） |

每个里程碑遵循：**Red（行为规格测试）→ Green（最小实现）→ Refactor**；测试不通过不进入下一个里程碑。

## 5. 当前状态

- 设计基线：已确认（Q1–Q39）
- 实现进度：**M43a 完成（release-plz）；远端仓库尚未创建/推送，首次发布待实跑**
- M1 已交付：
  - `CompiledModel<Ctx,S,E>`、`Event` trait
  - 状态中心 builder + 顶层多源转移
  - 扁平 external/internal 转移
  - 模型校验：missing initial、duplicate initial、duplicate state、unknown source/target、external without target
  - `BuildError` 一次返回全部问题
- M2 已交付：
  - 同步 RTC + 事件队列；action 可 `enqueue` follow-up
  - `send` / `SendReport` / `SendError` / `EventOutcome` / `DeniedReason`
  - guard、entry/exit/transition action、transition 级 `on_error`
  - `Abort` 默认 + `FailForward` opt-in
  - `TransitionMeta` / `GuardCtx` / `ActionCtx` / `ActionError`
  - action 失败停止 RTC 并清空 follow-up 队列
- M3 已交付：
  - `CompositeConfig` / `RegionConfig` 层级 builder
  - 复合状态、正交区域、递归初始配置
  - 区域树 `Configuration`（region map + active set）
  - LCA 计算、exit/entry 路径、entry/exit action 顺序
  - external / internal / local / self-transition 语义
  - `TransitionConflictPolicy::{Child, Parent}`，默认 Child
  - 每 region 独立选择与结果；跨 region 直接转移校验
  - 区域校验：missing region initial、duplicate region、composite without regions
- M4a 已交付：
  - `terminate` 伪状态；进入后清空配置、`send` 返回 `SendError::Terminated`
  - `choice` / `junction` 伪状态；分支 guard 按声明顺序、else fallback
  - 分支目标校验、choice 必须 else、pseudo 不能作 initial
  - choice/junction 可以链到 terminate；M22a 起也可链到另一个 choice/junction
- M4b（fork/join + history）已交付：
  - `RegionConfig::history(state, HistoryKind::{Shallow, Deep}, default)`
  - shallow：恢复该 region 最后的活动直接子状态
  - deep：恢复该 region 及其所有后代 region 的记录配置
  - 无历史记录时使用 default；default 校验必须在 history region 内
  - 只在转移提交时记录历史；Abort 失败不记录
  - `MachineBuilder::fork` / `RegionConfig::fork`；fork 目标必须落在共同复合祖先的不同 region
  - fork 使用 restore map 进入全部目标，未指定 region 进入 initial
  - `MachineBuilder::join` / `RegionConfig::join`；当所有 source 同时活跃时自动触发
  - join 在每个事件微步后扫描，支持链式 join（上限 32）；join 结果追加到该事件的 SendReport；M23a 起 start 初始化后也扫描一次
  - join 不能作为 transition target；join target 必须是普通状态
- M4c（deferred events）已交付：
  - `StateConfig::defer(key)` / `CompositeConfig::defer(key)`
  - 当前状态声明 defer 时，无接受转移的事件进入 defer 队列
  - 子状态 defer 阻止父状态 transition（substate 优先）
  - 正交区域中 accept 优先于 defer
  - 离开 defer 状态后，deferred 事件按 FIFO 重放
  - 事件结果为 `EventOutcome::Deferred { position }`
  - defer 队列暂为无界；容量/溢出策略后续补
  - 每次 `send` 的 recall 轮次上限 32，避免循环
- M4c（timer）已交付：
  - `Clock` / `StdClock`；`StateMachine::with_clock` 注入测试时钟
  - `StateConfig::after(d)` / `every(d)`、`CompositeConfig::after/every`
  - timer 绑定 source state entry；exit 取消，re-entry 重新计时
  - 初始配置在 `new` 时 arm；`with_clock` 重新 arm
  - `poll_timers()` 处理所有到期 timer；`next_deadline()` 返回最早 deadline
  - `every` 在源状态仍活跃时重新 arm；external timer 转移不重复 arm
  - timer 转移支持 guard、external/internal/local、伪状态目标
  - join 提交时同步更新 timer
  - `poll_timers` 目前不排空 timer action 里 enqueue 的事件；需要后续 RTC 整合
  - timer 队列暂为内存态，未进入 snapshot；stop/start remaining 在 M5
- M5a（生命周期 + initial action）已交付：
  - `LifecycleState::{Uninitialized, Running, Stopped, Terminated}`
  - `StateMachine::uninitialized` + `start()`；start 从 Uninitialized 执行 initial action 与 entry action
  - `start()` 从 Stopped 恢复，不重跑 initial action；重新 arm timer
  - `stop()` 取消 timer，保留 configuration/history/defer/Ctx；`send`/`poll_timers` 返回 `SendError::NotRunning`
  - `reset()` / `reset_with(ctx)` 回到 Uninitialized，清空运行态，保留或替换 Ctx
  - `terminate` 伪状态同步把 lifecycle 置为 Terminated；`reset` 后可重新 start
  - `MachineBuilder::initial_action`、`RegionConfig::initial_action`
  - `StartError::{AlreadyRunning, Terminated, Action}`；initial action 失败时保持 Uninitialized
  - `StateMachine::new` 仍是 legacy infallible Running 构造，不执行 initial action；需要 initial action/显式生命周期时用 `uninitialized` + `start`
- M5b（Listener/Interceptor + 访问 API）已交付：
  - `Listener<Ctx, S, E>`：`machine_started` / `machine_stopped` / `machine_reset` / `machine_terminated`
  - 事件钩子：`event_received` / `event_accepted` / `event_denied` / `event_deferred`
  - 转移与状态钩子：`transition_started` / `transition_completed` / `state_entered` / `state_exited` / `action_failed`
  - `ListenerCtx::enqueue`：listener 只读 `&Ctx`，只能注入 follow-up 事件，不能递归 send
  - `Interceptor<Ctx, S, E>`：`before_event` 返回 `false` 时事件被阻断，结果为 `DeniedReason::InterceptorBlocked`
  - `after_event` 接收本次 RTC 的 `RegionResult` 列表；`on_error` 在 transition 级 `on_error` 之后触发
  - `before_start` / `after_start` / `before_stop` / `after_stop` 生命周期钩子
  - 注册方式：`with_listener` / `add_listener`、`with_interceptor` / `add_interceptor`
  - 访问 API：`active_states()`、`is_active(&S)`；既有 `configuration()` / `current_state()` / `ctx()` / `model()` / `next_deadline()`
  - state entered/exited 只在转移提交成功后通知；`Abort` 失败不通知状态变化，但会通知 `action_failed`
- M6（`statemachine!` chart macro）已交付：
  - 新 crate `statengine-macros`（proc-macro，依赖 syn 2 / quote / proc-macro2）
  - 语法：`context` / `state` / `event` / `initial` / 可选 `initial_action` / `states: { State::X => { ... } }`
  - 状态项：`entry:` / `exit:` / 可重复 `defer:` / `on Key [if guard] => Target`（可带 `{ action:, on_error: }`）
  - 内转移：`on Key => internal { action:, on_error: }`，状态不变
  - 宏返回 `CompiledModel<Ctx,S,E>` 而不是 `Result`；展开到常规 builder 调用，末尾 `build().expect(...)`
  - 编译期结构校验：空 states、重复 state、未声明的 initial、未声明的转移 target、重复 entry/exit/action/on_error
  - 允许用逗号或分号分隔 header；state 内部各项用逗号分隔
  - `trybuild` 6 个 UI 用例覆盖硬错误与错误定位
  - 层级、区域、伪状态、timer 不在宏 v1 grammar 内，继续用 builder（设计上 builder 始终是逃生通道）
  - 状态引用按 token 文本比较，同一状态在 chart 内需写法一致（如都写 `State::A`）
- M7a（snapshot / Persister / restore）已交付：
  - `ModelFingerprint`：状态/区域拓扑、转移、defer、伪状态、join 的结构 hash + 用户 `model_version`；`MachineBuilder::model_version`
  - 指纹对 HashMap 顺序不敏感：伪状态逐项 hash 后可交换组合
  - `MachineId`：`Arc<str>` newtype，`new` / `as_str` / `Display`
  - `MachineSnapshot<Ctx,S,E>`：format_version、fingerprint、machine_id、revision、lifecycle、configuration、history、deferred、context、timers
  - `TimerSnapshot`：保存 `remaining` 而非绝对 `Instant`；restore 时按新 clock 重新计算 deadline
  - `SNAPSHOT_FORMAT_VERSION = 1`
  - `Persister<Ctx,S,E>`：`save` / `load` / `delete`；`save` 必须按 `expected_revision + 1` 盖版本号并返回
  - `PersistError::{RevisionConflict, Backend}`
  - `InMemoryPersister`：乐观并发 revision、首次保存 expected=0、delete 幂等
  - `StateMachine::snapshot(&MachineId)`（`Ctx: Clone`）、`revision()`
  - `StateMachine::restore` / `restore_with_clock`：校验 format_version 与 model fingerprint；恢复 lifecycle / configuration / history / deferred / ctx / timers
  - `RestoreError::{FormatVersion, ModelFingerprint}`
  - `reset` 不清零 revision，保持持久化版本单调
  - pending event queue 不进入 snapshot
- M7b（CommitHook / Factory / Service）已交付：
  - `PersistenceMode::{Manual, CommitHook}`；`StateMachine::with_persistence(id, persister, mode)`
  - `StateMachine::save()`：手动保存当前快照并推进 revision；未配置时 `PersistError::NotConfigured`
  - CommitHook 在成功 action 后、提交 configuration 前保存；保存失败时 `ActionPhase::Persistence` 失败、配置不提交、RTC 停止
  - CommitHook 覆盖普通转移、内部转移、join、timer 转移、start 初始提交；terminate 快照 lifecycle 为 `Terminated`
  - `FailForward` 与 CommitHook 组合时同样先保存再提交；保存失败不提交并上报持久化错误
  - `MachineFactory`：共享 `Arc<CompiledModel>`、`build` / `build_uninitialized` / `build_started` / `restore` / `restore_with_clock`
  - Factory 默认 listener/interceptor 会附加到每台机器；restore 后调用 interceptor `on_restore`
  - `StateMachineService`：`create` / `acquire` / `release` / `delete`；内存缓存 + persister load
  - `MachineLease`：`id` / `with_machine` / `send`
  - Service 为机器附加 CommitHook 持久化；`acquire` 仅对 `Uninitialized` 快照自动 start，`Stopped` 保持停止
  - `ServiceError::{NotFound, AlreadyExists, Persist, Restore, Start}`
  - `StateMachine::new_shared` / `uninitialized_shared` / `restore_shared_with_clock`
  - 持久化失败不做 action 副作用回滚；与设计一致
  - Factory 尚未携带默认 Clock/Persister/TimerPolicy；clock 由调用方传入，Service 使用 `StdClock`
  - Service 固定 CommitHook；`release` 保留内存缓存；`delete` 不撤销已发出的 lease
- M8a（tokio timer driver + async service）已交付：
  - core `StateMachine::drain()`：处理已排队事件（timer action / listener enqueue），结果全部计入 `follow_ups`
  - `send` 重构为内部 `pump(primary)`，`drain` 复用同一 RTC 循环
  - 新 crate `statengine-tokio`
  - `TokioClock`：以 `tokio::time::Instant` 为时间源，paused-time 测试与 driver 一致
  - `TokioMachine::spawn`：driver task 独占机器；`send` / `poll_timers` / `shutdown`
  - driver 自动 `sleep_until(next_deadline)`，到期 `poll_timers()` 后 `drain()`
  - 命令与 timer 触发串行化，不会并发处理
  - `DriverError::{Disconnected, Machine(SendError)}`
  - `AsyncStateMachineService` / `AsyncMachineLease`：tokio mutex 串行化 service 操作
  - paused-time 测试覆盖自动 timer、timer action 事件排空、terminate 错误传播
  - driver 自动 poll 的错误被忽略（终止/非运行后不再有 timer）
  - async service 是同步内核的薄包装，长 action 会占用执行线程
  - stateDo / async effect 在 M8b 补齐
- M8b（stateDo / async activities）已交付：
  - `StateActivities<S,E>`：`state_do(state, factory)` 注册状态活动
  - 活动工厂签名 `Fn(CancellationToken) -> impl Future<Output=()>`；adapter 负责 `Box::pin`
  - 状态进入时 `tokio::spawn` 活动；任务内 `select!` 同时等待活动完成与 token 取消
  - 状态退出、machine stop/reset/terminate 时取消
  - `Drop for StateActivities` 兜底取消全部活动
  - `TokioMachine::spawn_with_events(machine, mpsc::Receiver<E>)`：把活动产出的事件送进机器
  - paused-time 测试覆盖：entry 启动/exit 取消、stop 取消、活动事件驱动转移
  - 活动不直接拿 `&Ctx`；共享状态由闭包捕获
  - `start`/`stop` 需在 tokio runtime 内调用（活动使用 `tokio::spawn`）
  - 不做 RTC 内的 await action；async 副作用统一走状态活动
- M9（`statengine-test`）已交付：
  - 新 crate `statengine-test`
  - `VirtualClock`：手动推进时间；`TestHarness` 把它注入 machine
  - `TestHarness::{new, with_clock, uninitialized, uninitialized_with_clock}`
  - `send` / `start` / `stop` / `reset` / `advance`
  - `advance` = 推进虚拟时间 + `poll_timers` + `drain`，返回 `AdvanceReport`（timers/follow_ups）
  - `assert_state` / `assert_active` / `assert_inactive` / `assert_lifecycle`
  - `assert_snapshot(id, closure)`：对 `MachineSnapshot` 做断言
  - `TestPlan`：多台同类型机器共享一个虚拟时钟
  - `PlanStep::{send, advance}`；`TestPlan::run` 返回 `PlanReport`，每步含 `PlanStepReport`
  - advance 步骤按机器名排序生成 per-machine `AdvanceReport`，保证报告确定性
  - `PlanError::{UnknownMachine, Send}`
  - 可选 feature `trybuild`：re-export `trybuild::TestCases`
  - 可选 feature `proptest`：re-export proptest，提供 `prop::duration_ms(range)`
  - proptest 属性测试：timer 恰好在 deadline 触发
- M10a（`statengine-otel`）已交付：
  - 新 crate `statengine-otel`
  - `Telemetry` 实现 `Listener`，可克隆共享同一份计数器
  - `tracing` 事件：machine 生命周期、event received/accepted/denied/deferred、state entered/exited、action failed
  - 每个 transition 建立 `statengine.transition` span，completed/failed 时关闭
  - `TelemetryHealth`：事件/转移/状态/生命周期计数 + `last_error`
  - `Telemetry::health()` 返回当前快照
  - OpenTelemetry 导出通过 `tracing` → OTel subscriber 桥接
  - 4 个测试覆盖 accepted、denied/deferred、action failure、lifecycle
  - 未直接依赖 OpenTelemetry SDK；OTel 上下文/HeaderMap 提取在 M18b 提供
  - span 以 `from->to` 作为 key，单机串行场景下稳定；同一转移的嵌套尚未建模
- M10b（`statengine-auth`）已交付：
  - core `Authorizer<Ctx,S,E>` trait：`authorize_event` / `authorize_transition`，默认放行
  - `StateMachine::with_authorizer`
  - 事件授权在 interceptor 之后、event 处理之前执行；拒绝结果为 `DeniedReason::AuthorizationDenied`
  - 转移授权在选中 transition 后、`transition_started`/action 之前执行
  - 覆盖 event / timer / internal / join 转移；join 被拒时记录 Denied 并跳过
  - 新 crate `statengine-auth`：`AllowAll`、`FnAuthorizer`、`AuthorizerBuilder`
  - `AuthorizerBuilder::event(predicate)` / `transition(predicate)`；未提供的谓词放行
  - RBAC/ABAC/OPA 适配后续
  - 4 个测试覆盖 AllowAll、event deny、transition deny、transition allow
  - action 级授权暂未单列；transition 级授权已覆盖其 entry/exit/action
  - 授权策略不进入 snapshot；由外部策略提供
  - 同一 region 的选中转移被拒后不会回退到其他候选
- M11a（HeaderMap + serde + FilePersister）已交付：
  - `HeaderValue`：String / I64 / U64 / F64 / Bool / Bytes / Json（JSON 文本）
  - `HeaderMap`：insert/get/remove/iter
  - `EventEnvelope` 增加 headers / correlation_id / timestamp_millis 与 builder 方法
  - `TransitionMeta.headers`：guard/action 可通过 `ctx.meta.headers` 读取事件元数据
  - event 的 guard/action 能拿到 headers；choice guard、timer/join 暂为 None
  - core 可选 feature `serde`：HeaderValue/HeaderMap/EventEnvelope/Configuration/RegionId/RegionKey/TransitionId/LifecycleState/ModelFingerprint/MachineId/MachineSnapshot/TimerSnapshot
  - `PersistError::backend` / `revision_conflict` 供外部 persister 构造错误
  - 新 crate `statengine-serde`
  - `ExtendedState`：JSON map 包装，serde 透明
  - `FilePersister`：每台机器一个 JSON 文件；MachineId 十六进制编码文件名；revision 乐观并发；delete 幂等
  - re-export `serde` / `serde_json` / HeaderMap / HeaderValue
  - 6 个测试：envelope 元数据、guard/action headers、snapshot JSON round-trip、FilePersister revision、ExtendedState
  - FilePersister 直接覆盖写文件，非原子写；后续可换 temp+rename
  - snapshot 反序列化要求 S: Eq + Hash（RegionKey HashMap）
  - FilePersister 的 `load`/`delete` 在无类型上下文时需显式指定 `Persister<Ctx,S,E>`
  - OTel context 从 HeaderMap 提取仍待补
- M11b（`#[derive(Event)]` + EventQueue 容量）已交付：
  - `#[proc_macro_derive(Event)]`：为 enum 生成 `<EventName>Key` 单元 key enum
  - 支持命名/元组/unit variant、泛型 enum、原 enum 可见性
  - key enum 派生 Clone/Copy/Debug/PartialEq/Eq/Hash，并带 `#[allow(dead_code)]`
  - 非 enum 输入产生编译错误；新增 trybuild UI 用例
  - `DEFAULT_EVENT_QUEUE_CAPACITY = 1024`
  - `StateMachine::with_event_queue_capacity`
  - 主事件在队列已满时直接返回 `SendError::EventQueueFull`
  - action/listener enqueue 溢出时标记 overflow；pump/poll_timers 检测后清空队列并返回 `EventQueueFull`
  - drain/recall 路径同样检测溢出
  - 溢出是致命错误；已提交的配置保留（与失败停止语义一致）
  - 7 个默认测试 + 1 个 UI 用例
  - derive 生成的 impl 固定引用 `::statengine_core`；key 名称固定为 `<Event>Key`
  - deferred 队列仍为无界；event 队列容量在 M22b 起进入 snapshot
- M11c（timer remaining）已交付：
  - `StateMachine` 新增 `suspended_timers: Vec<TimerSnapshot<S>>`
  - `stop` 把活动 timer 转成 remaining duration 保存，然后清空活动 timer
  - `start` 从 Stopped 恢复时用 `now + remaining` 重新 arm
  - `reset` 清空 suspended timers
  - `with_clock` 在 Stopped 状态保留 suspended timers（不激活），start 时按新 clock 恢复
  - Stopped snapshot 保存 suspended remaining；restore 成 Stopped 时保持 suspended
  - Running snapshot 仍保存活动 timer 的 remaining
  - 4 个测试：stop/start、reset、替换 clock、Stopped snapshot restore
- M12a（`statengine-scxml` 导出）已交付：
  - core 结构访问器：`PseudoStateKind`、`CompiledModel::pseudo_states` / `pseudo_state_kind`
  - core `TimerTrigger` 与 `TransitionDef::timer_trigger`
  - 新 crate `statengine-scxml`
  - `to_mermaid(model, state_name, event_name)`：composite/region 子图、伪状态形状、timer 标签
  - `to_dot(...)`：节点形状（choice diamond、fork/join box、history circle、terminate doublecircle）与边
  - `to_scxml(...)`：flat 结构导出；history/final 使用标准 SCXML 元素；timer 用 `__after_<ms>ms` / `__every_<ms>ms` 事件名
  - choice/junction/fork/join 在 SCXML 中导出为占位 `<state>` 元素
  - guard/action/context 不导出（结构导出）
  - 7 个测试覆盖 Mermaid 初始/转移、composite/region、timer、DOT 形状、SCXML states/final/history
  - SCXML 导出当前是扁平结构，层级不保留；导入在 M12b
- M12b（`statengine-scxml` 导入）已交付：
  - core：`MultiSourceConfig::after/every`（导入器需要多源 timer 转移）
  - core：`HistoryKind::shallow/deep` 构造器（非 exhaustive enum 的外部构造入口）
  - `from_scxml(xml, state_mapper, event_mapper) -> Result<CompiledModel, ScxmlError>`
  - 支持：`<scxml initial>` / `<initial>`、`<state>`、`<parallel>`、`<final>`、`<history>`、`<transition event target type="internal">`
  - 多事件 `event="a b"` 展开为多条转移
  - timer token `__after_<ms>ms` / `__every_<ms>ms` 还原为 after/every 转移
  - targetless transition → internal；`type="internal"` + target → local
  - 拒绝：`cond`、transition actions、`<onentry>/<onexit>`、datamodel/script/invoke、eventless transitions、DOCTYPE、未知属性
  - 两阶段构建：先声明 state/region/history/final，再通过 multi-source 追加转移
  - root initial 缺省时取第一个 state/parallel
  - `ScxmlError::{Xml, Unsupported, MissingAttribute, MissingInitial, Build}`
  - 8 个测试，含 flat 导出→导入 round-trip
  - M12b 时 SCXML 导出是扁平结构，只有 flat 模型能忠实往返（M16b 层级导出、M18a 层级 round-trip 已补齐）
  - `<parallel>` 的子状态被建模为“区域根状态”，比 SCXML 多一层活动状态
  - 不支持 ECMAScript/datamodel/完整 SCXML 解释器
- M13（`statengine-compose`）已交付：
  - 新 crate `statengine-compose`
  - `SubmachineHost<Ctx,S,E>` 放入父机器 Ctx
  - entry 点：`enter` / `enter_shared` / `enter_with_clock`（uninitialized + start，执行 child initial actions）
  - exit 点：`exit` 取出并丢弃 child；`stop` 暂停但保留
  - `forward` / `poll_timers` / `drain` / `current_state` / `next_deadline`
  - `HostError::{NotActive, AlreadyActive, Start, Send}`
  - `is_active` 仅在 child Running 时为真
  - 父 entry/exit action 负责启动/清理 child；父 action 负责转发事件
  - child 完成可通过父 action 检查 child 状态后 `enqueue` 父事件（exit point 手动路由）
  - 5 个测试：enter/forward/exit、double enter、child timer、父子生命周期与完成事件、re-entry fresh state
  - runtime 组合，不扁平化模型；父子 S/E/Ctx 类型独立
  - child timer 需父侧显式 `poll_timers`；不会自动同步父 driver
  - child 事件到父事件的自动路由/entry-exit point 映射在 M16c 提供；M13 时由 action 手写
- M14（`statengine-journal`）已交付：
  - 新 crate `statengine-journal`
  - `JournalEntry<E>`：sequence + `EventEnvelope<E>`（headers 保留）
  - `Journal<E>` trait：`append` / `entries` / `clear`
  - `JournalError::{Backend}` + `JournalError::backend`
  - `InMemoryJournal`：内存实现，sequence 递增，clear 重置
  - `JournaledMachine`：成功 `send` 后记录事件；`JournaledError::{Send, Journal}`
  - `replay_started(model, ctx, journal)`：uninitialized + start，按序重放
  - `ReplayOutcome`：machine + events_replayed
  - `ReplayError::{Journal, Start, Send, Action}`
  - action 失败会中止 replay 并返回 `ReplayError::Action`
  - 6 个测试：metadata、state/ctx 重放、send error、action error、journal failure、sequence/clear
  - 只记录显式 `send`；timer 触发在 M19b 通过独立的 `TimerJournal` 记录；join / initial 配置不记录
  - journal 写入发生在 send 成功之后，非原子；失败时机器已推进
  - 文件 journal 后端在 M19a 提供；远端后端后续
- M15（`statengine-distributed`）已交付：
  - 新 crate `statengine-distributed`
  - `MemberId`、`Lease`（machine/owner/expires_at/ttl）
  - `EnsembleError::{Backend, RevisionConflict}`
  - `Ensemble<Ctx,S,E>` trait：acquire/renew/release/leader/save/load/broadcast/receive
  - `InMemoryEnsemble`：进程内共享集群状态；`join` 共享 state/clock；`with_clock` 支持手动时间
  - lease 互斥、TTL 过期、renew 延长、release、陈旧 release 不覆盖新 lease
  - 共享 snapshot + 乐观 revision
  - broadcast 事件按成员游标投递一次，包含发送者
  - 6 个测试
  - 仅进程内实现；etcd/Redis 适配后续
  - 分布式 service/leader-only 执行整合在 M17a 提供
  - 无 membership/failure detection
- M16a（Deferred 容量 + Reject）已交付：
  - `DEFAULT_DEFERRED_QUEUE_CAPACITY = 1024`
  - `StateMachine::with_deferred_queue_capacity`
  - deferred 队列满时不再入队；defer region 结果为 `DeniedReason::DeferredQueueFull`
  - 非 defer region 保持原有 `NoMatchingTransition` / `GuardsRejected`
  - 拒绝不会影响已有 deferred 事件的 recall
  - 3 个测试：容量边界、零容量、拒绝后 recall
  - 容量配置在 M22b 起进入 snapshot；旧 JSON 快照通过 serde default 使用默认容量
- M16b（SCXML 层级导出）已交付：
  - core 新增 `pseudo_regions` 与 `CompiledModel::pseudo_state_region`
  - fingerprint 纳入 pseudostate 所属 region
  - SCXML 导出保留 composite/region 层级：
    - 单 region composite：children 直接嵌套
    - 多 region：`<parallel>` + 每个 region 一个 wrapper `<state id="Parent__region" initial="...">`
    - history/final 放进所属 region
    - choice/junction/fork/join 占位 `<state>` 放入所属 region
    - transitions 写在 source 元素内
  - 缩进稳定，导出可读
  - 2 个新测试：composite 嵌套顺序、parallel region wrapper
  - SCXML 导出测试 9 个全部通过
  - wrapper ID 为合成 ID，不参与运行时状态
  - 层级导出 → 导入的 round-trip 在 M18a 补齐
- M16c（compose 自动事件路由）已交付：
  - `SubmachineHost<Ctx,S,E,Out = ()>` 增加父事件输出类型；默认 `()` 保持原三参数 API
  - `entry_point(parent_event, child_event)`：按父事件 key 映射子事件，重复注册同 key 覆盖
  - `forward_parent(&parent_event)`：命中 entry point 时自动转发；无映射返回 `Ok(None)`；有映射但未激活返回 `HostError::NotActive`
  - `exit_point(child_state, parent_event)`：child 到达该状态时排队父事件
  - exit point 在 enter/forward/poll_timers/drain 后自动同步；只在“进入该状态”时触发一次，停留不重复
  - `take_routed()` 取走排队事件；`flush(ActionCtx)` 直接入父机器 RTC
  - `exit()` 清空该 child 会话的 pending routed 事件
  - 4 个新测试：entry 路由、exit 一次性与会话清理、timer 触发 exit、父机器端到端自动完成
  - compose 测试总计 9 个
  - 已知边界：exit point 按 child 状态而非 child 事件路由；同一 RTC 内多次经过 exit state 只观测最终状态；flush 需父 action 显式调用
- M17a（分布式 service 整合）已交付：
  - `Ensemble::renew_lease(&lease)`：默认返回“不支持”的 backend 错误；`InMemoryEnsemble` 返回刷新后的 `Lease`，供服务跨心跳保持 leadership
  - `EnsemblePersister<En>`：实现 core `Persister`，`save`/`load` 委托 ensemble；revision 冲突映射为 `PersistError::RevisionConflict`；`delete` 报 backend 错误
  - `DistributedService<Ctx,S,E,En>`：
    - `new(factory, ensemble, ttl)` / `member`
    - `acquire(id, ctx)`：先取 ensemble 租约；无快照时用 `ctx` 新建并 start，有快照时 restore（`ctx` 忽略）；自动附加 `CommitHook` + `EnsemblePersister`；`Uninitialized` 快照自动 start；失败路径释放租约
    - `send` / `release(id, save)` / `renew` / `leader` / `broadcast` / `receive`
    - `renew` 返回 `false` 时移除本地持有，后续 `send` 为 `NotHeld`
    - `release` 即使最终 save 失败也释放租约
  - `DistributedLease`：`id` / `with_machine` / `send`
  - `DistributedError::{LeaseDenied, NotHeld, Ensemble, Persist, Restore, Start, Send, Backend}`
  - 4 个新测试：租约互斥、release 后快照共享、renew 刷新与过期交接、broadcast/receive
  - 已知边界：`renew_lease` 需要适配器实现；`EnsemblePersister::delete` 不支持；CommitHook 每个成功 RTC 步都会写 ensemble（snapshot 写入频率高）；广播事件不会自动注入机器
- M17b（typestate 门面）已交付：
  - 新 crate `statengine-typestate`
  - `StateTag<S>` trait：`fn state() -> S`，把 marker 类型映射到运行时状态
  - `TypedMachine<Ctx,S,E,Tag>`：包装 `StateMachine`，跟踪 root 状态；运行时枚举仍是真源
  - 构造：`from_machine` / `uninitialized` / `new` / `started`，构造时校验 tag 与运行时状态
  - `fire::<Next>(event)`：send 后校验目标状态并 retag，返回 `(TypedMachine<Next>, SendReport)`
  - `send(event)`：要求状态保持不变，适用于 internal/self 转移
  - 不匹配时 `FacadeError::StateMismatch` 同时返回 machine 与 send report；machine 以 `Box` 保存避免大 error
  - `FacadeError::{Start, Send, StateMismatch}`；`into_inner` / `machine` / `machine_mut` / `state`
  - `state_tag!` 宏：为 unit 状态 variant 生成 marker + `StateTag` impl
  - 7 个测试：初始 tag、fire retag、目标不匹配恢复、internal 保持 tag、状态变化报错、构造 tag 不匹配、致命 send 错误恢复
  - 已知边界：tag 只跟踪 root region，层级机器不反映子区域状态；`fire`/`send` 是运行时校验而非编译期事件可用性检查；restore 场景需用 `from_machine` 包装
  - 2 个 doctest 标记为 ignore，未参与编译
- M18a（层级 SCXML round-trip）已交付：
  - `from_scxml` 识别 `<parallel>` 下形如 `<Parent>__<region>` 的合成 wrapper（State、带 `initial`、含子状态）
  - wrapper 折叠为 region：region id 取 `Parent__` 后缀，initial 取 wrapper initial，wrapper children 成为 region 状态
  - 非该命名约定的 SCXML parallel 子状态仍作为 region root，保持标准语义
  - 单 region composite 已可往返（M16b 导出 + 现有递归导入）
  - transitions 仍按 source 归属，不受 wrapper 折叠影响
  - 3 个新测试：单 region composite（含 history）round-trip（导出字符串相等 + 行为）、parallel round-trip（字符串相等 + 行为）、非 wrapper parallel 子状态保持 region root
  - 已知边界：choice/junction/fork/join 导出为占位 `<state>`，导入后成为普通状态，不可忠实往返；wrapper 识别依赖命名约定；wrapper 自带 transition 时因未声明而 build 失败
- M18b（W3C trace context 传播）已交付：
  - `statengine-otel` 新模块 `trace`：`TraceContext`、`TraceError`
  - `TraceContext::parse_traceparent`：仅支持 version `00`；trace id 32 位、span id 16 位小写十六进制且非零；flags bit0 为 sampled；version 00 不允许额外段
  - `traceparent()` / `trace_id_hex()` / `span_id_hex()` / `new`（拒绝零 id）/ `with_trace_state`
  - `TraceContext::extract(&HeaderMap)` 读取 `traceparent` + `tracestate`；非法或缺失返回 `None`
  - `TraceContext::inject(&mut HeaderMap)` 写入 `traceparent`；有 tracestate 时写入，无则移除陈旧值
  - `Telemetry::transition_started` 从 `meta.headers` 提取上下文，transition span 增加 `trace_id` / `parent_span_id` / `sampled` 字段；无有效头时 span 不带这些字段
  - 5 个新测试：traceparent round-trip、tracestate 保留与陈旧清理、非法 traceparent、span 字段提取、无头负例
  - 测试使用自定义 `tracing::Subscriber` 捕获 span 字段，未引入新依赖
  - 已知边界：不支持 version 00 以外；tracestate 仅透传不校验；只记录父 span id，不生成子 span id，也不直接设置 tracing parent（由用户的 OTel subscriber 桥接）
- M19a（FileJournal 后端）已交付：
  - `statengine-journal` 新增 `FileJournal<E>`：单文件 JSON Lines 日志，每行 `{sequence, event}`
  - `EventEnvelope` 通过 core `serde` feature 序列化，headers/correlation/timestamp 一并持久化
  - 首次访问从文件恢复下一个 sequence；重新打开 journal 后继续编号
  - `append` 懒创建文件（必要时创建父目录）；`entries` 全量读取并逐行解码；`clear` 删除文件并重置 sequence
  - 文件缺失视为空 journal；格式错误返回 `JournalError::Backend`
  - `Journal<E>` impl 要求 `E: Serialize + DeserializeOwned`
  - journal crate 增加 serde/serde_json 依赖，core 启用 serde feature
  - 5 个新测试：payload+headers round-trip、reopen 继续 sequence、clear、非法行、`replay_started` 集成
  - 已知边界：单写者假设，无跨进程锁；非原子追加；sequence 缓存不会感知其他写入者
- M19b（journal timer 记录）已交付：
  - `TimerRecord<S>`：from / to / trigger（`TimerTrigger`），`TimerEntry<S>`：sequence + record
  - `TimerJournal<S>` trait：`append_timer` / `timer_entries` / `clear_timers`
  - `InMemoryTimerJournal<S>`：进程内实现，sequence 递增、clear 重置
  - `JournaledMachine::with_timer_journal(journal)` 安装内部 listener 观察 timer 转移
  - `JournaledMachine::poll_timers()` 在 poll 成功后把观察到的 timer 转移写入 timer journal
  - timer 记录与事件 journal 相互独立；未配置 timer journal 时 poll 正常且不记录
  - 4 个新测试：poll 记录 from/to/trigger（事件 journal 为空）、无 timer journal 静默、send 不产生 timer 记录、内存 timer journal 序列与清空
  - 已知边界：只记录经 `JournaledMachine::poll_timers` 的 timer；tokio driver 或直接 `machine_mut().poll_timers()` 会绕过；`replay_started` 不重放 timer 记录；文件后端在 M23b 提供
- M20a（tokio 异步分布式服务）已交付：
  - `statengine-tokio` 新增 `distributed` 模块，依赖 `statengine-distributed`
  - `AsyncDistributedService<Ctx,S,E,En>`：`new` / `member` / `acquire` / `send` / `renew` / `release` / `leader` / `broadcast` / `receive`；tokio mutex 串行化
  - `AsyncDistributedLease`：`id` / `with_machine` / async `send`
  - `acquire_with_renewal(id, ctx, interval)`：spawn 续约任务按 interval 调用同步 `renew`；续约失败即停止；`release` 取消对应 token
  - 3 个新测试：异步 acquire/send/release 交接、paused-time 自动续约保持 leadership（释放后可接管）、手动 renew 过期上报
  - 续约测试用 `TokioClock` 作为 ensemble clock，paused-time 与 tokio 定时器一致
  - 已知边界：续约任务依赖 tokio runtime，`interval` 必须非零；只统计续约失败后的本地状态由 `DistributedService::renew(false)` 移除，任务本身不额外清理；同步引擎仍在 async 调用线程上执行
- M21a（`statengine-persist-redb` 嵌入式后端）已交付：
  - 新 crate `statengine-persist-redb`，依赖 redb 5（纯 Rust，无外部服务）
  - `RedbPersister<Ctx,S,E>::open(path)` 创建/打开数据库并确保 `snapshots` 表存在
  - 实现 core `Persister`：快照 JSON 序列化，key 为 `MachineId` 字符串
  - `save` 在写事务中读取现有 revision、校验 expected、写入 `snapshot.with_revision(next)` 并返回 next
  - `load` 读事务；`delete` 幂等
  - redb 错误映射为 `PersistError::Backend`；revision 不匹配映射为 `PersistError::RevisionConflict`
  - serde bounds：Ctx/S/E 需 `Serialize + DeserializeOwned`，S 还需 `Eq + Hash`
  - 5 个新测试：save/load（配置与 ctx）、revision 冲突、delete 幂等、重开数据库、`StateMachine::restore` 集成
  - 已知边界：每个 `open` 一个 `Database`（redb 文件锁，跨进程共享需自行协调）；整块 JSON 快照，无增量存储；只存快照，不含事件日志
- M22a（choice/junction 链式解析）已交付：
  - `resolve_target` 对 choice/junction 分支递归解析：支持 choice→choice、junction→choice、choice/junction→terminate 链
  - 链上每个 choice 按声明顺序求 guard，else 兜底；meta 仍指向原始 transition/source
  - 校验允许分支目标为 choice/junction/terminate；fork/join/history 仍不能作为分支目标
  - 新增 `IssueCode::PseudoTargetCycle`：构建期 DFS 检测 choice/junction 环；自环仍由 `UnsupportedPseudoTarget` 拒绝
  - 3 个新测试：嵌套 guard 链（C1→C2→D）、junction 链到 terminate、环拒绝
  - 已知边界：链式解析递归深度由模型规模决定；`meta.trigger` 在 M22c 起传递实际触发类型
- M22b（队列容量进入 snapshot）已交付：
  - `MachineSnapshot` 新增 `event_queue_capacity` / `deferred_queue_capacity` 字段与访问器
  - `build_snapshot` 写入容量；`save` / `snapshot` 从机器读取；CommitHook 从 `PersistenceState` 缓存的容量读取
  - `with_persistence` 捕获当前容量；`with_event_queue_capacity` / `with_deferred_queue_capacity` 在已附加 persistence 时同步更新缓存
  - `restore` 用 `EventQueue::with_capacity` 与快照的 deferred 容量恢复
  - `SNAPSHOT_FORMAT_VERSION` 保持 1；两个新字段带 serde default（1024），旧 JSON 快照仍可反序列化
  - 3 个新测试：event 容量经 snapshot/restore 保留（仍触发 `EventQueueFull`）、deferred 容量保留（仍 `DeferredQueueFull`）、CommitHook 快照记录容量（先 with_persistence 后设容量）
  - 已知边界：容量是机器配置而非运行时状态；restore 后再次调用容量 setter 会以新值覆盖快照中的值
- M22c（timer 触发的 choice guard 元数据）已交付：
  - `resolve_target` 新增 `trigger: TriggerKind` 参数，并透传给 choice/junction 分支 guard 的 `TransitionMeta`
  - 递归 choice 链上的每个 guard 都看到实际触发类型（`Event` / `Timer`）
  - timer 触发的 choice guard 中 `meta.event` 仍为 `None`（与事件触发区分）
  - 2 个新测试：timer → choice guard 断言 `TriggerKind::Timer`；event → choice guard 断言 `TriggerKind::Event`
  - 已知边界：fork/join/history 解析不评估 guard，`trigger` 仅对 choice/junction 分支可见
- M23a（join 在 start 时扫描）已交付：
  - `start()` 从 Uninitialized 初始化配置、置为 Running、re-arm timers 后，在 CommitHook 初始保存前调用一次 `fire_joins`
  - Abort 策略下启动期 join action 失败 → `StartError::Action`，机器回滚到 `Uninitialized`（清空 configuration/history/deferred/event queue/timers/suspended），与 initial action 失败一致
  - FailForward 下 join 失败只经 listener 报告，start 仍成功（配置已提交）
  - join action enqueue 的 follow-up 事件留在队列，下次 `send`/`drain` 处理
  - 启动期 join 的 transition/state 通知发生在 `machine_started` 之前
  - 2 个新测试：初始配置两 region 的 join sources 同时活跃 → start 后到达 Done；Done entry 失败 → start 失败并回到 Uninitialized
  - 已知边界：CommitHook 下启动期 join 可能产生中间快照；启动期 join 通知先于 `machine_started`
- M23b（FileTimerJournal 文件后端）已交付：
  - `statengine-journal` 新增 `FileTimerJournal<S>`：单文件 JSON Lines，每行 `{sequence, record}`
  - 懒创建文件（必要时创建父目录）；首次访问从文件恢复 sequence；重开后继续编号
  - `timer_entries` 全量读取逐行解码；`clear_timers` 删除文件并重置 sequence；坏行返回 `JournalError::Backend`
  - `TimerRecord<S>` 增加 serde derive；core `TimerTrigger` 在 `serde` feature 下可序列化
  - 4 个新测试：After/Every 与 `to=None` round-trip、重开续号、坏行、`JournaledMachine::poll_timers` 写入文件后重开读取
  - 已知边界：单写者假设、非原子追加；timer 记录仍不参与 `replay_started`
- M24a（state-slot `on_error`）已交付：
  - `StateConfig::on_error` / `CompositeConfig::on_error`：状态级错误处理器
  - `StateBehavior.on_error` 由 builder 收集
  - entry/exit action 失败时先运行状态自身 `on_error`（`ActionPhase::ErrorHandling`，meta 与原失败动作相同），随后仍走 transition 级 `on_error`
  - 状态处理器不吞错误：转移仍报 `Failed`；处理器自身失败时其错误替换原错误并标注 `ErrorHandling`
  - 覆盖普通转移与 join 转移的 entry/exit 路径
  - 3 个新测试：entry 失败、exit 失败、状态处理器先于 transition 处理器
  - 已知边界：initial / region initial action 失败仍直接 `StartError`（不经状态 `on_error`）；pseudo state 无 entry/exit，故无该槽位
- M24b（`statengine` 门面包）已交付：
  - 新 crate `statengine`：core 在根级 re-export（`StateMachine`、`Event` trait 等），可选适配器作为模块 re-export
  - 默认 feature `macros`；可选 `serde` / `test` / `tokio` / `otel` / `auth` / `scxml` / `compose` / `journal` / `distributed` / `persist-redb` / `typestate`；`full` 聚合
  - `pub use statengine_core as core` 供宏解析；根级 `Event` trait 与 `Event` derive 在类型/宏两个命名空间共存
  - 宏 crate 引入 `proc-macro-crate`：优先解析 `statengine-core` 直接依赖，否则解析 `statengine` 并生成 `::statengine::core` 路径
  - `statemachine!` 与 `#[derive(Event)]` 在只依赖门面包时可用（门面包自身集成测试验证）
  - 12 个冒烟测试（默认 1 + feature 11）：core+macros、serde snapshot、test harness、tokio driver、otel、auth、scxml、compose、journal、distributed、persist-redb、typestate
  - `cargo test -p statengine --all-features` 全绿；`clippy -p statengine --all-features` 通过
  - 已知边界：serde 自定义 derive 仍需用户直接依赖 `serde`（serde derive 宏的常规限制）；底层 crate 仍需随门面包发布（Cargo 对 path 依赖的发布要求）
- M24c（README + CI 基线）已交付：
  - 根 `README.md` 双语（英文 + 中文）：单一依赖 `statengine`、feature 表、快速开始、能力要点、工作区结构、质量门禁
  - README 明确只有 `statengine` 是对外入口，`statengine-*` 为实现细节
  - 门面包 `Cargo.toml` 增加 `readme = "../../README.md"`
  - `.github/workflows/ci.yml`：fmt、clippy（含门面包 all-features）、三平台 test（workspace + 门面包 all-features + statengine-test 特型）、doc（默认 + 门面包 all-features）、MSRV 1.95 `cargo check`、nightly Miri（core）
  - 已知边界：CI 未在本机实际执行；Miri 任务按基线加入但本地未验证，若 CI 失败需调整（例如测试子集或 isolation 标志）
- M25a（core `no_std`）已交付：
  - core 在 `std` feature 关闭时使用 `#![no_std]` + `alloc`；`no_std` feature 引入 `hashbrown` 作为 `HashMap`/`HashSet`
  - `compat` 模块统一 std/alloc 的 `Box`/`Vec`/`String`/`ToString`/`Arc`/`VecDeque`/`format`/`vec`
  - `Instant` 在 std 下仍为 `std::time::Instant`（公共 API 不变）；no_std 下为基于 `Duration` 的单调类型，支持 `+ Duration` 与 `saturating_duration_since`
  - `StableHasher`（FNV-1a）替代 `DefaultHasher`，fingerprint 在 std/no_std 下一致（数值与旧版不同；pre-1.0）
  - `StdClock`、`StateMachine::new` / `uninitialized` / `restore` / `new_shared` / `uninitialized_shared`、`MachineFactory::build*` / `restore`、`service` 模块在 std 下才提供
  - 新增带时钟构造：`new_with_clock` / `new_shared_with_clock` / `uninitialized_with_clock` / `uninitialized_shared_with_clock`；`MachineFactory::{build_with_clock, build_uninitialized_with_clock, build_started_with_clock}`
  - 门面包新增 `std`（默认）与 `no_std` feature 透传；facade lib 在 `no_std` 下 `#![no_std]`
  - 验证：`cargo check -p statengine-core --no-default-features --features no_std`、`cargo check -p statengine --no-default-features --features no_std[,macros] --lib`、两种模式 clippy/doc；std workspace 238 测试不变
  - 已知边界：`serde` feature 仍依赖 std 依赖（未做 no_std serde）；service/MachineLease 在 no_std 不可用；`alloc` 仍是必需；no_std 用户必须提供 `Clock`
- M26a（`RedisEnsemble`）已交付：
  - `statengine-distributed` 新增 feature `redis`：同步 redis 0.27 客户端 + serde/serde_json + core/serde
  - `RedisEnsemble<Ctx,S,E>`：`connect` / `with_clock`；键按 `prefix:machine:suffix` 命名空间
  - 租约：`SET NX PX`；`renew` / `renew_lease` 用 Lua `PEXPIRE` 比较 token；`release` 用 Lua `DEL` 比较 token；`leader` 读 owner
  - 快照：Lua 在 revision key 上做乐观 CAS，写入 `snapshot.with_revision(expected+1)` 的 JSON
  - 广播：每机器 `INCR` 序号 + `HSET` 事件哈希；实例本地 cursor；`receive` 用 `HMGET` 拉取新事件
  - 4 个 feature-gated 集成测试：租约互斥/过期、快照 revision、广播一次性、续约与释放
  - 默认测试使用进程内 RESP double（实现所用法命令与三个 Lua 脚本语义）；设置 `STATENGINE_REDIS_URL` 时跑真实 Redis
  - CI 增加 Redis service container（redis:7-alpine）任务，跑 `--features redis`
  - 门面包新增 `distributed-redis` feature 并纳入 `full`
  - 本地验证：使用用户提供的 `redis:latest` 镜像启动临时容器（`--rm`），`STATENGINE_REDIS_URL=redis://127.0.0.1:6379` 下 4 个集成测试全部通过；测试后容器已停止并自动清理
  - Docker Hub 直连此前超时，镜像由用户本地提供；CI 仍使用 `redis:7-alpine` service container
  - 后续约定：需要外部环境的测试优先使用 testcontainers/CI service container，并确保用后清理容器
  - 已知边界：每实例单连接、无连接池；广播事件无清理（哈希无界增长）；release 以本实例持有的 token 为准；过期由 Redis TTL 惰性生效
- M27a（`statengine-persist-redis` 后端）已交付：
  - 新 crate `statengine-persist-redis`，依赖 redis 0.27 同步客户端
  - `RedisPersister<Ctx,S,E>::connect(url, prefix)`：键按 `prefix:machine:revision|snapshot`
  - `save`：Lua 原子比较 revision 并写入 `snapshot.with_revision(expected+1)` 的 JSON；冲突映射为 `PersistError::RevisionConflict`
  - `load`：GET 快照 JSON 反序列化；`delete`：DEL revision + snapshot 键（幂等）
  - serde bounds：Ctx/S/E 需 `Serialize + DeserializeOwned`，S 还需 `Eq + Hash`
  - 5 个集成测试（feature `integration`）：save/load、revision 冲突、delete 幂等、跨连接共享、`StateMachine::restore`
  - 门面包新增 `persist-redis` feature 并纳入 `full`；README/CI 更新
  - 本地验证：`redis:latest` 临时容器（`--rm`）下 5 个测试全部通过；测试后容器已停止并自动清理
  - 已知边界：每实例单连接、无连接池；键无 TTL（由业务清理）；Lua 脚本依赖 EVAL 支持
- M28a（`statengine-persist-mysql` 后端）已交付：
  - 新 crate `statengine-persist-mysql`，依赖 mysql 28 同步客户端（`default-features = false`，`minimal-rust`）
  - `MysqlPersister<Ctx,S,E>::connect(url)` / `with_table(url, table)`：表名仅允许 ASCII 字母/数字/下划线，默认 `statengine_snapshots`
  - 构造时 `CREATE TABLE IF NOT EXISTS`（`id VARCHAR(255) PRIMARY KEY`、`revision BIGINT UNSIGNED`、`data LONGBLOB`）
  - `save`：`UPDATE ... WHERE id = ? AND revision = ?` 原子推进 revision；未命中时读取实际 revision，缺失且 expected=0 时 INSERT；并发 INSERT 的重复键（1062）映射为 `RevisionConflict`
  - 快照以 `snapshot.with_revision(expected+1)` 序列化为 JSON 后写入；`load` 读取 LONGBLOB 反序列化；`delete` 幂等
  - serde bounds：Ctx/S/E 需 `Serialize + DeserializeOwned`，S 还需 `Eq + Hash`
  - 5 个集成测试（feature `integration`）：save/load、revision 冲突、delete 幂等、跨连接共享、`StateMachine::restore`
  - 门面包新增 `persist-mysql` feature 并纳入 `full`；README/CI 更新（MySQL 8.4 service container）
  - 本地验证：`mysql:latest` 临时容器（`--rm`，端口 3307）下 5 个测试全部通过；测试后容器已停止并自动清理
  - 已知边界：每实例单连接、无连接池；表需预先存在（构造时创建）；revision 列为 `BIGINT UNSIGNED`
- M28b（`statengine-persist-postgres` 后端）已交付：
  - 新 crate `statengine-persist-postgres`，依赖 postgres 0.19 同步客户端（`NoTls`）
  - `PostgresPersister<Ctx,S,E>::connect(url)` / `with_table(url, table)`：表名校验同 MySQL；默认 `statengine_snapshots`
  - 构造时在事务内用 `pg_advisory_xact_lock(hashtext(table))` 串行化 `CREATE TABLE IF NOT EXISTS`，避免并发建表在 `pg_type` 唯一索引上冲突
  - 表结构：`id TEXT PRIMARY KEY`、`revision BIGINT`、`data BYTEA`
  - `save`：`UPDATE ... WHERE id = $1 AND revision = $2` 原子推进 revision；未命中时读实际 revision；缺失且 expected=0 时 `INSERT ... ON CONFLICT (id) DO NOTHING`，冲突映射为 `RevisionConflict`
  - u64 revision 以 `i64` 存储；超出 `i64::MAX` 或存储为负时返回 backend 错误
  - 快照以 `snapshot.with_revision(expected+1)` 序列化后写入 BYTEA；`load` 反序列化；`delete` 幂等
  - serde bounds：Ctx/S/E 需 `Serialize + DeserializeOwned`，S 还需 `Eq + Hash`
  - 5 个集成测试（feature `integration`）：save/load、revision 冲突、delete 幂等、跨连接共享、`StateMachine::restore`
  - 门面包新增 `persist-postgres` feature 并纳入 `full`；README/CI 更新（PostgreSQL 17 alpine service container）
  - 本地验证：`postgres:alpine3.25` 临时容器（`--rm`，端口 5433）下 5 个测试全部通过；并发建表竞态在测试中暴露并修复；测试后容器已停止并自动清理
  - 已知边界：每实例单连接、无连接池；revision 上限为 `i64::MAX`；表在构造时创建
- M28c（`statengine-persist-mongodb` 后端）已交付：
  - 新 crate `statengine-persist-mongodb`，依赖 mongodb 3.10 同步客户端（`sync` feature）
  - `MongoPersister<Ctx,S,E>::connect(url)` / `with_collection(url, name)`：URL 必须包含数据库名；默认 collection `statengine_snapshots`
  - collection 名仅允许 ASCII 字母/数字/下划线；集合由首次 insert 惰性创建
  - 文档结构：`{ _id: machine id, revision: i64, data: BSON Binary(Generic, JSON bytes) }`
  - `save`：`update_one({_id, revision: expected}, {$set: {revision, data}})` 原子推进 revision；未命中时读 `_id` 文档；缺失且 expected=0 时 `insert_one`，重复键（11000）映射为 `RevisionConflict`
  - 快照以 `snapshot.with_revision(expected+1)` 序列化后写入；`load` 读取 Binary 反序列化；`delete` 幂等
  - u64 revision 以 `i64` 存储；溢出或负值返回 backend 错误
  - serde bounds：Ctx/S/E 需 `Serialize + DeserializeOwned`，S 还需 `Eq + Hash`
  - 5 个集成测试（feature `integration`）：save/load、revision 冲突、delete 幂等、跨连接共享、`StateMachine::restore`
  - 门面包新增 `persist-mongodb` feature 并纳入 `full`；README/CI 更新（`mongo:7` service container）
  - 本地验证：`mongodb/mongodb-community-server:latest` 临时容器（`--rm`，端口 27018）下 5 个测试全部通过；测试后容器已停止并自动清理
  - 已知边界：每实例单连接、无连接池；revision 上限为 `i64::MAX`；集合惰性创建；未做索引之外的查询优化
- M29a（`statengine-distributed` etcd ensemble）已交付：
  - `statengine-distributed` 新增 feature `etcd`：ureq 2（v3 HTTP/JSON gateway）+ base64 + serde
  - `EtcdEnsemble<Ctx,S,E>::connect(member, endpoint, prefix)` / `with_clock`：同步适配器，无需 tokio runtime
  - 租约：`/v3/lease/grant` 获取真实 etcd lease；`/v3/kv/txn` 以 `VERSION == 0` 抢占 lease 所有权键；失败时 revoke 新租约
  - `renew`：授予新 lease，事务以 `VALUE == owner` 交换所有权键，随后 revoke 旧 lease；返回 false 表示所有权已丢失
  - `renew_lease` 返回刷新后的 `Lease`；`release` revoke 当前 lease（`lease not found` 视为幂等成功）；`leader` 读取所有权键
  - 快照：revision 键 + snapshot 键；`/v3/kv/txn` 以 `VERSION == 0` 或 `VALUE == 当前 revision` 做 CAS，写入 `snapshot.with_revision(expected+1)` 的 JSON；失败重读后返回 `RevisionConflict`
  - 广播：每机器 event_seq 键 + `event/<seq>` 键；事务 CAS 递增序号并写事件；`receive` 按前缀 range 拉取并按本实例 cursor 过滤、排序
  - 4 个集成测试（feature `etcd`）：租约互斥/过期交接、快照 revision、广播一次性、续约与释放
  - 门面包新增 `distributed-etcd` feature 并纳入 `full`；README/CI 更新（etcd v3.5.15 service container）
  - 本地验证：`kubesphere/etcd:3.6.4-0` 临时容器（`--rm`，端口 23790）下 4 个测试全部通过；测试后容器已停止并自动清理
  - 已知边界：广播靠轮询 range（无 watch）；事件键无清理；每次 renew 会创建并撤销 etcd lease（写放大）；使用 HTTP/JSON gateway；只支持单个 endpoint
- M30a（criterion 热路径基准）已交付：
  - `statengine-core` 新增 dev-dependency criterion 0.8 与 `[[bench]] simple_transition`
  - 基准机器：扁平单区域 A/B + 内部转移；不含 header/defer/timer
  - `flat_external_transition`：A→B→A 交替 send
  - `flat_internal_transition`：状态不变、重复 internal 转移
  - 本机结果（Windows，release bench profile）：external ≈ 0.91µs、internal ≈ 0.61µs，满足 <1µs 延迟目标
  - CI 新增 bench 任务，以 `--test` 模式运行一次保证基准可编译可执行
  - 已知边界：尚未测量/优化“零堆分配”目标；`SendReport`/region 结果当前仍分配 Vec
- M31a（Factory 默认 Clock）已交付：
  - `MachineFactory::with_default_clock(clock)`：无显式 clock 的 `build` / `build_uninitialized` / `build_started` / `restore` 使用默认 clock
  - 显式 `*_with_clock` 仍优先于默认 clock
  - core 增加 `impl Clock for Arc<dyn Clock>`，便于工厂共享时钟
  - `StateMachineService` 通过 `factory.build_uninitialized` 自动继承默认 clock
  - 3 个新测试：默认 clock 驱动 build_started 的 timer、restore 重新按默认 clock 计算 remaining、显式 clock 覆盖默认 clock
  - 已知边界：Factory 默认 Persister/TimerPolicy 尚未提供；`build`/`restore`（无 clock 参数）仍仅 std 可用
- M32a（Factory 默认 Persister）已交付：
  - `MachineFactory::with_default_persistence(provider, mode)`：provider 为 `Fn() -> P`，每台机器创建独立 persister
  - 新增 std 方法：`build_persistent`、`build_uninitialized_persistent`、`build_started_persistent`、`restore_persistent`
  - 前三者要求显式 `MachineId`；`restore_persistent` 从快照的 `machine_id` 取 id
  - 未配置默认 persister 时返回 `FactoryError::PersistenceNotConfigured`；restore/start 失败分别映射 `FactoryError::Restore` / `FactoryError::Start`
  - 默认 Clock 同时适用于 persistent builds；显式时钟变体仍可后续补充
  - core 新增 `impl Persister for Box<dyn Persister>`，供 provider 返回 trait object
  - 4 个新测试：CommitHook 保存、provider 每机器调用一次、未配置报错、restore 附加默认 persister
  - 已知边界：默认 persistence 方法仅 std；`build`/`build_started`/`restore` 本身不自动附加 persistence（必须用 persistent 变体）
- M33a（TimerPolicy）已交付：
  - 新增 `TimerPolicy::{SkipMissed, CatchUp}`，默认 `SkipMissed`（保持原行为）
  - `StateMachine::with_timer_policy(policy)` / `timer_policy()`
  - `MachineFactory::with_default_timer_policy(policy)`，`attach` 时应用到每台 build/restore 的机器；机器上的显式设置可覆盖工厂默认
  - `SkipMissed`：周期 timer 触发后从当前时间重新计时，跳过错过的周期
  - `CatchUp`：从上一 deadline 重新计时；错过的周期立即可用，在后续 `poll_timers` 中逐个补发
  - 策略只影响未来 re-arm，不改变已有 timer deadline；不进入 snapshot
  - 4 个新测试：CatchUp 补发 3 个周期、默认跳过、工厂默认生效、机器显式覆盖
  - 已知边界：CatchUp 需要调用方持续 poll 才能逐个补发；不限制单次 `poll_timers` 的补发数量（每次最多一个周期）；`after` 一次性 timer 不受策略影响
- M34a（ModelEditor / 原子模型替换）已交付：
  - 新增 `ModelEditor::new(model).apply(&mut machine)` 与 `StateMachine::replace_model(model)`
  - 替换前校验：每个活动 region 必须在新模型中声明；每个活动 state 必须是该 region 的直接子状态；history 中的 region/state 必须存在
  - 校验失败返回 `ModelReplaceError::{InactiveState, UnknownRegion, UnknownHistoryState, UnknownHistoryRegion}`，机器完全不变（原子性）
  - 成功后换入新 `Arc<CompiledModel>`；Running 时按新模型重新 arm timers；Stopped 时重新 arm 后转为 suspended，`start` 时恢复；Uninitialized/Terminated 清空 timer
  - 已有 deferred 事件与 event queue 保留，后续按新模型处理；persistence revision 不变，下次保存使用新 fingerprint
  - 6 个新测试：新增转移并保留活动状态、拒绝缺失活动状态、拒绝缺失活动 region、Running timer 重排、Stopped timer 挂起与恢复、history region/state 缺失拒绝
  - 已知边界：history 只校验 region/state 存在，不校验层级归属；Ctx/listener/interceptor/persistence 不受替换影响；替换不会重放或清空 deferred 队列；没有“迁移动作”钩子
- M35a（OTel transition span 嵌套）已交付：
  - `Telemetry` 维护活动 transition span 栈（按 transition key）
  - `transition_started` 压栈；`transition_completed` / `action_failed` 出栈
  - `state_entered` / `state_exited` 事件在栈顶 transition span 内发出，形成嵌套
  - span 仍以 `from->to` 为 key；机器生命周期/事件级事件不进入 transition span
  - 1 个新测试（自定义 Subscriber 记录事件与当前 span）：started、state exited、state entered、completed 均处于 `statengine.transition` span 内
  - 已知边界：嵌套状态记录在 Telemetry 内部，跨并发机器共享 Telemetry 时栈为全局；同一 from->to 的并发转移仍可能相互影响；未生成子 span id，由 OTel subscriber 桥接
- M36a（零分配热路径）已交付：
  - core 新增 `smallvec` 依赖；`Configuration` 的 region 映射与 active 列表改为内联 `SmallVec<[…; 8]>`，小配置 clone 不分配
  - `Configuration` 的 serde 改为手写实现，保持原 JSON 形状（`regions` map + `active` 数组）；serde bound 增加 `S: Eq + Hash`
  - `SendReport`、`EventOutcome::Accepted.transitions`、region 结果、候选/选中列表、plan 的 exit/entry 列表改为 SmallVec
  - 活动 region/state 列表、lca 祖先链改为内联容器；删除未使用的 `matched_regions` HashSet
  - `commit_transition` 在 Manual 模式下原地更新 history/timers/configuration；CommitHook 仍先 staging 后提交，保持保存失败回滚语义
  - 新增 allocation 测试（计数 GlobalAlloc）：预热后扁平 external `send` 分配次数为 0；连续 10 次运行稳定
  - typestate `FacadeError::StateMismatch.report` 改为 `Box<SendReport>`，避免错误类型过大
  - 基准改善：external ≈ 0.75µs（原 ≈0.91µs），internal ≈ 0.57µs（原 ≈0.61µs）
  - 已知边界：零分配保证覆盖内联容量内的简单路径（≤8 个 region/结果；>8 会 spill 分配）；allocation 测试在 Miri 下跳过（自定义 GlobalAlloc 与 Miri 冲突）；`transitions` 字段类型由 Vec 变为 SmallVec（pre-1.0 API 变更）；只统计 alloc/realloc，不统计 dealloc
- M37a（门面完善 + 依赖升级适配）已交付：
  - 门面审计：17 个内部 crate 全部有对应 feature/module；`distributed-redis` 与 `persist-redis` 补充门面冒烟测试
  - `test-trybuild` / `test-proptest` 补充门面冒烟测试；README/lib.rs 文档补齐 `std`、`no_std`、test 扩展 feature
  - 所有内部 path 依赖补充 `version = "0.0.1"`，`cargo package -p statengine` 的 manifest 校验不再报 “must have a version”（仍需先发布内部 crate 才能完成 registry 解析）
  - 根目录新增 Apache-2.0 `LICENSE`
  - 依赖升级适配：quick-xml 0.42（`local_name`/`attribute.value` 类型、`Event::GeneralRef`）、ureq 3.6（`Error::StatusCode`、`body_mut().read_json`）
  - 升级后复验：Redis distributed 4 + persist 5、etcd 4 全部通过（真实临时容器，已清理）
  - MSRV 1.95 `cargo +1.95.0 check --workspace` 通过
  - 门面包测试：`--all-features` 20 个；`--features test-trybuild,test-proptest` 4 个；CI 增加后者
  - 已知边界：`cargo package` 只能校验 manifest，实际发布需按依赖顺序先发布内部 crate；依赖升级版本为 Cargo.toml 中当前值（base64 0.23、hashbrown 0.17、quick-xml 0.42、redis 1.8.4、syn 3、ureq 3）
- M38a（中英 README + API/SDK 文档）已交付：
  - `README.md` 改为英文主文档，`README.zh-CN.md` 为中文镜像；两文互相链接
  - README 结构：一句话定位、能力要点、安装、完整 quickstart（含预期输出）、chart 宏、feature 表、持久化示例、no_std、兼容性、文档索引、开发命令、License
  - 新增 `docs/api.md` 与 `docs/api.zh-CN.md`：类型契约、builder/macro、事件与元数据、运行时/生命周期/报告、策略、listener/interceptor/authorizer、持久化、Factory/Service、全部适配器、错误目录、no_std、Rustdoc 构建
  - 新增可运行示例 `crates/statengine/examples/quickstart.rs` 与 `examples/chart.rs`；两者均输出 `Running` 并验证后续转移
  - 门面包新增 `crates/statengine/README.md`（crates.io 展示用、自包含）；`crates/statengine/Cargo.toml` 的 `readme = "README.md"`
  - README 的文档/License 链接使用绝对 GitHub URL，便于 crates.io 渲染；本地相对链接全部可解析
  - 已知边界：GitHub 远端链接与 `master` 分支假设未在无网络环境验证；内部 `statengine-*` crate 不单独提供 README（非公开入口）；门面包 `cargo package` 仍需内部 crate 先发布才能完成 registry 解析
- M39a（使用指南 + 适配器手册 + 文档索引）已交付：
  - 新增 `docs/guide.md` / `docs/guide.zh-CN.md`：端到端教程（模型、guard/action、timer、生命周期、CommitHook 持久化、TestHarness/TestPlan、层级/区域、tokio、适配器选型）
  - 新增 `docs/adapters.md` / `docs/adapters.zh-CN.md`：test、tokio、otel、auth、scxml、compose、journal、distributed（内存/Redis/etcd）、各持久化后端、typestate 的 feature、前置条件与最小用法
  - 新增 `docs/README.md` / `docs/README.zh-CN.md`：双语文档索引与阅读路径
  - 新增可运行示例 `crates/statengine/examples/workflow.rs`：guard、action、after timer、CommitHook；输出 `paid=100 state=Shipped revision=2`
  - 根 README、门面包 README、API 指南均加入 guide/adapters/index 交叉链接
  - 文档检查：所有页面单一 H1（排除代码围栏）、代码围栏配对、本地相对链接可解析
  - 示例验证：quickstart、chart、workflow 均运行通过；`cargo clippy --workspace --all-targets -D warnings` 通过
- M40a（GitHub labels）已交付：
  - `.github/labels.yml`：23 个标签，采用 `type:` / `status:` / `priority:` / `area:` 前缀；贡献者标签沿用 GitHub 精确名称 `good first issue`、`help wanted`
  - `.github/workflows/labels.yml`：push（master/main，仅 labels 文件变更）应用，PR 干跑；`issues: write`；`skip-delete: false`（manifest 拥有完整集合）
  - 第三方 action 固定到 skill 提供的 commit SHA：`actions/checkout` v7.0.1、`crazy-max/ghaction-github-labeler` v6.0.0
  - 同步修复 `.github/workflows/ci.yml`：12 处 `actions/checkout@v4`（Node 20）改为固定 SHA 的 v7.0.1
  - 验证：YAML 可解析；23 个标签颜色均为 6 位 hex、描述 ≤100 字符、无重名；无 issue template 引用需校验
  - 本机 `gh` 已登录 `hushink`，但远端 `hushink/statengine` 尚不存在；因此无法导出远端现有标签，sync action 也尚未实际运行
  - 已知边界：首次远端推送会删除 GitHub 默认标签（仓库无历史分配）；若需保留未托管标签，将 `skip-delete` 改为 true；重命名时使用 `from_name`
- M41a（GitHub PR 模板）已交付：
  - `.github/pull_request_template.md`：默认单模板（无 root/docs 重复）
  - 章节：Summary、Type of change、Affected areas、Test plan、Public API and compatibility、Breaking changes、Checklist
  - TDD 提示：要求行为变更给出先失败后通过的测试；Checklist 明确不得弱化/跳过/删除既有测试
  - Test plan 说明 CI 已覆盖 fmt/clippy/workspace tests/facade all-features/no_std/docs/MSRV/core Miri，不要求重复勾选
  - `Affected areas` 与 `area:` 标签对齐；库变更额外询问 semver、snapshot format / ModelFingerprint 影响
  - 验证：仓库内仅 1 个默认模板；7 个 H2 章节；HTML 注释 4 对闭合；代码围栏配对；`Closes #` 占位存在
  - 已知边界：模板需合并到默认分支后才会在 GitHub 出现；PR 模板不会自动打标签（可后续用 actions/labeler）
- M42a（GitHub issue 表单）已交付：
  - `.github/ISSUE_TEMPLATE/bug_report.yml`：版本、Rust 版本、feature/no_std 配置、OS、最小复现、日志、查重/可复现 checklist；标签 `type: bug`、`status: needs triage`
  - `.github/ISSUE_TEMPLATE/feature_request.yml`：问题、方案、替代方案、area 下拉、API/snapshot 兼容性影响、查重；标签 `type: feature`、`status: needs triage`
  - `.github/ISSUE_TEMPLATE/documentation.yml`：文档位置、问题、建议；标签 `type: docs`、`status: needs triage`、`area: docs`
  - `.github/ISSUE_TEMPLATE/config.yml`：`blank_issues_enabled: false`；contact links：私有安全公告、文档索引、GitHub Discussions
  - 所有模板标签均存在于 `.github/labels.yml`；模板不会自动打 area 标签，需维护者或后续 labeler 处理
  - 验证：3 个 form + config YAML 可解析；名称唯一且 >3 字符；每表单 id 唯一；markdown 元素无 id；引用标签全部存在；contact links 均含 name/url/about
  - 已知边界：模板需在默认分支才显示；`required` 仅在公开仓库强制；Discussions 与私有漏洞报告需在仓库 Settings 中启用；仓库尚未推送，GitHub 预览未验证
- M43a（release-plz）已交付：
  - `release-plz.toml`：`release_always = false`（仅 release PR 合并后发布）；`semver_check = true`；release PR 标签 `type: chore` + `area: ci`；18 个 crate 全部 `version_group = "statengine"`，保持版本与 path 依赖同步
  - `.github/workflows/release.yml`：拆分为 `release-pr` 与 `release` 两个 job；`fetch-depth: 0`、`persist-credentials: false`；PR job 使用非取消 concurrency；release job 含 `id-token: write` 与 `pull-requests: read`
  - `release-pr` job 使用 `secrets.RELEASE_PLZ_TOKEN`（PAT），使 release PR 能触发 CI/license workflow（默认 `GITHUB_TOKEN` 不能）；`release` job 仅使用默认 `GITHUB_TOKEN`（contents write + pull-requests read + id-token write）创建 tag/GitHub release，PAT 不参与 crate 发布
  - 首次/新 crate 发布：release job 从 `cargo metadata` 动态枚举可发布 crate；任一缺失时走 `CARGO_REGISTRY_TOKEN` 自动发布（crates.io 不允许新 crate 直接用 OIDC）；全部存在时自动切换到无 token 的 trusted publishing
  - 信任发布：release job 不设置 `CARGO_REGISTRY_TOKEN` 的第二条路径；现有 crate 需配置 trusted publishing（仓库 `hushink/statengine`、workflow `release.yml`）
  - action 固定 SHA：checkout v7.0.1、dtolnay/rust-toolchain stable、release-plz/action v0.5.148
  - PR 模板 Summary 增加 Conventional Commit 标题提示，供 release-plz 计算版本
  - 验证：`release-plz.toml` 可解析；18 个 package 与 `cargo metadata` 完全一致；release PR 标签存在于 labels.yml；workflow YAML 可解析；所有 action 均为 40 位 SHA；release job 具备 `id-token: write` 与 `pull-requests: read`
  - 仓库设置要求：默认分支保护为必须 PR 合并；release PR 必须使用 merge commit（不要 squash）；Settings → Actions → General 允许 GitHub Actions 创建/批准 PR；添加 fine-grained PAT secret `RELEASE_PLZ_TOKEN`（Contents read/write + Pull requests read/write，仓库仅 `hushink/statengine`）；添加 `CARGO_REGISTRY_TOKEN` secret 供首次/新 crate 发布；**保留该 secret**（未来新增 crate 仍需 token bootstrap）；现有 18 个 crate 配置 trusted publishing
  - 仓库运维（2026-12-10）：`main` 分支保护要求 PR + 14 个 CI check（strict，管理员同样受限）；禁止 force push/删除；required conversation resolution；仅允许 merge commit（squash/rebase 已关闭）
  - CI 实跑修复（2026-12-10）：release bootstrap 的 crates.io 探测补充 `User-Agent`（默认 curl UA 返回 403）；etcd 服务移除容器 health check，改为 runner 轮询 `/health`（`quay.io/coreos/etcd` 为 distroless，无 `/bin/sh`）；`RELEASE_PLZ_TOKEN` 从误设的 Actions variable 迁移为 secret
  - 已知边界：PAT 过期或撤销会导致 release PR/release 失败，需轮换 secret；PAT 所有者会成为 release PR/commit 作者；首次发布版本可能由 release-plz 从 0.0.1 提升；文档安装片段统一使用 `cargo add statengine`（不写版本），由 `crates/statengine/tests/docs_versions.rs` 守护，不随发版失效；仓库已推送，首次发布尚未实跑
- M44a（许可证合规）已交付：
  - `deny.toml`：permissive allowlist；per-crate exceptions：`xxhash-rust` BSL-1.0、`tiny-keccak` CC0-1.0、`webpki-roots` CDLA-Permissive-2.0；targets 与 CI 矩阵一致（Linux x86_64 / Windows x86_64 / macOS arm64）
  - `about.toml`：与 deny.toml 的 allowlist、targets、dev/build 依赖策略和 exceptions 对齐
  - `scripts/rust-license-files.sh`：`generate` / `check`；从根 LICENSE 复制到每个 crate，并按 crate 生成第三方 NOTICE
  - 18 个 crate 均有 `LICENSE` 与 `NOTICE`（第三方组件 + 完整许可证文本），共 36 个文件、约 2.0 MB；`cargo package --list` 确认两者进入发布包
  - `.github/workflows/licenses.yml`：`cargo-deny (bans, licenses, sources)`、每日 advisories、PR 时 LICENSE/NOTICE drift 检查
  - `.github/workflows/licenses-sync.yml`：依赖变更后在 main 上重新生成，并用 `RELEASE_PLZ_TOKEN` 开同步 PR（仅用于让 PR 触发 CI）；不自动合并
  - 验证：`cargo deny --all-features --locked --workspace check bans licenses sources`、`... check advisories` 通过；Ubuntu 上 `rust-license-files.sh check` 通过
  - 已知边界：cargo-about 对无关 graph 中的 per-crate 配置产生 warning；NOTICE 逐 crate 重复许可证文本；平台相关依赖使 Windows 本地生成可能与 Ubuntu 不同，以 CI/同步的 Ubuntu 输出为准；首次发布前尚未把 license 检查加入 required checks
- 验证状态（2026-12-10，本机）：
  - `cargo fmt --check`、`clippy -D warnings`（workspace + all-targets + 各 feature）、`cargo doc`、no_std check 全绿
  - `cargo test -p statengine-test --features trybuild,proptest`：8 个测试通过（含 trybuild/proptest 各 1）
  - Miri：nightly 1.102.0 + miri，`MIRIFLAGS=-Zmiri-disable-isolation cargo miri test -p statengine-core`，144 个 core 测试通过，无 UB/泄漏错误
  - 外部后端（临时容器，用后均已停止并自动清理）：Redis distributed 4 + persist 5；MySQL 5；PostgreSQL 5；MongoDB 5；etcd 4（均为真实服务）
  - CI workflow 中的命令已在本机逐项执行；GitHub Actions 本身尚未在远端运行（未 push）
- 测试状态：**257 个默认规格测试全绿**（M1 12 + M2 15 + M3 14 + M4a 8 + M4b 9 + M4c 6 + M5a 7 + M5b 8 + M6 4 + M7a 7 + M7b 12 + M8a 7 + M8b 3 + M9 6 + M10a 4 + M10b 4 + M11a 6 + M11b 7 + M11c 4 + M12a 7 + M12b 8 + M13 5 + M14 6 + M15 6 + M16a 3 + M16b 2 + M16c 4 + M17a 4 + M17b 7 + M18a 3 + M18b 5 + M19a 5 + M19b 4 + M20a 3 + M21a 5 + M22a 3 + M22b 3 + M22c 2 + M23a 2 + M23b 4 + M24a 3 + M24b 1 + M31a 3 + M32a 4 + M33a 4 + M34a 6 + M35a 1 + M36a 1）；另有 2 个 feature-gated 测试（trybuild 1 + proptest 1）；Redis 集成测试：distributed 4 个 + persist 5 个（均需 `STATENGINE_REDIS_URL`）；MySQL 集成测试 5 个（需 `STATENGINE_MYSQL_URL`）；PostgreSQL 集成测试 5 个（需 `STATENGINE_POSTGRES_URL`）；MongoDB 集成测试 5 个（需 `STATENGINE_MONGO_URL`）；etcd 集成测试 4 个（需 `STATENGINE_ETCD_URL`）；门面包冒烟测试：`cargo test -p statengine --all-features` 20 个；`--features test-trybuild,test-proptest` 4 个；no_std 为编译门禁（`cargo check`），不计入测试数；另含 7 个 trybuild UI 用例；`cargo fmt --check` 与 `clippy -D warnings` 通过
- M9 已知边界：
  - TestPlan 中的机器共享同一组 `Ctx`/`S`/`E` 类型（多实例，不是异构机器）
  - advance 只 poll 处于 Running 的机器；plan 遇到 `SendError` 会中止
  - `trybuild` feature 只提供 re-export；chart 的 UI 用例仍在 `statengine-macros`
  - `proptest` feature 目前只提供 duration 策略，事件生成器由用户定义
- 说明：
  - choice/junction 的分支 guard 在 transition action 之前求值；如需严格 UML 顺序，后续可调整
  - 分支目标允许普通状态、choice/junction 或 terminate；链式解析由 M22a 提供，环由 `IssueCode::PseudoTargetCycle` 拒绝
  - initial action 与 `start` 生命周期耦合，放到 M5 的 `start()` 返回 `Result` 时实现；`StateMachine::new` 保持 infallible
  - join 目前没有独立的 join action / on_error；exit/entry action 失败按 Abort/FailForward 处理
  - join 在事件处理后的微步与 start 初始化后各扫描一次；reset 回到 Uninitialized 不扫描
  - `EventEnvelope` 仍只有 payload；headers/correlation 在持久化轮次补
  - `SendError::NotRunning` / `EventQueueFull` 尚未产生（生命周期/队列容量后续）
  - `on_error` 既有 transition 级，也有 M24a 的 state-slot；entry/exit 失败时先运行状态自身处理器
  - 多区域同时选择时的极端交叉退出场景尚未单独建模；当前按 region 顺序执行并对已退出的选择跳过
- 下一步：合并许可证/关键词 PR（含动态 bootstrap 检查）后，release-plz 会更新 release PR；合并 release PR 完成 0.0.1 首次发布；随后为现有 18 个 crate 配置 trusted publishing；保留 `CARGO_REGISTRY_TOKEN` 供未来新增 crate 使用。可选 actions/labeler、文档站点或 mdBook 化、更多 cookbook 示例（待排期）
- M5b 已知边界：
  - interceptor 只拦截事件，timer 转移没有 `before_event`/`after_event`
  - interceptor 目前是只读 veto，暂无 enqueue 能力；按需在后续里程碑补
  - `on_restore` 钩子由 `MachineFactory::restore` 触发
  - listener 在 `start` 中 enqueue 的事件不会在 `start` 内处理，留到下一次 `send`
  - `FailForward` 提交了目标配置时，listener 只收到 `action_failed`，不补发 state entered/exited

## 6. 常用命令

```powershell
cargo test -p statengine-core
cargo test --workspace
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
```

## 7. 实现阶段保留的细节

以下不是设计分歧，而是实现时用测试驱动细化的内容：

- 宏的最终 grammar/展开形态（约束：生成 builder 调用、返回编译模型、可缓存）
- 上下文结构体的字段命名与可见性（约束：能力 wrapper 与 `TransitionMeta`）
- 异步 effect/do-activity 的具体 API（约束：core 同步、tokio 适配、CancellationToken）
- 文件 persister 的具体序列化格式（约束：serde、版本化、可替换）
- SCXML 实用子集的最终覆盖清单（约束：不执行 ECMAScript/datamodel）
- typestate 门面 API 已由 M17b 确定（约束：运行时枚举为真源）
- 基准机器与阈值的具体数值（约束：零分配 + <1µs 目标）
