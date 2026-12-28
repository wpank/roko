+++
id = "bug-9e4ab2"
kind = "bug"
title = "Supervised processes that exit stay in ProcessSupervisor's table until serve stops, counted as live agents by health, metrics, the dashboard and the daemon, and each one's cancellation watcher waits for its token forever"
status = "done"
triage = "verified"
severity = "p2"
goal = "core"
size = "M"
subsystem = ["roko-runtime/process"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "84e0dc8a9"
source = "audit async-concurrency ASYNC-06 (refactor round 3, 2026-12-22)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/async-concurrency.md#ASYNC-06"
anchors = ["crates/roko-runtime/src/process.rs::ProcessSupervisor::spawn", "crates/roko-runtime/src/process.rs::ProcessHandle", "crates/roko-runtime/src/process.rs::ProcessSupervisor::count"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn an_exited_child_leaves_the_supervisor' crates/roko-runtime/tests && grep -rqw 'fn a_watched_child_that_exits_ends_its_watcher' crates/roko-runtime/src && ! grep -q 'fn reap_exited' crates/roko-runtime/src/process.rs && cargo test -p roko-runtime --test process_supervisor an_exited_child_leaves_the_supervisor && cargo test -p roko-runtime --lib a_watched_child_that_exits_ends_its_watcher"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T17:57:15Z"
commit = "3d82b965e"
forced = false
evidence = "3d82b965e: watch_child, one task per supervised child, owns the tokio Child from spawn to exit: it waits for the exit (which reaps it) while serving the handle requests to stop or kill it, stops the child itself when its cancellation token fires, publishes the exit on a watch channel, removes the handle from the table when nobody else holds it and records the exit in the session ledger, then ends. reap_exited, the separate watchers, take (no caller) and force_kill_sync are gone; signals go only from the owning task after try_wait found the child running. Red first: process_supervisor an_exited_child_leaves_the_supervisor timed out after 30 s with the exited child still counted; process::tests::a_watched_child_that_exits_ends_its_watcher found the watcher alive after 30 s. Green: both, plus gap-7b065c cancellation_watchers_are_tracked_pruned_and_stopped; rcargo test -p roko-runtime lib 138 passed and process_supervisor 11 passed."
+++

## Problem

`ProcessSupervisor` (roko-runtime) never notices that a child it supervises has exited. A child that exits by
itself (a sidecar that crashes, finds its port taken, or fails at boot) stays in the supervisor's table until
`shutdown`, `take` or `shutdown_all` removes it. `reap_exited` would remove it, but nothing calls it. So
`count()`, `list()` and `snapshots()` report dead agents as running: serve's `/health` and `/api/metrics`, the
dashboard's supervised processes, `roko daemon status` and the agents route all count them, and
`restart_agent` finds the dead handle by its label and "shuts it down". The exited child stays a zombie until
serve exits.

Each child spawned with an external cancellation token also gets a watcher task that waits on that token and
nothing else. When the child exits by itself, or is shut down through the supervisor, its watcher goes on
waiting for a token that may never fire: one leaked task per such spawn.

## Why it matters

Status surfaces lie about what runs, and a long-lived serve or daemon collects zombies and watcher tasks.

## Where

- `crates/roko-runtime/src/process.rs`: `ProcessSupervisor::spawn` (the watcher), `reap_exited` (no caller),
  `count`, `list`, `snapshots`, `ProcessHandle` (which owns the `tokio::process::Child`).
- Readers of the table: `crates/roko-serve/src/routes/status/health.rs`, `routes/metrics.rs`,
  `routes/status/dashboard.rs`, `routes/agents.rs`, `crates/roko-cli/src/daemon.rs`.

## Current state

Audit finding ASYNC-06 (`tmp/refactor-2026-12-09/r3/audit/async-concurrency.md`, p2), re-checked against
6cc95ee07: `reap_exited` has no caller outside its own test, and the watcher spawned in `spawn` only awaits
`token.cancelled()`. ASYNC-05 (bug-c08a48) already sends the child's output to bounded logs.

## Plan

One task per child owns it and ends with it. The task waits for the child's exit (tokio's `Child::wait` is
cancel-safe) and serves the handle's requests to stop or kill it; when the child exits, it publishes the exit,
removes the handle from the table when nobody else holds it, and records the exit in the session ledger. The same
task watches the external token, so the watcher ends with the child too. `reap_exited` and the separate watcher
list go.

## Done when

The verify passes: a child that exits leaves the supervisor (`count() == 0`) with its exit recorded, and a child
with an external token that exits by itself leaves no task behind.

## Notes

A caller that `take`s a handle owns it: the task never removes a handle it no longer finds in the table, and the
owner records the child's end, as before.
