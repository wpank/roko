+++
id = "find-5d0c21"
kind = "finding"
title = "The kernel advertised 12 traits and a universal loop it does not have: select_compose_verify_persist had no production caller, Route only toy impls, Observe and Trigger none, and Substrate was an alias of Store"
status = "done"
triage = "verified"
severity = "p2"
goal = "core"
size = "M"
subsystem = ["roko-cli/doctor"]
created = 2026-12-10
updated = 2026-12-10
last_verified = 2026-12-10
last_verified_rev = "55ad820cd"
source = "audit core CORE-01 and CORE-02 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RD1 (core)"
anchors = ["crates/roko-core/src/traits.rs", "crates/roko-core/src/cell.rs::CellContext", "crates/roko-core/src/lib.rs", "crates/roko-std/src/noop.rs", "crates/roko-cli/src/scaffold.rs::SCAFFOLD_TYPES", "CLAUDE.md"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test ! -e crates/roko-core/src/loop_tick.rs && ! grep -qwE 'trait (Route|Observe|Trigger|Substrate)' crates/roko-core/src/traits.rs && ! grep -rqE 'select_compose_verify_persist|SignalSelectionOutcome|v2_abstractions' crates tests --include='*.rs' && ! grep -q '12 kernel traits' CLAUDE.md && cargo test -p roko-core --test phase1_integration --test cell_execute"

[closed]
at = 2026-12-10
at_ts = "2026-12-09T23:47:09Z"
commit = "55ad820cd"
by = "commit trailer"
executor = "claude-agent"
forced = false
evidence = "55ad820cd (+5f1a19d19, an import it left unused) on work/refactor-core. Deleted loop_tick.rs (select_compose_verify_persist), the Route, Observe, Trigger and Substrate traits, Selection and Outcome, roko-std's routers and NoOpRouter, the roko new router scaffold, roko doctor's v2_abstractions check with tests/phase1_protocols.rs, and the test doubles of the deleted traits; CellContext.store is Arc<dyn Store>. roko-core docs, roko explain cognitive, CLAUDE.md, README.md, docs/ARCHITECTURE.md, docs/v3/00-INDEX.md and both CLI references name the eight kernel traits. Branch checks: clippy --workspace -D warnings and clippy -p roko-serve --features groups pass; test --workspace --no-fail-fast passed 17104 tests with one failure, the new CORE-15 test, fixed in cb0de2660 (roko-core lib then 1990 of 1990)."
+++

## Problem

The kernel advertised 12 traits and a "universal loop" that the code does not have:

- `select_compose_verify_persist` (`roko-core/src/loop_tick.rs`), which roko-core's crate docs called the concrete
  shape of "every operation in Roko", had no production caller: only its own tests and
  `roko-std/tests/universal_loop.rs`.
- `Route` had one consumer, that helper; its impls were roko-std's toy `FirstRouter`, `HighestScoreRouter`,
  `RoundRobinRouter` and `NoOpRouter`, with no production caller, and the `roko new router` scaffold. The real router,
  `CascadeRouter`, does not implement it. `Selection` and `Outcome` (verdict.rs) existed only for `Route`.
- `Observe` and `Trigger` had no implementation outside `roko-core/tests/phase1_integration.rs`; the real trigger
  system (`trigger.rs`, `roko trigger ...`) does not implement `Trigger`.
- `Substrate` was a blanket alias of `Store` (`impl<T: Store + ?Sized> Substrate for T {}`), used only as
  `CellContext.store: Arc<dyn Substrate>`.
- `roko doctor`'s `v2_abstractions` check named these traits in compile-time bounds and probed literals that cannot
  fail (`version.0 == 0` on `(0, 1, 0)`): a permanently green check, with an integration test file of its own.

CLAUDE.md, README.md, `roko explain cognitive` and roko-core's lib.rs and traits.rs docs repeated the 12-trait and
universal-loop claims.

## Why it matters

Readers are told the architecture has extension points and a generic loop that nothing uses; the plan path runs
Graph cells and gates through concrete types.

## Where

`crates/roko-core/src/{traits.rs,loop_tick.rs,cell.rs,verdict.rs,lib.rs}`, `crates/roko-std/src/{router.rs,noop.rs,lib.rs}`,
`crates/roko-std/tests/universal_loop.rs`, `crates/roko-cli/src/{doctor.rs,scaffold.rs,explain.rs}`,
`crates/roko-cli/tests/phase1_protocols.rs`, `crates/roko-core/tests/phase1_integration.rs`, CLAUDE.md, README.md,
docs/ARCHITECTURE.md.

## Current state

Deleted: the helper, the four traits, `Selection` and `Outcome`, the roko-std routers, the `router` scaffold type,
the doctor check and its test file, and the test doubles that only exercised the deleted traits. `CellContext.store`
is an `Arc<dyn Store>`. The kernel traits are now the eight with production implementations: `Store`, `ColdStore`,
`Score`, `Verify`, `Compose`, `React`, `Bus` and `Connect`; the docs say so. `ProtocolId::Route`, `Observe` and
`Trigger` stay: graph cells declare them as labels of what they do, independent of any Rust trait.

## Plan

As above.

## Done when

The `[[verify]]` passes.

## Notes

`roko new router` now fails as an unknown scaffold type, since the trait it scaffolded is gone.
