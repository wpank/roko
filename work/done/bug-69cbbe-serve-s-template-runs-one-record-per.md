+++
id = "bug-69cbbe"
kind = "bug"
title = "Serve's template_runs, one record per webhook dispatch and worker callback that nothing reads since the /api/metrics reads went (009304de3), grows forever and is cloned and pretty-printed whole into server-state.json at every shutdown"
status = "done"
triage = "verified"
severity = "p3"
goal = "core"
size = "S"
subsystem = ["roko-serve/state"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "3b6f72063"
source = "audit async-concurrency ASYNC-07 (refactor round 3, 2026-12-22)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/async-concurrency.md#ASYNC-07"
anchors = ["crates/roko-serve/src/state.rs::AppState::save_snapshot", "crates/roko-serve/src/state.rs::ServerStateSnapshot", "crates/roko-serve/src/dispatch.rs::record_template_run", "crates/roko-serve/src/routes/deployments.rs::receive_callback"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rqE '[.]template_runs|TemplateRunRecord|record_template_run' crates/roko-serve/src && grep -rqw 'fn a_snapshot_with_template_runs_still_restores' crates/roko-serve/src && cargo test -p roko-serve --lib a_snapshot_with_template_runs_still_restores"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T17:32:21Z"
commit = "3b6f72063"
forced = false
evidence = "3b6f72063: AppState::template_runs, TemplateRunRecord, record_template_run (webhook dispatch) and the worker callback push are gone, and ServerStateSnapshot keeps only the discovered agents, so nothing grows per dispatch and shutdown writes no record history; nothing read the records since 009304de3 deleted the /api/metrics reads (the audit reviewer route is a test in deployments.rs). An older server-state.json with template_runs still restores its discovered agents (a_snapshot_with_template_runs_still_restores, which also checks the saved snapshot has no template_runs); the callback tests check the WorkerTaskCompleted event instead. rcargo test -p roko-serve --lib 962 passed."
+++

## Problem

`AppState::template_runs` gets one `TemplateRunRecord` per webhook dispatch (`dispatch.rs::record_template_run`)
and per worker callback (`routes/deployments.rs::receive_callback`), with no cap, so it grows for as long as serve
or the daemon runs. Every shutdown clones the whole map and writes it, pretty-printed, into
`.roko/state/server-state.json`, and every start parses it back.

Nothing reads it. The records were for the metrics summary routes, and `009304de3` (2026-12-10) deleted the
`/api/metrics*` reads that used them; the only readers left are two tests in `routes/deployments.rs`. The audit
took one of those tests for a reviewer route that reads it.

## Why it matters

Unbounded memory in a long-lived process, and a snapshot that grows on every webhook and makes each stop and
start slower, for data no route, view or other binary reads.

## Where

- `crates/roko-serve/src/state.rs`: the `template_runs` field, `TemplateRunRecord`, `save_snapshot`,
  `restore_snapshot`, `ServerStateSnapshot`.
- `crates/roko-serve/src/dispatch.rs::record_template_run`, `crates/roko-serve/src/routes/deployments.rs`
  (`receive_callback`).

## Current state

Audit finding ASYNC-07 (`tmp/refactor-2026-12-09/r3/audit/async-concurrency.md`, p3), re-checked against
6cc95ee07: `rg 'template_runs' crates` finds the two pushes, the snapshot and the tests only; no route, the
portal, the Hermes plugin or another binary reads `template_runs` or `server-state.json`.

## Plan

The audit proposed a cap. With no reader, delete the records instead: the field, the type, both pushes and the
snapshot's `template_runs`. The snapshot keeps the discovered agents, and an older `server-state.json` that still
has `template_runs` restores as before (serde ignores the unknown key). The callback tests check what the callback
does instead: its reply and its `WorkerTaskCompleted` event.

## Done when

The verify passes: roko-serve has no `template_runs` field, `TemplateRunRecord` or `record_template_run`, and an
old snapshot with `template_runs` still restores its discovered agents.

## Notes

`server-state.json` is read only by `AppState::restore_snapshot`.
