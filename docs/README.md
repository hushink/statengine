# statengine documentation

Start with the [repository README](../README.md) for installation and the
five-minute quickstart. This directory holds the task-oriented guide, the API
reference, and the adapter cookbook.

## Reading paths

| You want to... | Read |
|---|---|
| Build and run your first machine | [Usage guide](guide.md) |
| Look up a type, report, or error | [API reference](api.md) |
| Integrate tokio, persistence, telemetry, SCXML, or distribution | [Adapter cookbook](adapters.md) |
| See runnable code | `cargo run -p statengine --example quickstart`, `chart`, `workflow` |
| Generate Rustdoc | `cargo doc -p statengine --all-features --no-deps --open` |

## Documents

| Document | English | 中文 |
|---|---|---|
| Project README | [README.md](../README.md) | [README.zh-CN.md](../README.zh-CN.md) |
| Usage guide | [guide.md](guide.md) | [guide.zh-CN.md](guide.zh-CN.md) |
| API reference | [api.md](api.md) | [api.zh-CN.md](api.zh-CN.md) |
| Adapter cookbook | [adapters.md](adapters.md) | [adapters.zh-CN.md](adapters.zh-CN.md) |

## Scope

The documentation targets the published `statengine` facade. The
`statengine-*` crates are implementation details. API documentation is English;
the Chinese pages are maintained alongside it.

Examples that require external services (Redis, etcd, MySQL, PostgreSQL,
MongoDB) expect the service to be reachable and the URL to be provided by the
caller. The engine itself never opens network connections.
