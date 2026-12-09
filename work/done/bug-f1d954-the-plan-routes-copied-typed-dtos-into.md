+++
id = "bug-f1d954"
kind = "bug"
title = "The plan routes copied typed DTOs into json! field by field (the bug-35c1f3 pattern), so the next DTO field would be dropped from the wire"
status = "done"
triage = "verified"
severity = "p2"
goal = "core"
size = "S"
subsystem = ["roko-serve/plans"]
created = 2026-12-09
updated = 2026-12-09
last_verified = 2026-12-09
last_verified_rev = "17d7a15d6"
source = "refactor round 2026-12-09, audit finding SERVE-04 (tmp/refactor-2026-12-09/audit/serve.md)"
discovered_from = "agent:audit-serve (refactor round 2026-12-09)"
anchors = ["crates/roko-serve/src/routes/plans/reads.rs::plan_tasks", "crates/roko-serve/src/routes/plans/reads.rs::get_plan", "crates/roko-serve/src/routes/plans/reads.rs::list_plans", "crates/roko-serve/src/plan_types.rs::PlanDetailDto"]
links = { depends_on = [], blocks = [], related = ["bug-35c1f3"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qw 'fn plan_tasks_route_sends_the_dto_as_it_serializes' crates/roko-serve/src/routes/plans/tests.rs && ! grep -q 'v\\[\"completed_task_count\"\\]' crates/roko-serve/src/routes/plans/reads.rs && cargo test -p roko-serve --lib -- routes::plans::tests::plan_"

[closed]
at = 2026-12-09
at_ts = "2026-12-09T19:01:23Z"
commit = "17d7a15d6"
by = "commit trailer"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "17d7a15d6 on work/refactor-serve. plan_tasks returns Json(PlanTasksDto) (title stays on the wire as null); list_plans returns PlanSummaryRow (flattened summary, completed_task_count, writing) and writing_rows builds typed rows; get_plan returns PlanDetailDto with LastRunDto (flattened CheckpointRun, max_usd, started_at). plan_tasks_route_sends_the_dto_as_it_serializes passed on the old code and the new (wire shape unchanged); roko-serve passes in full (lib 1113 and every integration test, including the plan list, writing-row and plan-detail tests); clippy (CI form) clean."
+++

## Problem

The plan routes copied typed DTOs into `json!` field by field, the pattern that dropped `plan_checks` and
`workspace_rungs` from the wire once (gap-c1726f, bug-35c1f3):

- `GET /api/plans/{id}/tasks` (`reads.rs::plan_tasks`) rebuilt `PlanTasksDto` key by key, and each task went
  through `serde_json::to_value(t).unwrap_or(Value::Null)`, so a task that failed to serialise reached clients
  as `null`;
- `GET /api/plans/{id}` (`get_plan`) serialised `PlanSummaryDto` and patched the `Value`: `completed_task_count`,
  `resumable_run`, `last_run`, `last_run.max_usd`, `last_run.started_at`;
- `GET /api/plans` (`list_plans`) patched `completed_task_count` into each row, and `writing_rows` hand-built a
  summary row for each plan being written.

The next field added to any of these DTOs would be silently dropped from the wire again.

## Why it matters

The portal, the CLI and the Hermes plugin read these three routes.

## Where

`crates/roko-serve/src/routes/plans/reads.rs` (`list_plans`, `writing_rows`, `get_plan`, `plan_tasks`),
`crates/roko-serve/src/plan_types.rs` (`PlanTasksDto`, `PlanSummaryRow`, `PlanDetailDto`, `LastRunDto`).

## Current state

Fixed on branch work/refactor-serve (refactor round 2026-12-09, audit finding SERVE-04).

## Plan

- `plan_tasks` returns `Json(PlanTasksDto)`; `title` loses `skip_serializing_if` so it stays on the wire as
  null when absent, as the hand-built body sent it.
- `PlanSummaryRow { #[serde(flatten)] summary, completed_task_count, writing }` for the list (and the writing
  rows), and `PlanDetailDto { #[serde(flatten)] row, resumable_run, last_run: Option<LastRunDto> }` with
  `LastRunDto { #[serde(flatten)] run: CheckpointRun, max_usd, started_at }` for the detail. Same keys, same
  null-vs-absent as before.

## Done when

`plan_tasks_route_sends_the_dto_as_it_serializes` (written first, passing on the old code too: the wire shape
is unchanged) and the existing plan-route tests (`plan_detail_names_its_last_run`, the list and writing-row
tests, the MCP plan-detail tests) pass.

## Notes

`mcp.rs` and `plans/authoring.rs` still add keys to `json!` answers (`answer["resumes"]`, `answer["max_usd"]`);
those are MCP and authoring answers built as JSON, not copies of a DTO, and are left as they are.
