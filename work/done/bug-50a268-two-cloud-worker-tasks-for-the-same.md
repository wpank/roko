+++
id = "bug-50a268"
kind = "bug"
title = "Two cloud worker tasks for the same repository share one clone directory, so one task's start or cleanup removes the other's clone"
status = "done"
triage = "verified"
severity = "p2"
size = "S"
subsystem = ["roko-cli/worker"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "a749a75e4"
source = "follow-up of SR2-01 (bug-343df3), refactor round 3, 2026-12-28"
discovered_from = "item:bug-343df3"
anchors = ["crates/roko-cli/src/worker/cloud.rs::run_code_implementer_cloud", "crates/roko-cli/src/worker/cloud.rs::git_cleanup"]
links = { depends_on = [], blocks = [], related = ["bug-343df3"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qw 'fn two_tasks_for_one_repository_keep_their_own_clones' crates/roko-cli/src/worker/cloud.rs && cargo test -p roko-cli --lib two_tasks_for_one_repository_keep_their_own_clones"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T17:34:27Z"
commit = "a749a75e4"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "run_code_implementer_cloud (crates/roko-cli/src/worker/cloud.rs) clones into a TaskWorkspace: a directory of the task own, workspace_dir/task-<uuid>/<repo>, the clone keeping the repository name, with no stale-clone removal; when the task ends it removes only its own directory, the plan run worktrees with it (they live in the clone .roko/worktrees). Before, every task used workspace_dir/<repo>, removed it at start and at end, and the worker runs tasks at once. Red first: two_tasks_for_one_repository_keep_their_own_clones, on a scaffold keeping the shared layout, found both tasks in one directory. Green: it passes (distinct dirs, the second task cleanup leaves the first clone, nothing left after both); rcargo test -p roko-cli --lib --bin roko worker:: deploy railway_ 34 and 21 passed; clippy -D warnings clean; docs/v3/28-CLI.md, 32-DEPLOYMENT.md and docker/RAILWAY.md say where a task clones."
+++

## Problem

The cloud worker clones a `code-implementer` task's repository into `<workspace_dir>/<repo>`
(`run_code_implementer_cloud` in `crates/roko-cli/src/worker/cloud.rs`), removes that directory first if it
exists (the "stale clone"), and removes it again when the task ends. The worker's HTTP server runs tasks
concurrently (each `POST /task` gets its own blocking thread), so two tasks for the same repository share one
directory: the second task's start removes the first task's clone while its plan runs, and either task's cleanup
removes the other's clone. Expected: each task works in, and removes, a directory of its own.

## Why it matters

A deployed worker that gets two jobs for one repository (a retry while the first still runs, or two plans of one
repository) corrupts both: the first run loses its checkout mid-plan, and its push or PR step fails or pushes
another task's tree. Found while fixing SR2-01 (bug-343df3), reported as a follow-up.

## Where

- `crates/roko-cli/src/worker/cloud.rs::run_code_implementer_cloud`: the clone path and both removals.
- `crates/roko-cli/src/worker/cloud.rs::git_cleanup`: the removal itself.

## Current state

Read from the code at 6cc95ee07. Plan-run worktrees live inside the clone (`<clone>/.roko/worktrees/`), so a
task's directory holds everything it writes.

## Plan

1. A task gets its own directory, `<workspace_dir>/task-<uuid>/`, with the clone as `<that>/<repo>`; the
   clone keeps the repository's name as its basename.
2. No stale-clone removal (the directory is new); the task removes its own directory, and nothing else, when it
   ends.
3. Test: two tasks for one repository get different directories, and one's cleanup leaves the other's clone.

## Done when

`two_tasks_for_one_repository_keep_their_own_clones` (in `worker::cloud::tests`) passes, red first on the
shared `<root>/<repo>` layout, and the `[[verify]]` with it.

## Notes

A task the process never finishes (a crash) leaves its directory behind; the default root is under `/tmp`.
