+++
id = "find-7c1f19"
kind = "finding"
title = "roko-std compiles greeting.rs, math.rs, scorer.rs, NoOpComposer, NoOpPolicy and MockToolDispatcher, which nothing in production calls"
status = "open"
triage = "unverified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["roko-std"]
created = 2026-12-28
updated = 2026-12-28
source = "audit orphans ORPH-09 (refactor round 3, 2026-12-22)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/orphans.md#ORPH-09"
anchors = ["crates/roko-std/src/lib.rs", "crates/roko-std/src/noop.rs", "crates/roko-std/src/tool/mod.rs"]
lane = "rust-cold"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test ! -e crates/roko-std/src/greeting.rs && test ! -e crates/roko-std/src/math.rs && test ! -e crates/roko-std/src/scorer.rs && test ! -e crates/roko-std/src/tool/mock_dispatcher.rs && test ! -e tests/tests/tool_replay.rs && ! grep -rqwE 'SumScorer|MulScorer|NoOpComposer|NoOpPolicy|MockToolDispatcher|format_greeting' crates/ tests/ && cargo test -p roko-std --lib noop"
+++

## Problem

roko-std carried files and kernel-trait implementations that nothing in production uses (orphans audit ORPH-09,
refactor round 3):

- `src/greeting.rs` (`format_greeting`): no `mod` line names it, so it is never compiled. Its last caller, serve's
  bench route, went in round 2 (9608e617b).
- `src/math.rs` (`add`, `subtract`, `multiply`): no caller since the same commit.
- `src/scorer.rs` (`SumScorer`, `MulScorer`, `ConstScorer`): no caller in any crate's code or tests (roko-core and
  roko-compose define their own test-local `ConstScorer`).
- `NoOpComposer` and `NoOpPolicy` (`src/noop.rs`): no caller anywhere.
- `MockToolDispatcher` (`src/tool/mock_dispatcher.rs`): used only by `tests/tests/tool_replay.rs`, which replays
  canned results through the mock and checks it returns them: a test of the test double, with no production replay
  behind it.

## Why it matters

Goal `tooling`: roko-std's README and docs/v3 presented these as the standard implementations of the kernel traits.

## Where

`crates/roko-std/src/{lib.rs,greeting.rs,math.rs,scorer.rs,noop.rs,tool/mod.rs,tool/mock_dispatcher.rs}`,
`tests/tests/tool_replay.rs`, `tests/README.md`, `crates/roko-std/README.md`, the docs/v3 pages that list roko-std's
key types.

## Plan

Delete them with their tests; fix the README, tests/README.md and docs/v3. `NoOpScorer` and `NoOpGate` stay: other
crates' tests use them, and moving them touches roko-compose and roko-gate (filed separately).

## Done when

The `[[verify]]` passes and roko-std and roko-tests build and test clean.
