+++
id = "find-f7a624"
kind = "finding"
title = "roko-execution's replan controller and feedback settlement pipeline (about 3,060 lines) had no caller"
status = "done"
triage = "verified"
severity = "p2"
goal = "truth"
size = "S"
subsystem = ["roko-execution"]
created = 2026-12-10
updated = 2026-12-10
last_verified = 2026-12-10
last_verified_rev = "192d14d20"
source = "audit engine ENG-14 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RD4 (engine)"
anchors = ["crates/roko-execution/src/lib.rs", "crates/roko-learn/src/telemetry/records.rs::AttemptKey"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! test -e crates/roko-execution/src/replan_controller.rs && ! test -e crates/roko-execution/src/feedback && ! grep -rqw 'roko-gate' crates/roko-execution/Cargo.toml && cargo build -p roko-execution"

[closed]
at = 2026-12-10
at_ts = "2026-12-09T23:44:48Z"
commit = "192d14d20"
by = "commit trailer"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "192d14d20 on work/refactor-engine. replan_controller.rs and feedback/ (receipt, settler) deleted with their tests and re-exports (rg -w over crates and apps found no caller); roko-execution drops its roko-gate, anyhow, blake3 and parking_lot dependencies; roko-learn AttemptKey::receipt_idempotency_key removed. roko-execution lib 110 passed; roko-learn telemetry::records 16 passed; roko-cli, roko-serve, roko-acp check --tests; clippy -p roko-execution -p roko-learn clean. gap-de1e18 planned to wire the controller: noted there how to recover it."
+++

## Problem

roko-execution carried a replan controller (`replan_controller.rs`, 1,911 lines: `ReplanController`,
`ReplanRequest`, `ReplanDecision`, `ReplanReceiptV1`, `ReplanEvent`, `ReplanCheckpointState`) and a feedback
settlement pipeline (`feedback/`: `receipt.rs` with `TaskAttemptReceiptV1`, `settler.rs` with `FeedbackSettler`,
`SettlementLedger`, `SettlementSink`, 1,151 lines) that nothing called: `rg -w` over `crates` and `apps` finds their
names only in their own files. Replanning in a Graph run is the engine's own path (roko-graph `plan_mutation.rs`);
feedback settles through roko-cli's runtime feedback sinks.

## Why it matters

About 3,060 lines that read as the replan and settlement layer and mislead anyone wiring the learning loops
(CLAUDE.md long-term priority 2) into code no run executes. Engine audit ENG-14.

## Where

- `crates/roko-execution/src/replan_controller.rs`, `crates/roko-execution/src/feedback/`,
  `crates/roko-execution/src/lib.rs`, `crates/roko-execution/Cargo.toml`
- `crates/roko-learn/src/telemetry/records.rs::AttemptKey` (`receipt_idempotency_key`, kept only to match the
  settler's key layout)

## Current state

Deleted on work/refactor-engine with their tests; roko-execution no longer depends on roko-gate, anyhow, blake3 or
parking_lot, which only those modules used. `AttemptKey::receipt_idempotency_key` went with the settler; the
attempt key layout and `settlement_id` (live in attempts.jsonl) stay.

## Plan

Delete the modules, their re-exports, the dependencies only they used, and the roko-learn helper that mirrored the
settler's key.

## Done when

The verify passes.

## Notes

CLAUDE.md's component and key-crates rows still list "feedback settlement" for roko-execution; the lead updates
CLAUDE.md. docs/v3 (08-LEARNING, 31-SELF-HOSTING) still describe the replan controller as built.
