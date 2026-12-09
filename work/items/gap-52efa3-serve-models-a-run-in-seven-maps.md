+++
id = "gap-52efa3"
kind = "gap"
title = "Serve models a run in seven maps with three status types, and every spawn site pastes the same start barrier, so each new kind of work adds a map, a status route and a cancel branch"
status = "open"
triage = "unverified"
severity = "p2"
goal = "core"
size = "L"
subsystem = ["roko-serve/runs"]
created = 2026-12-09
updated = 2026-12-09
source = "refactor round 2026-12-09, audit findings SERVE-06 and SERVE-14 (tmp/refactor-2026-12-09/audit/serve.md)"
discovered_from = "agent:audit-serve (refactor round 2026-12-09)"
anchors = ["crates/roko-serve/src/state.rs::AppState", "crates/roko-serve/src/routes/run.rs::prepare_run", "crates/roko-serve/src/routes/cancel.rs::cancel_run"]
links = { depends_on = [], blocks = [], related = ["bug-81b194", "bug-7256b9"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rq 'start_rx.await' crates/roko-serve/src && grep -rqw 'struct RunTable' crates/roko-serve/src && grep -rqw 'fn run_cancel_stops_every_kind_of_run' crates/roko-serve/src && cargo test -p roko-serve --lib -- run_cancel_stops_every_kind_of_run"
+++

## Problem

`AppState` models "a run" in seven maps with three status types:

- `active_runs: HashMap<String, RunHandle>` (prompt runs; `status: OperationStatus` plus `verdict:
  Option<RunState>`), `prompt_queue`, `active_plans: HashMap<String, PlanHandle>` (`status: PlanRunStatus {
  state: RunState, .. }`), `plan_queue`, `operations: HashMap<String, OperationHandle>` (plan writes; stringly
  `kind = "plan_generate:<slug>"`, optional `PlanWrite`), `template_runs`, `active_bench_runs`,
  `active_matrix_runs` (state.rs, `AppState`).
- Status is answered per map: `/api/run/{id}/status`, `/api/plans/{id}/status`, `/api/operations/{id}`,
  `/api/runs/{id}/summary`; states can disagree (an `OperationStatus::Completed` run whose `verdict` is
  `Failed`).
- Every spawn site pastes the same race workaround (SERVE-14): create a oneshot, spawn the task whose first line
  is `let _ = start_rx.await;`, insert the handle (holding the JoinHandle) into its map, then `start.send(())`.
  Eight copies: routes/run.rs (`prepare_run` and its callers), routes/plans/authoring.rs (four), and the plan
  run path. `let _` on the receive means a dropped sender starts the task anyway.

The one cancel (bug-81b194, `routes::cancel::cancel_run`) still probes four places in order for the same
reason.

## Why it matters

Every new way to start work adds a map, a status route and a branch in cancel and status; the run model is the
core of serve's control plane.

## Where

`crates/roko-serve/src/state.rs` (`RunHandle`, `PlanHandle`, `PlanRunStatus`, `OperationHandle`, `PlanWrite`,
`OperationStatus`, `RunState`, the queues), `crates/roko-serve/src/routes/run.rs::prepare_run`,
`crates/roko-serve/src/routes/plans/authoring.rs`, `crates/roko-serve/src/routes/cancel.rs::cancel_run`.

## Current state

Not started (refactor round 2026-12-09 ran out of time; audit findings SERVE-06 and SERVE-14).

## Plan

1. `RunTable` in serve: `HashMap<RunId, RunEntry { kind: RunKind::{Prompt, Plan { members, plan_dir },
   PlanWrite { plan_id, title, cancel }, Bench, Matrix}, state: RunState, result: Option<Value>, error:
   Option<String>, cancel: CancelToken, abort: Option<AbortHandle>, started_at, max_usd }>` plus one
   `VecDeque<QueuedRun>`. `OperationStatus` folds into `RunState` + `result`/`error`.
2. `RunTable::spawn(entry, |ctx| async { .. })` inserts the entry and sets its abort handle under the same lock,
   then releases the task: no oneshot barrier at any call site (SERVE-14).
3. The four status routes become views over one lookup (keep their JSON shapes: the portal, CLI and plugin
   read `/api/operations/{id}` and `/api/plans/{id}/status`); `cancel_run` becomes one lookup by kind.
4. roko-runtime's unused `run_registry.rs` (840 lines; only re-exported) is deleted or adopted as the table
   (ask the runtime owner).

## Done when

`rg -n 'start_rx.await' crates/roko-serve/src` is empty; one map holds every run; the run, plan, operation and
summary status tests and the MCP `run_cancel` tests pass, plus one test that cancels each kind through
`run_cancel`.

## Notes

Keep `RunState` (state.rs) as the one state vocabulary: only `succeeded` is a success, `unverified` never is,
`interrupted` means the process died (bug-dceafd). Plan handles stay an hour after they end so
`/plans/{id}/status` still answers (G43). bug-7256b9 (the 500 ms grace-then-abort) lives in the plan-run part of
the cancel.
