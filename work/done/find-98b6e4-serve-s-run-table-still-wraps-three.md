+++
id = "find-98b6e4"
kind = "finding"
title = "Serve's run table still wraps three handle types with three status vocabularies (OperationStatus, PlanRunStatus, RunState): fold them into one RunState with result and error"
status = "done"
triage = "verified"
severity = "p3"
goal = "core"
size = "M"
subsystem = ["roko-serve/runs"]
created = 2026-12-16
updated = 2026-12-17
last_verified = 2026-12-17
last_verified_rev = "b12f0e94e"
source = "refactor round 2 (R2-7 serve), follow-up of gap-52efa3"
discovered_from = "gap-52efa3"
anchors = ["crates/roko-serve/src/run_table.rs::Run", "crates/roko-serve/src/state.rs::OperationStatus"]
links = { depends_on = [], blocks = [], related = ["gap-52efa3"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rqE 'enum OperationStatus|struct PlanRunStatus' crates/roko-serve/src"

[closed]
at = 2026-12-17
at_ts = "2026-12-17T16:17:51Z"
commit = "b12f0e94e"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "M"
claimed_at = "2026-12-17T15:42:47Z"
forced = false
evidence = "OperationStatus, PlanRunStatus and RunHandle::verdict folded into one RunStatus (state, result, error, ended_at) on every run table handle, with the dead-task rule once in RunStatus::state_while (crates/roko-serve/src/state.rs); operations.jsonl rows convert at the file edge through a private OperationRow in the old tagged shape (operations.rs). crates/roko-serve/tests/run_status_replies.rs, the whole-reply characterization of the REST status routes, the MCP tools and the kept record both ways, committed before the fold (4296551f3), passes unchanged; rcargo test -p roko-serve green; the verify grep is empty."
+++

## Problem

gap-52efa3 put every run serve holds into one table (`crates/roko-serve/src/run_table.rs`: `RunTable`, one map and
the queue behind `AppState::runs`), with one spawn helper and one lookup for the cancel. The entries still wrap the
three handle types of before, each with its own status vocabulary:

- `Run::Prompt(RunHandle)`: `status: OperationStatus` (`Running`, `Completed { result }`, `Failed`, `Cancelled`)
  plus `verdict: Option<RunState>`, folded by `routes::run::run_handle_state`;
- `Run::Plan(PlanHandle)`: `status: PlanRunStatus { state: RunState, error, finished_at }`, with `PlanHandle::state`
  reading a finished task as `failed`;
- `Run::Operation(OperationHandle)`: `status: OperationStatus`, whose `completed` the operations route reports.

So a prompt run can still say `OperationStatus::Completed` while its verdict is `Failed`, and each status route
translates its own type.

## Why it matters

gap-52efa3's plan step 1 wanted one vocabulary (`RunState`, where only `succeeded` is a success) with a run's result
and error beside it; three types keep three translations and the chance of two answers for one run.

## Where

`crates/roko-serve/src/state.rs` (`RunHandle`, `PlanHandle`, `PlanRunStatus`, `OperationHandle`,
`OperationStatus`), `crates/roko-serve/src/run_table.rs`, `routes/run.rs::run_handle_state`,
`operations.rs::status_json`, the status routes.

## Plan

Give `Run` one `state: RunState`, `ended_at`, `result: Option<Value>` and `error: Option<String>` beside the
kind-specific parts, and fold `OperationStatus` into them; keep the JSON of `GET /api/run/{id}/status`,
`GET /api/plans/{id}/status`, `GET /api/operations/{id}` (`completed`, which the portal reads) and
`GET /api/runs/{id}/summary`, and the MCP tools' replies. `.roko/state/operations.jsonl` stores
`OperationStatus`: read the old rows.

## Done when

`rg -n 'enum OperationStatus|struct PlanRunStatus' crates/roko-serve/src` is empty and the status route and MCP tests
pass unchanged.

## Notes

- 2026-12-16 (refactor round 2, R2-15 mcp): not started, sized only. `OperationStatus` and `PlanRunStatus` have 88
  uses outside `state.rs` in 11 files (`operations.rs` 19, `routes/plans/authoring.rs` 21, `routes/run.rs` 13,
  `routes/plans/run_control.rs` 10, `routes/plans/tests.rs` 7, `routes/mcp.rs` 6, `routes/agents.rs` 5, the rest 1 to 3).
  `.roko/state/operations.jsonl` keeps `FinishedOperation { status: OperationStatus }` serialized with
  `tag = "state"`, so rows read `{"state": "completed", "result": ...}`, `{"state": "failed", "error": ...}` or
  `{"state": "cancelled"}`: a folded status that reads them needs `completed` as an alias of `succeeded`, and
  `GET /api/operations/{id}` must keep answering `completed`, which the portal reads.
- 2026-12-17 (refactor round 2, R2-16 decide): not started; R2-16 spent its session on the three items Will decided
  and two learning follow-ups. A shape that fits the sizing above: one `RunStatus { state: RunState, result:
  Option<String>, error: Option<String>, ended_at: Option<DateTime<Utc>> }` on all three handles, replacing
  `OperationStatus`, `PlanRunStatus` and `RunHandle::verdict` (a prompt run's end writes its verdict straight into
  `state`, so `run_handle_state` and `PlanHandle::state`'s "finished task reads failed" rule become one method on the
  entry). `.roko/state/operations.jsonl` keeps its row format both ways through a private serde shape with
  `tag = "state"` (`completed` with `result`, `failed` with `error`, `cancelled`), converted to and from `RunStatus`
  at the file's edge, so an older roko reads new rows and this one reads old rows; `GET /api/operations/{id}` keeps
  answering `completed` from that shape. Check the MCP replies (`run_status`, `run_cancel`) with the existing
  routes/mcp.rs tests unchanged.
