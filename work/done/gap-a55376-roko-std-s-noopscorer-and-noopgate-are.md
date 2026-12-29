+++
id = "gap-a55376"
kind = "gap"
title = "roko-std's NoOpScorer and NoOpGate are compiled into production builds and used only by other crates' tests"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["roko-std"]
created = 2026-12-28
updated = 2026-12-29
last_verified = 2026-12-29
last_verified_rev = "a70df3268"
source = "what ORPH-09 left (refactor round 3, 2026-12-28)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/orphans.md#ORPH-09"
anchors = ["crates/roko-std/src/noop.rs::NoOpScorer", "crates/roko-std/src/noop.rs::NoOpGate", "crates/roko-compose/src/prompt.rs", "crates/roko-gate/src/verify_chain_gate.rs"]
lane = "rust-cold"
links = { depends_on = [], blocks = [], related = ["find-7c1f19"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "( test ! -e crates/roko-std/src/noop.rs || grep -B1 -E '^pub mod noop;' crates/roko-std/src/lib.rs | grep -q 'cfg(any(test' ) && cargo test -p roko-compose --lib prompt && cargo test -p roko-gate --lib verify_chain_gate"

[closed]
at = 2026-12-29
at_ts = "2026-12-28T23:01:41Z"
commit = "6d8ae0b90"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "6d8ae0b90 deleted roko-std src/noop.rs (NoOpScorer, NoOpGate) and its lib.rs lines; each test that used one defines its own double: a NeutralScorer in roko-compose prompt.rs tests and tests/tests/end_to_end.rs, a PassGate in roko-gate verify_chain_gate.rs tests (the fallback tests assert gate pass_gate). roko-compose drops its roko-std dev-dependency (Cargo.lock). Inlining needs no feature: +138/-128 lines. Re-checked at 72adfe066 with rg -w: no other user. Verify: noop.rs is gone, and cargo test -p roko-compose --lib prompt and -p roko-gate --lib verify_chain_gate pass (workspace run: roko-compose lib 144, roko-gate lib 579, roko-tests end_to_end 4, tool_equivalence 8 passed). check --workspace --all-targets 0 warnings; clippy clean."
+++

## Problem

roko-std's `NoOpScorer` and `NoOpGate` (`crates/roko-std/src/noop.rs`) are compiled into every production build, but
only other crates' tests use them: `NoOpScorer` in roko-compose's `src/prompt.rs` tests and roko-tests'
`tests/end_to_end.rs`, `NoOpGate` in roko-gate's `src/verify_chain_gate.rs` tests. This is what is left of the
orphans audit's ORPH-09 after its deletions (greeting.rs, math.rs, scorer.rs, `NoOpComposer`, `NoOpPolicy`,
`MockToolDispatcher` and `tests/tests/tool_replay.rs`, find-7c1f19's commit).

## Why it matters

Goal `tooling`: test doubles in a production crate read as standard implementations of the kernel traits.

## Where

`crates/roko-std/src/noop.rs`, `crates/roko-std/src/lib.rs` (`pub mod noop`, the `pub use`),
`crates/roko-std/Cargo.toml`; the users: `crates/roko-compose/src/prompt.rs` (tests), `crates/roko-gate/src/verify_chain_gate.rs`
(tests), `tests/tests/end_to_end.rs`, and their crates' `Cargo.toml` `[dev-dependencies]`.

## Plan

Either put `noop` behind a `test-support` feature of roko-std (`#[cfg(any(test, feature = "test-support"))]`) that
roko-compose's, roko-gate's and roko-tests' `[dev-dependencies]` turn on, or inline the two short impls into the three
test modules and delete noop.rs. Inlining deletes more and needs no feature.

## Done when

The `[[verify]]` passes: `noop.rs` is not compiled into roko-std's normal build.

## Notes

Left out of ORPH-09's change because roko-compose and roko-gate were another round-3 worker's crates at the time.
