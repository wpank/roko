+++
id = "bug-f1c67a"
kind = "bug"
title = "Serve routes read files on tokio workers: confirm_pending reads every review hold of every plan on each Hermes poll, and recall, the plan, effects and status routes block the same way"
status = "done"
triage = "verified"
severity = "p2"
goal = "visibility"
size = "M"
subsystem = ["roko-serve/routes"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "9ad8635e2"
source = "audit async-concurrency ASYNC-08 (refactor round 3, 2026-12-22)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/async-concurrency.md#ASYNC-08"
anchors = ["crates/roko-serve/src/routes/blocking.rs::blocking_io", "crates/roko-serve/src/routes/mcp.rs::pending_confirmations", "crates/roko-serve/src/routes/neuro.rs::query_knowledge", "crates/roko-cli/src/serve_runtime.rs::on_blocking_pool"]
links = { depends_on = [], blocks = [], related = ["gap-6199dd"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn confirm_pending_reads_the_holds_off_the_runtime_thread' crates/roko-serve/src && cargo test -p roko-serve --lib confirm_pending_reads_the_holds_off_the_runtime_thread"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T14:00:50Z"
commit = "9ad8635e2"
forced = false
evidence = "9ad8635e2: blocking_io moved from runs.rs to crates/roko-serve/src/routes/blocking.rs for every route module, and the hot paths use it: MCP confirm_pending and confirm_answer (pending_confirmations wraps the review-hold scan), recall and the knowledge routes (neuro.rs query_knowledge, neuro_query), run_status and GET /api/operations/{id} (operations.rs finished_operation is async on the blocking pool), GET /api/status, /api/dashboard, /api/retention, the plan task diff and review reads (merge.rs graph_review_hold, graph_task_commit) and the plan_generate spec read (authoring.rs plan_request). roko-cli runtime reads behind GET /api/plans, plan summary, tasks, source, checkpoint and effects_pending run on the blocking pool (serve_runtime.rs on_blocking_pool). Replies unchanged. Left, off the hot paths: gap-6199dd. Red first on 552af8dad with only the test added: mcp::tests::confirm_pending_reads_the_holds_off_the_runtime_thread (a hold that is a FIFO answered a second later, a 20 ms sleep timed on the same current-thread runtime) failed with: the runtime stalled 1.008514542s while the call read the holds. Green: it passes, with confirm_pending_reports_the_rungs_deadline, run_status_answers_for_a_collected_operation and the plan, status and knowledge route tests. rcargo test -p roko-serve: lib 951 passed, 196 integration passed; -p roko-cli --lib state_hub tui graph_execution::event_log serve_runtime: 765 passed, 1 ignored; clippy -p roko-runtime -p roko-serve -p roko-cli --no-deps -D warnings clean; nightly fmt."
+++

## Problem

Serve's route modules read files with `std::fs` on tokio workers; only `routes/runs.rs` used its private
`blocking_io` helper. The worst case is a Hermes contract tool: `confirm_pending` (and `confirm_answer`) walked
`.roko/state/review-holds/*/` and read and parsed every hold of every plan on each poll, on the worker serving the
call. `recall` read the whole knowledge store on the worker; `run_status` read `operations.jsonl` there for a
collected operation; the CLI runtime's plan reads (`list_plans`, `load_plan_summary`, `load_plan_tasks`,
`checkpoint_run`, `plan_source`) and `list_effects` are `async fn`s with synchronous bodies, so `GET /api/plans`,
the plan detail and tasks routes and `effects_pending` walked `plans/` and parsed files on the worker; `/api/status`,
`/api/dashboard`, `/api/retention` and the plan task diff route did the same.

Red on 552af8dad: `mcp::tests::confirm_pending_reads_the_holds_off_the_runtime_thread` makes a hold a FIFO, which
blocks its read until a writer thread answers a second later, and times a 20 ms sleep on the same current-thread
runtime: "the runtime stalled 1.008514542s while the call read the holds".

## Why it matters

Each poll costs a directory walk and a parse of every hold on a worker; with several hosts polling, workers stall
and every other request queues. Audit ASYNC-08 (p2) of the round-3 async audit.

## Where

- `crates/roko-serve/src/routes/blocking.rs::blocking_io`: the helper, moved out of `runs.rs` for every route module.
- `crates/roko-serve/src/routes/mcp.rs::pending_confirmations`: `confirm_pending` and `confirm_answer`.
- `crates/roko-serve/src/routes/neuro.rs::query_knowledge` (`recall`, `GET /api/knowledge`) and `neuro_query`.
- `crates/roko-serve/src/operations.rs::finished_operation` (`run_status`, `GET /api/operations/{id}`, plan write
  cancel), now async.
- `crates/roko-serve/src/routes/status/dashboard.rs` (`/api/status`, `/api/dashboard`), `status/health.rs`
  (`/api/retention`), `routes/plans/merge.rs` (`graph_review_hold`, `graph_task_commit`), `plans/authoring.rs`
  (`plan_request`, the spec read of `plan_generate` and `POST /api/plans/generate`).
- `crates/roko-cli/src/serve_runtime.rs::on_blocking_pool`: the runtime's plan, checkpoint and effects reads.

## Current state

Fixed on `work/r3-event-hub` for the paths above. Left, as follow-up gap-6199dd: the route modules
that are not on a Hermes or portal hot path (`meta.rs`'s `persist_store`, `showcase/bundles.rs`'s `Catalog::load`,
`registries.rs`, `agents.rs`, `team.rs`, `jobs.rs`, `showcase/views.rs`, `safety.rs`, `deployments.rs`), and the
runtime's user-initiated plan writes (`validate_plan_source`, `save_plan_source`, `estimate_plan`, `revise_plan`)
and `decide_effect`'s config load, one person's action at a time behind a mutex.

## Plan

Done as above; the rule is written in `crates/roko-serve/README.md` ("Architecture notes") and
`routes/blocking.rs`'s module doc.

## Done when

`confirm_pending_reads_the_holds_off_the_runtime_thread` passes, and the MCP, plan, status and knowledge route tests
pass unchanged.

## Notes

No MCP tool's reply changes (Hermes contract): the same holds, entries and summaries, read on the blocking pool.
