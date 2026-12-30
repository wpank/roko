+++
id = "gap-721364"
kind = "gap"
title = "Nine test helpers multiplied timeouts by ten when CI=true: waits for an event were short off CI, timeouts that must fire were stretched, and sleeps stood in for conditions"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["roko-gate", "roko-runtime", "roko-agent", "roko-agent-server", "roko-learn"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "b27e91d68"
source = "audit flaky-tests FLK-07 (refactor round 3, 2026-12-22)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/flaky-tests.md#FLK-07"
anchors = ["crates/roko-gate/src/shell.rs", "crates/roko-runtime/tests/process_supervisor.rs", "crates/roko-agent/src/openai_compat_backend.rs", "crates/roko-agent/tests/process_integration.rs", "crates/roko-agent-server/src/features/logs.rs", "crates/roko-learn/tests/cascade_router_integration.rs", "crates/roko-learn/tests/model_router_integration.rs"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rnE 'fn scaled_test_timeout_ms|fn scaled_test_duration|fn test_timeout\\(' crates/ --include='*.rs' && grep -qw 'fn timeout_kills_shell_descendants' crates/roko-gate/src/shell.rs && cargo test -p roko-gate --lib -- --test-threads 16 shell::tests verify_chain_gate::tests integration_gate::tests && cargo test -p roko-runtime --test process_supervisor -- --test-threads 16 && cargo test -p roko-learn --test cascade_router_integration --test model_router_integration && cargo test -p roko-agent --test process_integration && cargo test -p roko-agent-server --lib -- features::logs"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T14:06:30Z"
commit = "cc35223c1"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "cc35223c1: the nine CI-scaling helpers are gone (grep for scaled_test_timeout_ms, scaled_test_duration and test_timeout finds none in crates/) and no use needed a scale, so there is no shared helper to place: waits for an event poll under a fixed 30 s deadline, waits that must run out stay short and unscaled, the supervisor SIGTERM test waits for a file its child creates once its trap is set, the router tests date their seed file an hour back with File::set_modified, and the kill_tree test polls for the pid to go. CONTRIBUTING.md (Writing tests) states the convention (2291ba306). From the test binaries in the rcargo fenced environment at 16 threads with CI=true: the roko-gate shell, verify_chain_gate, integration_gate, compile and payload tests (103) pass 10 of 10 runs, and 5 of 5 with CI=false; process_supervisor (8), the sidecar logs tests (3), both router tests, process_integration and the two changed openai_compat_backend tests pass 10 of 10 each. Suites under rcargo for the seven touched crates: 10945 passed, 0 failed, 60 ignored; clippy -D warnings clean; nightly fmt."
+++

## Problem

Nine test helpers, all added by one automated "timeout-flake audit" commit (35e11296c, 2026-04-17), multiplied a
test's timings by ten when `CI=true`: `scaled_test_timeout_ms` in roko-gate's `shell.rs`, `verify_chain_gate.rs`
and `integration_gate.rs`, roko-agent-server's `features/logs.rs`, roko-learn's `cascade_router_integration.rs` and
`model_router_integration.rs`, roko-runtime's `process_supervisor.rs` (with `scaled_test_duration`), roko-agent's
`process_integration.rs`, and `test_timeout` in roko-agent's `openai_compat_backend.rs` (the audit counted seven).

Scaling was the wrong tool for most of what it scaled:

- Waits for something that must happen (a stopped process, a logged line, a stream's first chunk) got short
  deadlines everywhere but GitHub Actions. A loaded developer machine (parallel agents, cargo `-j10`) or a Docker
  reproduction got the unscaled ones, which is where "not reproducible on CI" flakes come from.
- Timeouts that must fire were scaled too, which can only hurt. `timeout_kills_shell_descendants` raced a 100 ms
  gate timeout against a descendant's `sleep 1`; on CI the timeout became 1000 ms, the same second, and the 1.5 s
  check after it became 15 s.
- Sleeps that ordered events were scaled instead of replaced: the process-supervisor test slept 100 ms (1 s on CI)
  hoping its child had set its SIGTERM trap; the router tests slept 20 ms (200 ms) so a rewrite's mtime would be
  later, which depends on the file system's timestamp granularity, not on load.

## Why it matters

The copies hide flakes on CI while leaving them on developer machines, slow CI down where nothing needs it, and
can drift apart.

## Where

The nine helpers above and their callers.

## Current state

Fixed on branch `work/r3-flakes-env` with no helper at all: no use needed a scale.

- Waits for something that must happen poll under a fixed 30 s deadline (`DEADLINE` in process_supervisor.rs and
  openai_compat_backend.rs's tests, the logs test, the process-integration test). A deadline that ends as soon as
  the event comes costs nothing on an idle machine.
- Waits that must run out stay short and unscaled (gate timeouts of 80 to 150 ms against 10 s sleeps, a 10 ms
  `wait_all`, 50 ms and 200 ms grace periods); `timeout_kills_shell_descendants` keeps 100 ms against `sleep 1`.
- The supervisor test's child creates a file once its trap is set, and the test waits for it; the router tests date
  their seed file an hour back (`File::set_modified`, as `roko-gate/tests/compile_real_project.rs` does) instead
  of sleeping; the process-integration test polls for the pid to be gone instead of sleeping 200 ms.

CONTRIBUTING.md ("Writing tests") states the convention.

## Plan

As above: delete each helper, and per call site use a long deadline (expected event), keep a short unscaled one
(timeout that must fire), or replace the sleep with an observable condition.

## Done when

`grep -rnE 'fn scaled_test_timeout_ms|fn scaled_test_duration|fn test_timeout\(' crates/` finds nothing and the
changed tests pass at 16 threads, with `CI=true` and without. The `[[verify]]` checks it.

## Notes

Found by the round-3 flakiness audit (FLK-07). The audit proposed a shared `roko_core::testing::time_scale()` for
"the few that need a scale"; none did, so there is no helper to place. roko-cli's `term_style.rs` reads `CI` for
terminal styling, not for timing.
