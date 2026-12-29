+++
id = "bug-a0f01e"
kind = "bug"
title = "Long-running operation handles never record completion"
status = "done"
triage = "verified"
severity = "p2"
goal = "visibility"
subsystem = ["roko-serve/operations"]
created = 2026-09-28
updated = 2026-12-29
last_verified = 2026-12-29
last_verified_rev = "1fa201da0"
source = "local-audit-2026-09-26"
discovered_from = "audit:local-defect-review-2026-09-26 (untracked design notes)"
anchors = ["crates/roko-serve/src/state.rs::RunStatus", "crates/roko-serve/src/operations.rs::spawn_operation", "crates/roko-serve/src/operations.rs::finish_operation", "crates/roko-serve/src/state.rs::AppState::shutdown"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn an_operation_running_at_shutdown_reads_ended_after_restart' crates/roko-serve/ && grep -rqw 'fn run_status_says_serve_stopped_an_operation' crates/roko-serve/src && cargo test -p roko-serve --lib -- an_operation_running_at_shutdown_reads_ended_after_restart run_status_says_serve_stopped_an_operation"

[closed]
at = 2026-12-29
at_ts = "2026-12-28T23:11:59Z"
commit = "8dde7bd2d"
executor = "claude-agent"
forced = false
evidence = "8dde7bd2d and 156bd804d: AppState::shutdown_within ends each operation still going as interrupted through finish_operation, so its kept row (failed with the shutdown as its error and interrupted true, which older binaries read as failed) answers after a restart, and run_status says interrupted with its reason. Red first: an_operation_running_at_shutdown_reads_ended_after_restart failed (Running after the shutdown, 404 after a restart) and passes, with run_status_says_serve_stopped_an_operation and an_interrupted_row_reads_as_failed_in_the_older_shape. The [[verify]] passes as written. rcargo test -p roko-serve lib 967, integration 202, doc 1; roko-cli serve_lifecycle 2; clippy clean."
+++

Nine handlers register an entry in `AppState.operations` (dream `routes/dream.rs:107`, research `:257`, PRDs `prds.rs:534/709/947`, templates `:207`, plans `:948/:1591`, inference batch `gateway.rs:728`), but only the inference batch ever sets `Completed` (`gateway.rs:708`).
A finished dream, research or plan-generation job reports `"Running"` until handle GC removes it, after which `GET /api/operations/{id}` is 404; the status is a Rust `Debug` string, and nothing survives a restart.
Fix: one registry wrapper that records Running -> Completed | Failed | Cancelled for every producer, returns a JSON status object and persists a bounded record.

**Partial fix landed 2026-09-29 (plan 04 T11):** The plan-generation producer (`routes/plans.rs`) now finalizes its handle with `Completed{result: {slug, task_count}}` or `Failed{error}`. `GET /api/operations/{id}` returns a JSON status object `{id, kind, status, result?, error?}` (no longer a Rust `Debug` string). The other producers — dream (`routes/dream.rs`), research (`routes/research.rs`), PRDs (`routes/prds.rs`), templates, and inference batch — are unchanged: they still report `"running"` until GC removes the handle.

Re-verified 2026-09-29 at d9e79e9d8. Beyond the plan-generation producer, plan 04b's plan_revise op (routes/plans.rs:2154) also records Completed/Failed (6c9b8dc7a). Still open: the producers at routes/dream.rs:107, routes/research.rs:257, routes/prds.rs:537, :712 and :950, routes/templates.rs:207 and the plan_chat op at routes/plans.rs:1151 insert OperationStatus::Running and never update it; there is still no shared registry wrapper, and operation records are not persisted, so nothing survives a restart.

## Notes

- 2026-10-01 (wk-serve2): PARTIAL, implemented on work/bug-1cb461; cargo verification deferred to the batch check.
  New `crates/roko-serve/src/operations.rs::spawn_operation` registers the handle under the operations lock (so the
  work cannot finish first), records `Completed { result }` or `Failed { error }` when the work returns (a panic
  records `Failed`), and only then publishes `OperationCompleted`. Dream, research, the three PRD producers
  (`prd_draft`, `prd_consolidate`, `prd_plan`), template deploy and `plan_chat` (`routes/plans.rs`, one hunk) now go
  through it. Tests: `spawn_operation_records_completed_failed_and_panicked_work` and
  `every_producer_records_terminal_status` (drives each producer route through `build_router` with a succeeding stub
  runtime and checks `GET /api/operations/{id}` says `completed`; dream is covered by the wrapper only, because the
  test would run real dream consolidation).
- Still open: (1) a persisted, bounded record of finished operations, so `GET /api/operations/{id}` survives handle GC
  (`gc_completed_handles` drops finished handles every 60 s) and restarts; (2) a `Cancelled` status, which nothing
  produces yet; (3) the inference batch (`routes/gateway.rs`) still registers its handle after spawning and records
  only `Completed`; `plan_generate` and `plan_revise` keep their own recording.
- 2026-10-02 (roko-7d): the workflow-audit migration (merge bfd36512f) removed the PRD pipeline, `roko do` and `roko develop`; `roko run` is the one entry point and plans come from a prompt. `routes/prds.rs` and its three producers (`prd_draft`, `prd_consolidate`, `prd_plan`) were deleted, so they drop out of this item.
- 2026-10-16 (roko-planner, work/bug-a0f01e): parts (1) and (3) done. (1) `operations::finish_operation` ends every
  operation, in its handle and in `.roko/state/operations.jsonl`, which keeps the newest 500 finished operations
  (id, kind, status with result or error, the last progress, finished_at). `GET /api/operations/{id}`, `/mcp`
  `run_status` and `GET /api/inference/batch/{id}` read it once handle GC (every 60 s) has dropped the handle or a
  restart has lost it. Every producer ends through it: `spawn_operation`, plan generation and plan revision. (3) The
  inference batch runs through `spawn_operation`, so its handle is registered before the batch can finish and a
  panic ends it failed. Tests: `a_finished_operation_survives_collection_and_a_restart`,
  `the_kept_record_holds_only_the_newest_operations`, `plan_generation_status_outlives_its_handle`,
  `run_status_answers_for_a_collected_operation`. Still open: (2) a `Cancelled` status, which nothing produces yet
  (left on purpose until something does). An operation still running when the server stops keeps no record.

Checked 2026-10-27: 2026-10-26: both [[verify]] commands likely pass today (the tests they name exist), so this item is close to eligible for done, but the title's problem ('handles never record completion') is not 100% gone: a cancelled operation or one in flight at shutdown still gets no terminal record. Frontmatter is stale -- last_verified/last_verified_rev (2026-10-01/ebdc0f5d5) predate the 2026-10-16 note already in the body. Suggest either closing this as done and filing a fresh p3 item for the Cancelled/shutdown-survival gap, or updating [[verify]] to also cover it, e.g. a test that stops the server mid-operation and asserts GET /api/operations/{id} still answers a terminal (not running) status after restart.

2026-12-22 sweep at 0fce7fe60: part (2) is fixed: a cancelled plan write ends as cancelled in its handle and the kept record (0ba44e29e, routes/plans/authoring.rs::end_cancelled_write). b12f0e94e (2026-12-17) replaced OperationStatus with RunStatus/RunState (crates/roko-serve/src/state.rs:370, :438); operations.jsonl keeps its row format. What remains: an operation still running when the server stops keeps no record (AppState::shutdown, state.rs:1856, writes none), so after a restart GET /api/operations/{id} answers 404 for it. Both [[verify]] tests already exist and pass on the fixed parts, so they do not check what remains; close this as done and file the shutdown case as its own p3, or add a verify for it.

2026-12-28 (round 3, work/r3-partials, 8dde7bd2d): the remaining part is fixed. AppState::shutdown_within ends each operation still going `interrupted` through finish_operation, so its kept row answers after a restart: a `failed` row with the shutdown as its error and `"interrupted": true`, which older binaries read as failed and this one as interrupted. GET /api/operations/{id} says `failed` with "roko serve stopped while this operation was going", and run_status says `interrupted` with `interrupted.reason` and `at`. The [[verify]] also runs run_status_says_serve_stopped_an_operation.
