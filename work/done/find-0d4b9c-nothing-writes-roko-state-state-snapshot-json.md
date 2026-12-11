+++
id = "find-0d4b9c"
kind = "finding"
title = "Nothing writes .roko/state/state-snapshot.json or executor.json since Runner-v2 went, yet roko-runtime, serve, the TUI, roko diagnose and roko-core still read them"
status = "done"
triage = "verified"
severity = "p3"
goal = "core"
size = "L"
subsystem = ["roko-cli/tui"]
created = 2026-12-11
updated = 2026-12-11
last_verified = 2026-12-11
last_verified_rev = "6b6ff0849"
source = "refactor round 2026-12-09, cross-cutting worker RG4 (xcut), 2026-12-11"
discovered_from = "agent:refactor-2026-12-09 RG4 (xcut)"
anchors = ["crates/roko-runtime/src/state_snapshot.rs::load_durable_runner_projection", "crates/roko-serve/src/runtime_projection.rs", "crates/roko-cli/src/tui/dashboard.rs", "crates/roko-cli/src/commands/diagnose.rs", "crates/roko-core/src/dashboard_snapshot.rs"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test ! -e crates/roko-runtime/src/state_snapshot.rs && ! grep -rqE 'STATE_SNAPSHOT_RELATIVE_PATH|load_durable_runner_projection|LEGACY_EXECUTOR_RELATIVE_PATH' crates/ && cargo check --workspace --all-targets"

[closed]
at = 2026-12-11
at_ts = "2026-12-11T16:37:21Z"
commit = "6b6ff0849"
by = "commit trailer"
executor = "claude-agent"
forced = false
evidence = "6b6ff0849 deletes roko-runtime's state_snapshot.rs and every reader of state-snapshot.json and executor.json (hub bootstrap, serve runtime projection, TUI, diagnose, show, status, plan list/show, resume, init, roko-core's dashboard loader); the hub seeds from the durable stores, and the views take run state from the Graph checkpoints and the hub. Verify: the static part passes and cargo check --workspace --all-targets is clean; roko-core, roko-runtime, roko-serve, roko-acp and roko-cli tests pass."
+++

## Problem

No production code writes `.roko/state/state-snapshot.json` (roko-runtime's `StateSnapshot`; only tests construct
one) or the older `.roko/state/executor.json`: the Runner-v2 loop that wrote both was deleted on 2026-09-06.
Their readers remain and only ever see files an older roko left:

- roko-runtime: `state_snapshot.rs` (1,980 lines: `load_durable_runner_projection`,
  `load_durable_dashboard_projection`, `validate_state_snapshot`, the legacy executor normalizer) and
  `state_hub.rs`'s bootstrap from it.
- roko-serve: `runtime_projection.rs` (`runner_projection_source`, `RunnerProjectionSource::StateSnapshot`) and
  `routes/workspaces.rs`.
- roko-cli: the TUI (`tui/dashboard.rs`, `tui/dashboard_model.rs`, `tui/event_log_follow.rs`),
  `commands/diagnose.rs`, `graph_checkpoint.rs`, `repl.rs` and `surface_inventory.rs` (executor.json).
- roko-core: `dashboard_snapshot.rs` reads `executor.json`; `layout.rs` names both paths. roko-acp's slash commands
  name `executor.json`.

## Why it matters

A second, dead source of run state beside the Graph checkpoint (`.roko/state/graph/<plan>/checkpoint.json`), which
every reader has to reconcile with (`RunnerProjectionSource`), and about 3,000 lines that compile for nothing. A stale
snapshot left by an older roko can still show an old plan as running.

## Where

`crates/roko-runtime/src/state_snapshot.rs::load_durable_runner_projection` and the readers above.

## Current state

Found by the refactor round's cross-cutting worker (RG4, 2026-12-11); the roko-runtime README already says no
production code writes the file. Nothing deleted yet: the readers span roko-serve and roko-cli files other workers
of that round owned.

## Plan

1. Delete `state_snapshot.rs`'s loaders and `StateSnapshot`, and the state hub's bootstrap from it.
2. In each reader, drop the snapshot branch and keep the Graph checkpoint path; drop `RunnerProjectionSource`.
3. Drop the `executor.json` readers (roko-core `dashboard_snapshot.rs`, roko-cli `repl.rs`, `graph_checkpoint.rs`,
   roko-acp), keeping serve's retention sweep of old `executor.json.bak.*` files if it still matters.
4. Run the TUI, serve and diagnose tests; check `roko dashboard` and `roko diagnose` on a workspace with only Graph
   checkpoints.

## Done when

The `[[verify]]` passes and the TUI, serve and diagnose tests pass.

## Notes

Old workspaces lose nothing that is still true: a Runner-v2 snapshot describes a run no current roko can resume.
