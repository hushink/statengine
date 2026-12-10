# statengine 文档

安装与五分钟快速开始见 [仓库 README](../README.zh-CN.md)。本目录包含任务型使用指南、
API 参考与适配器手册。

## 阅读路径

| 你想…… | 阅读 |
|---|---|
| 构建并运行第一台机器 | [使用指南](guide.zh-CN.md) |
| 查询类型、报告或错误 | [API 参考](api.zh-CN.md) |
| 集成 tokio、持久化、telemetry、SCXML 或分布式 | [适配器手册](adapters.zh-CN.md) |
| 看可运行代码 | `cargo run -p statengine --example quickstart`、`chart`、`workflow` |
| 生成 Rustdoc | `cargo doc -p statengine --all-features --no-deps --open` |

## 文档列表

| 文档 | English | 中文 |
|---|---|---|
| 项目 README | [README.md](../README.md) | [README.zh-CN.md](../README.zh-CN.md) |
| 使用指南 | [guide.md](guide.md) | [guide.zh-CN.md](guide.zh-CN.md) |
| API 参考 | [api.md](api.md) | [api.zh-CN.md](api.zh-CN.md) |
| 适配器手册 | [adapters.md](adapters.md) | [adapters.zh-CN.md](adapters.zh-CN.md) |

## 范围

文档面向对外发布的 `statengine` 门面包。`statengine-*` 是实现细节。API 文档以英文为主，
中文页面同步维护。

需要外部服务的示例（Redis、etcd、MySQL、PostgreSQL、MongoDB）假定服务可达，并由调用方
提供 URL。引擎本身不会发起网络连接。
