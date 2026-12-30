+++
id = "bug-d52170"
kind = "bug"
title = "roko plan status <dir> --json reported each task's status from tasks.toml, and status, plan status and diagnose JSON spelled a run's state three ways with its tasks and spend under different keys"
status = "done"
triage = "verified"
severity = "p2"
goal = "tooling"
size = "M"
subsystem = ["roko-cli/plan-status"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "63b9c6480"
source = "audit cli-consistency CLI-01 (refactor round 4, 2026-12-30)"
discovered_from = "audit:tmp/refactor-2026-12-09/r4/audit/cli-consistency.md#CLI-01"
anchors = ["crates/roko-cli/src/plan_status_view.rs::PlanStatus::report", "crates/roko-cli/src/commands/plan.rs::cmd_plan_dir_status", "crates/roko-cli/src/commands/diagnose.rs::GraphRunInfo", "crates/roko-cli/src/status_view.rs::RunState"]
links = { depends_on = [], blocks = [], related = ["gap-082a14", "gap-9b3047"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qw 'fn plan_status_json_says_what_the_text_says' crates/roko-cli/src/plan_status_view.rs && ! grep -qE '\"not started\"|\"in progress\"|fn plan_status_label' crates/roko-cli/src/commands/plan.rs && cargo test -p roko-cli --lib plan_status_json"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T19:04:55Z"
commit = "63b9c6480"
forced = false
evidence = "63b9c6480: roko plan status <dir> --json serializes PlanStatus::report (crates/roko-cli/src/plan_status_view.rs), the values the text renders: run (null when the plan never ran) with run_id, state, at_ms, tasks {passed,total}, time_ms, spent_usd, cap_usd, checks, priced_as; each task as the run left it (state in the run view words) with authored_status from tasks.toml beside it; plan_check, delivery, next. roko diagnose --json gives its run as run with state, tasks, spent_usd, priced_as (the top-level status, checkpoint_status, run_state.tasks_total/tasks_completed/total_cost_usd and spent_priced_as are gone); status_view::RunState is the one run-state vocabulary of status, plan status and diagnose. No compat keys: only roko-cli tests and scripts/test_run_evidence_graph.py read these JSONs (updated). Red on main behaviour (warm build of b983bde81): a failed demo run plan status --json gave T2 status ready while the text said failed. Green: plan_status_json_says_what_the_text_says, plan_status_json_reads_the_runs_state_in_status_words, graph_report_serializes_tasks_and_resume; the canaries reading plan status JSON pass; rcargo test -p roko-cli all pass (lib 3648, bin 424, 70 integration targets), clippy -D warnings clean, nightly fmt. The tasks reading divergence it surfaced is bug-d7afee."
+++

## Problem

`roko plan status <dir> --json` hand-built its JSON from `tasks.toml`: each task's `status` was the authored value,
which a Graph run never writes back (gap-082a14), so after any run the JSON said `ready` for tasks that passed or
failed, while the text view of the same command reads each task from the run (bug-5013e8). The three run views
also spelled a run's state three ways and put its counts and spend under different keys:

- `roko status --json`: `runs[].state` = `running|passed|not_checked|failed|stopped|interrupted`,
  `runs[].tasks` = `{passed, total}`, `runs[].spent_usd`;
- `roko plan status --json`: `status` = `complete|running|unverified|failed|cancelled|interrupted|not started|in
  progress` plus a redundant `completed`, `tasks_done`/`tasks_total`, no spend at all (though its text shows SPENT);
- `roko diagnose --json`: `status` = `completed|unverified|failed|running|cancelled|interrupted`,
  `graph_run.checkpoint_status`, `run_state.tasks_total/tasks_completed`, spend in both `graph_run.spent_usd` and
  `run_state.total_cost_usd`.

## Why it matters

A script or agent driving roko by `--json` saw a different, wrong answer from what a person sees, and the run
readings rule (TIME, SPENT and CHECKS mean the same on every surface) stopped at the JSON boundary. Audit CLI-01
(p2) of the round-4 CLI audit.

## Where

- `crates/roko-cli/src/plan_status_view.rs`: `PlanStatus` (the one model) and `PlanStatus::report` (its JSON).
- `crates/roko-cli/src/commands/plan.rs::cmd_plan_dir_status`: renders the model as text or `--json`.
- `crates/roko-cli/src/commands/diagnose.rs`: `DiagnoseReport`, `GraphRunInfo` (serialized as `run`).
- `crates/roko-cli/src/status_view.rs::RunState`: the one run-state vocabulary.

## Current state

Fixed on `work/r4-cli-status`. `roko plan status --json` serializes the `PlanStatus` the text renders: `run` (null
when the plan never ran) with `run_id`, `state`, `at_ms`, `tasks`, `time_ms`, `spent_usd`, `cap_usd`, `checks`,
`priced_as`; `tasks`, each as the run left it (`state` in the run view's words) with `authored_status` beside it;
`plan_check`, `delivery` (its shape as before) and `next`. `roko diagnose --json` gives its run as `run` with
`state` (replacing the top-level `status` and `checkpoint_status`), `tasks` (replacing
`run_state.tasks_total/tasks_completed`), `spent_usd` (`run_state.total_cost_usd` is gone) and `priced_as`
(was the top-level `spent_priced_as`). All three use `RunState`'s words and `tasks: {passed, total}` + `spent_usd`.

No old key is kept: nothing outside roko-cli's own tests reads these JSONs (checked: roko-serve and the portal use
serve's own plan DTOs, the Hermes plugin runs only `roko serve …`, `roko init` and `roko config preset` as
subprocesses, and `scripts/run_evidence.py` reads `failed_task` only; its test, which read `status`, now reads
`run.state`).

## Plan

Done as above.

## Done when

`plan_status_json_says_what_the_text_says` passes: a failed plan's `--json` gives T2 `"state": "failed"` while its
tasks.toml says `ready`; `plan status`'s old label function and words are gone.

## Notes

The tasks reading differs between `roko status` (passing verdicts only) and `roko plan status`/`roko diagnose`
(recorded outputs, unverified ones included); the JSON now gives both under one key, as the text already showed
both. That divergence is bug-d7afee.
