## Summary

<!-- What changed, and why? Keep it to a few sentences. Use a Conventional
Commit title (`feat(core): ...`, `fix(persistence): ...`, `docs: ...`) so
release-plz can compute the next version. -->

Closes #

## Type of change

- [ ] Bug fix
- [ ] New feature
- [ ] Documentation
- [ ] Refactor or maintenance
- [ ] Performance
- [ ] Breaking change

## Affected areas

- [ ] core (engine, model, builder, runtime, validation)
- [ ] macros (`statemachine!`, `#[derive(Event)]`)
- [ ] persistence (snapshots, persisters, factory, service)
- [ ] distributed (ensembles, leases, distributed service)
- [ ] adapters (tokio, serde, scxml, compose, journal, otel, auth, typestate)
- [ ] docs (README, guides, API reference, examples)
- [ ] CI and tooling

## Test plan

<!-- Exact commands or steps a reviewer can reproduce. For behavior changes,
show the test that fails before the change (Red) and passes after (Green). -->

```sh
cargo test -p statengine-core
```

CI already runs `fmt`, `clippy -D warnings`, `cargo test --workspace`,
`cargo test -p statengine --all-features`, the `no_std` check, docs, MSRV, and
core Miri. List only additional cases you ran beyond CI.

## Public API and compatibility

<!-- Library changes only. Delete this section if it does not apply. -->

- Public API changed (types, traits, signatures, feature flags):
- Semver impact (pre-1.0: patch / minor / breaking):
- Snapshot format or model fingerprint impact (`SNAPSHOT_FORMAT_VERSION`,
  `ModelFingerprint`):
- Migration notes:

## Breaking changes

<!-- Delete this section if not applicable. -->

## Checklist

- [ ] Tests were written or updated first and cover the new behavior.
- [ ] I did not weaken, skip, or delete existing tests.
- [ ] I updated the README, guides, or API reference when behavior changed.
- [ ] No secrets or personal data in code, logs, or screenshots.
