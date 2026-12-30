+++
id = "find-efe653"
kind = "finding"
title = "roko-cli's runner Projection and RunConfig::projection have no production caller: only tests publish into it"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["roko-cli/runner"]
created = 2026-12-28
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "c58b9dbd4"
source = "found while doing ORPH-12 (refactor round 3, 2026-12-28)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/orphans.md#ORPH-12"
anchors = ["crates/roko-cli/src/runner/projection.rs::Projection", "crates/roko-cli/src/runner/types.rs::RunConfig", "crates/roko-cli/tests/runner_integration.rs", "crates/roko-cli/tests/runner_facades_e2e.rs"]
lane = "rust-cold"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test ! -e crates/roko-cli/src/runner/projection.rs && ! grep -q 'pub projection:' crates/roko-cli/src/runner/types.rs && cargo check -p roko-cli --tests"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T16:42:35Z"
commit = "c4e9a81c5"
executor = "claude-agent"
via = "manual"
size = "S"
claimed_at = "2026-12-30T13:39:03Z"
forced = false
evidence = "c4e9a81c5 deleted crates/roko-cli/src/runner/projection.rs (Projection, RawRuntimeEvent, ProjectionEvent, the dashboard snapshot; 643 lines), RunConfig::projection and its two None inits, and the vocabulary only the projection read: EventCategory and its mappings, StderrSeverity and the runner AgentEvent alias (rg -nw over crates, apps, tests and chain: no production user). runner_integration.rs keeps the bundled-contract checks and its name (done verifies run it); runner_facades_e2e.rs keeps the feedback facade fan-out and per-sink failure containment. c58b9dbd4 then deleted six RunnerEvent constructors whose last callers were those tests (resume_marker, task_attempt_started, task_attempt_completed, the two cancellation constructors, gate_completed); every RunnerEvent variant stays (ORPH-20). -1,327 lines net. Verify static part passes; rcargo check --workspace --all-targets 0 warnings, clippy -D warnings clean, fmt clean; roko-cli tests 4414 passed, 0 failed (runner_integration 3, runner_facades_e2e 2)."
+++

## Problem

`crates/roko-cli/src/runner/projection.rs` (`Projection`, `RawRuntimeEvent`, `ProjectionEvent`, the bounded dashboard
snapshot; 643 lines) has no production caller. Its one hook is `RunConfig::projection`
(`crates/roko-cli/src/runner/types.rs`), whose doc says it "receives every runner / agent event and re-emits it as a
normalized `ProjectionEvent`": production builds every `RunConfig` with `projection: None` (`RunConfig::default`,
`RunConfig::from_roko_config`), and nothing reads the field. The Runner-v2 event loop that published into it was
deleted on 2026-09-06 (`6b5da8616`). Only tests construct a `Projection`: `tests/runner_integration.rs` (step 1) and
`tests/runner_facades_e2e.rs` (both tests).

Found while doing ORPH-12 (find-cba4a0), which deleted roko-cli's other projection layer (`src/projection/`, its CLI
printer and dashboard bridge) and its e2e step.

## Why it matters

Goal `tooling`: a field on the run config that looks like the event path the TUI and HTTP read, and a module and two
integration tests that prove only each other.

## Where

`crates/roko-cli/src/runner/projection.rs`, `crates/roko-cli/src/runner/mod.rs` (the module line and any re-export),
`crates/roko-cli/src/runner/types.rs` (`RunConfig::projection`, its two `None` inits, the doc link at the
`EventCategory` doc), `crates/roko-cli/tests/runner_integration.rs`, `crates/roko-cli/tests/runner_facades_e2e.rs`.

## Plan

Delete the module, the field and the tests' projection parts; keep what those tests check that is live (the stderr
classifier, the bundled contracts, the feedback facade fan-out). Check that `EventCategory` and the event types keep a
production user once `Projection` is gone.

## Done when

The `[[verify]]` passes.

## Notes

`tests/dispatch_feedback_projection_e2e.rs` keeps its name: done items' verify commands run it.
