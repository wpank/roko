+++
id = "bug-7a89a9"
kind = "bug"
title = "roko serve's model call service shares one convergence history across independent requests: a call with no run id falls back to the service's per-process run id, so the third client in a row asking for the same answer gets 'convergence detected after 3 identical outputs'"
status = "done"
triage = "verified"
severity = "p2"
goal = "core"
size = "S"
subsystem = ["roko-agent/model_call_service"]
created = 2026-11-22
updated = 2026-12-30
last_verified = 2026-11-22
last_verified_rev = "1d2146874"
source = "round v8 lead: release PR #89's Test + Clippy on Linux, run 44625006448 (roko-serve routes::gateway batch test)"
discovered_from = "agent:roko-recovery (round v8, 2026-11-22)"
anchors = ["crates/roko-agent/src/model_call_service.rs::ModelCallService", "crates/roko-serve/src/routes/gateway.rs"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = ["bug-215cc5"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn convergence_is_checked_per_run_and_never_across_standalone_calls' crates/roko-agent/ && cargo test -p roko-agent --lib -- convergence_is_checked_per_run && cargo test -p roko-serve --lib -- routes::gateway::tests::batch_submit_dispatches_concurrently"
superseded = "2026-12-30: c99e07aa4 deleted the inference gateway routes with routes::gateway::tests::batch_submit_dispatches_concurrently, so the last step ran no test; verify 2 keeps the model call service's convergence test"
superseded_by = "c99e07aa4"

[[verify]]
command = "grep -rqw 'fn convergence_is_checked_per_run_and_never_across_standalone_calls' crates/roko-agent/ && cargo test -p roko-agent --lib -- convergence_is_checked_per_run"

[closed]
at = 2026-11-22
at_ts = "2026-11-22T16:14:39Z"
commit = "65dcd44a7"
forced = false
evidence = "65dcd44a7 on work/bug-7a89a9. PR #89 Test + Clippy on Linux (run 44625006448) failed routes::gateway::tests::batch_submit_dispatches_concurrently \"all items should succeed\". Not the stdin race: ModelCallService::call keyed its convergence guard (ConvergenceDetectionCell 5/0.85/3) by {run_id}:{role}, and a request with no run id fell back to the service run id, one per roko serve process, so independent gateway requests shared one history; the third client in a row to get the same answer got \"convergence detected after 3 identical outputs\" (the batch three items all answered \"batch reply\", req-2 failed). The test checked only after a 100 ms sleep and only if the batch had finished, so it usually checked nothing (80 of 80 local runs passed vacuously). Fix: the guard checks only a request that names its run (req.run_id), against that run history; a standalone call is neither checked nor recorded; run-scoped callers (roko-gateway provider session id) keep it. Rejected: skipping the guard only for caller == serve, which leaves the same false positive for every other caller without a run id. The batch test waits for its batch with a deadline and prints the items. Red first: convergence_is_checked_per_run_and_never_across_standalone_calls third standalone call failed on convergence; the waited batch test failed req-2 every time. Green: both pass; the new test also shows a run third identical answer trips the guard and another run starts fresh; roko-agent model_call_service and process::stdin tests 60; the batch test 16 of 16 run 4 at a time; roko-serve lib 1104; workspace clippy clean."
+++

## Problem

`ModelCallService::call` guards against convergence: when the last three outputs of a run's role are near-identical, it
fails the call (`ConvergenceDetectionCell(5, 0.85, 3)`, keyed by `{run_id}:{role}`). The guard exists to catch an
agent looping inside one run.

A request without a run id of its own falls back to the service's run id. `roko serve` builds its service once, so
every independent gateway request shares one convergence history: completions from different clients, batch items,
provider tests. So do the side calls that send no run id, such as web search, research and dreams. In production, the
third client in a row asking roko serve for the same answer (an "OK", a yes or no, a label) gets "gateway error
(convergence): convergence detected after 3 identical outputs".

Seen on 2026-11-19 in release PR #89's Test + Clippy on Linux (run 44625006448).
`routes::gateway::tests::batch_submit_dispatches_concurrently` failed "all items should succeed": its mock provider
answers "batch reply" to all three items, and req-2 failed on convergence.
- **Why it flaked:** the test checks after a 100 ms sleep, and only if the batch has finished by then. Otherwise it
  passed without checking anything, which is why it passed on the run before and 80 times in a row locally.
- **Deterministic once waited:** made to wait for the batch, it fails req-2 every time.

## Why it matters

Goal core. Independent API calls fail because other clients happened to get the same answer. The guard should only see
one run's calls.

## Where

- `crates/roko-agent/src/model_call_service.rs::ModelCallService::call`: the convergence key.
- `crates/roko-serve/src/routes/gateway.rs`: the batch test's 100 ms check.

## Plan

1. The guard checks only a request that names its run (`req.run_id`), against that run's history. A standalone call
   has no loop to detect, so it is neither checked nor recorded.
2. A test shows that a run-scoped request still trips the guard on its third identical answer, so the change can't
   turn the guard off unseen. It also shows that three standalone calls with the same answer all succeed.
3. The batch test waits for its batch, with a deadline, and prints the items if one fails.

Rejected: skip the guard only for serve's gateway requests (`caller == serve`). That fixes one caller and leaves the
same false positives for every other caller without a run id: chat, web search, research, dreams. The guard's scope,
one run, is the actual rule.

## Done when

Standalone calls never trip the guard, a run still does, and the `[[verify]]` passes.
