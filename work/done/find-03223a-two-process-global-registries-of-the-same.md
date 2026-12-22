+++
id = "find-03223a"
kind = "finding"
title = "Two process-global registries of the same open checkpoints: RUNNING_PLAN_CHECKPOINTS and OPEN_COMMITS"
status = "done"
triage = "verified"
severity = "p3"
size = "S"
subsystem = ["roko-cli/graph_execution"]
created = 2026-12-10
updated = 2026-12-15
last_verified = 2026-12-15
last_verified_rev = "bd815ad11"
source = "tmp/refactor-2026-12-09/audit/cli-exec.md#EXEC-15"
anchors = ["crates/roko-cli/src/graph_execution/plan_runner.rs::RunningPlanCheckpoint", "crates/roko-cli/src/graph_checkpoint.rs::mark_running_checkpoint_interrupted"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rq 'RUNNING_PLAN_CHECKPOINTS' crates/ && grep -rqw 'fn a_forced_exit_marks_running_checkpoints_interrupted' crates/roko-cli/src/ && cargo test -p roko-cli --lib a_forced_exit_marks_running_checkpoints_interrupted"

[closed]
at = 2026-12-15
at_ts = "2026-12-15T13:45:02Z"
commit = "bd815ad11"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-15T12:25:26Z"
forced = false
evidence = "bd815ad11: RUNNING_PLAN_CHECKPOINTS and RunningPlanCheckpoint are deleted; force_exit calls graph_checkpoint::mark_open_checkpoints_interrupted, which walks OPEN_COMMITS. a_forced_exit_marks_running_checkpoints_interrupted (rewritten) and the bug-4641e3 and gap-dc1d16 tests pass (roko-cli lib suite: 3651 passed)."
+++

## Problem

Two process-global registries hold the same open checkpoints: `plan_runner.rs`'s `RUNNING_PLAN_CHECKPOINTS:
Mutex<BTreeSet<PathBuf>>` (filled by the `RunningPlanCheckpoint` guard) lists the manifests a forced exit marks
`interrupted`, and each is then looked up again in `graph_checkpoint.rs`'s `OPEN_COMMITS: Mutex<BTreeMap<PathBuf,
Weak<CheckpointCommits>>>` ("a checkpoint this process has open is marked through its commit point"). Both are keyed by
the manifest path and live for the same span (a plan's run).

## Why it matters

Two globals that must agree; a plan that forgets the `RunningPlanCheckpoint` guard is skipped by a forced exit although
its commit point is open (bug-4641e3's guarantee). Audit finding EXEC-15.

## Where

`crates/roko-cli/src/graph_execution/plan_runner.rs`: `RUNNING_PLAN_CHECKPOINTS`, `RunningPlanCheckpoint`, `force_exit`,
`mark_checkpoints_interrupted`; `crates/roko-cli/src/graph_checkpoint.rs`: `OPEN_COMMITS`,
`mark_running_checkpoint_interrupted`.

## Current state

Unchanged (not reached in the 2026-12-09 refactor round, RD2).

## Plan

Drop `RUNNING_PLAN_CHECKPOINTS` and `RunningPlanCheckpoint`; add
`graph_checkpoint::mark_open_checkpoints_interrupted(by, timeout)` that walks `OPEN_COMMITS` (live `Weak`s only) on its
own thread, as `mark_checkpoints_interrupted` does, and call it from `force_exit`. serve never installs the CLI signal
handlers, so it is unaffected.

## Done when

`rg -n 'RUNNING_PLAN_CHECKPOINTS' crates/` is empty and the bug-4641e3 forced-exit tests in plan_runner.rs
(`rg -n '4641e3' crates/roko-cli/src`) pass.
