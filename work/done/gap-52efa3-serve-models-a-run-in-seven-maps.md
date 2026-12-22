+++
id = "gap-52efa3"
kind = "gap"
title = "Serve models a run in seven maps with three status types, and every spawn site pastes the same start barrier, so each new kind of work adds a map, a status route and a cancel branch"
status = "done"
triage = "verified"
severity = "p2"
goal = "core"
size = "L"
subsystem = ["roko-serve/runs"]
created = 2026-12-09
updated = 2026-12-16
last_verified = 2026-12-16
last_verified_rev = "c0e3e9b88"
source = "refactor round 2026-12-09, audit findings SERVE-06 and SERVE-14 (tmp/refactor-2026-12-09/audit/serve.md)"
discovered_from = "agent:audit-serve (refactor round 2026-12-09)"
anchors = ["crates/roko-serve/src/state.rs::AppState", "crates/roko-serve/src/routes/run.rs::prepare_run", "crates/roko-serve/src/routes/cancel.rs::cancel_run"]
links = { depends_on = [], blocks = [], related = ["bug-81b194", "bug-7256b9"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rq 'start_rx.await' crates/roko-serve/src && grep -rqw 'struct RunTable' crates/roko-serve/src && grep -rqw 'fn run_cancel_stops_every_kind_of_run' crates/roko-serve/src && cargo test -p roko-serve --lib -- run_cancel_stops_every_kind_of_run"

[closed]
at = 2026-12-16
at_ts = "2026-12-16T16:42:58Z"
commit = "c0e3e9b88"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "L"
claimed_at = "2026-12-16T15:15:39Z"
forced = false
evidence = "0aeadd7fa removed the three start_rx barriers (each run starts while its map is locked) and added run_cancel_stops_every_kind_of_run (routes/mcp.rs: a plan write, a queued prompt run, a queued plan run, a running plan run and a running prompt run, each cancelled over MCP run_cancel and reported cancelled by run_status). c0e3e9b88 put every run into crates/roko-serve/src/run_table.rs RunTable (one map of Run::{Prompt,Plan,Operation} plus the queue, behind AppState::runs), with RunTable::spawn as the one spawn helper and RunTable::find behind routes::cancel::cancel_run. Status JSON and MCP replies unchanged. roko-serve tests: lib 952 passed, every integration binary and the doctests pass; clippy -p roko-serve clean. Verify passes. Folding the three status types into RunState is filed as find-98b6e4."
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

2026-12-11 (worker RG2, branch work/refactor-serve2), checked against the code:

- The bench and matrix maps are gone with their routes (gap-814eb8), so a run lives in five places: `active_runs`
  (`RunHandle`, prompt runs), `prompt_queue`, `active_plans` (`PlanHandle`), `plan_queue` and `operations`
  (`OperationHandle`, plan writes). `template_runs` is a per-template history list, not a run map. The two queues
  are `std::sync::Mutex<VecDeque<..>>` changed only under the `active_runs` and `active_plans` write locks.
- SERVE-13 is done: `routes/cancel.rs::cancel_run` is the one cancel behind `POST /api/run/{id}/cancel`,
  `POST /api/plans/{id}/cancel` and MCP `run_cancel`. It still probes in order: `plans::cancel_plan_write`
  (operations), `run::cancel_background_run` (active_runs), `run::cancel_queued_prompt_run` (prompt_queue), then
  `plans::cancel_plan_run` (active_plans, plan_queue, and the interrupted-run index).
- SERVE-14: three start barriers remain (`rg -n 'start_rx.await' crates/roko-serve/src`): `routes/run.rs`
  (the prompt run spawn) and two in `routes/plans/authoring.rs` (plan generation and plan revision writes).
- roko-runtime's `run_registry.rs` no longer exists, so step 4 of the old plan is moot.

## Plan

1. `src/run_table.rs`: `RunTable { runs: HashMap<String, RunEntry>, queue: VecDeque<QueuedRun> }` behind one
   `tokio::sync::RwLock` on `AppState`, replacing the five places above. `RunEntry { kind, state: RunState,
   started_at, ended_at, cancel: CancelToken, abort: Option<AbortHandle>, result: Option<Value>, error:
   Option<String> }` with `RunKind::{Prompt { prompt, verdict }, Plan { members, plan_dir, max_usd }, PlanWrite {
   plan_id, title, progress }}`; `OperationStatus` folds into `RunState` plus `result`/`error`.
2. `RunTable::spawn(&self, id, entry, future)`: insert the entry under the write lock, `tokio::spawn` the future,
   then store its `AbortHandle` under the write lock again. The task can find its entry from its first poll, and
   a cancel that lands before the handle is stored still reaches the task through `cancel`, so no call site needs
   a oneshot barrier. Delete the three `start_rx` barriers.
3. Keep the JSON of the four status views (`/api/run/{id}/status`, `/api/plans/{id}/status`,
   `/api/operations/{id}`, `/api/runs/{id}/summary`): the portal, the CLI's serve_client and the Hermes plugin read
   them. `active_run_for` (plan id, run id or member plan id) becomes a `RunTable` lookup.
4. `cancel_run` becomes one lookup that matches on `RunKind`; keep bug-7256b9's grace-then-abort in the plan arm
   and G43's one-hour retention of ended plan entries.
5. Migrate in this order, one commit each, the existing tests green after each: plan writes (`operations`), prompt
   runs (`active_runs`, `prompt_queue`), plan runs (`active_plans`, `plan_queue`), then delete the old maps and
   types. Add `run_cancel_stops_every_kind_of_run` (the verify names it) with the first step.

## Done when

`rg -n 'start_rx.await' crates/roko-serve/src` is empty; one map holds every run; the run, plan, operation and
summary status tests and the MCP `run_cancel` tests pass, plus one test that cancels each kind through
`run_cancel`.

## Notes

Keep `RunState` (state.rs) as the one state vocabulary: only `succeeded` is a success, `unverified` never is,
`interrupted` means the process died (bug-dceafd). Plan handles stay an hour after they end so
`/plans/{id}/status` still answers (G43). bug-7256b9 (the 500 ms grace-then-abort) lives in the plan-run part of
the cancel.
