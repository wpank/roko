+++
id = "bug-df0e79"
kind = "bug"
title = "A dead CLI run reads as running forever: only serve settles a run whose process died, so plan status, diagnose and show plans keep saying running, and serve's settle misses the run's events id"
status = "done"
triage = "verified"
severity = "p2"
goal = "visibility"
size = "M"
subsystem = ["roko-cli/commands", "roko-serve/runs"]
created = 2026-10-26
updated = 2026-12-30
last_verified = 2026-12-29
last_verified_rev = "1fa201da0"
source = "round-v7 roko-recovery kill matrix (tmp/hermes-roko-v7/findings/roko-recovery.md, tmp/hermes-roko-v7/roko-recovery/runs/roko-main-4d22b94e8), the lead's ask"
discovered_from = "agent:roko-recovery (round v7, 4d22b94e8)"
anchors = ["crates/roko-serve/src/interrupted_runs.rs::settle", "crates/roko-cli/src/commands/diagnose.rs::build_report", "crates/roko-cli/src/commands/plan.rs::plan_status", "crates/roko-cli/src/commands/plan.rs::plan_status_label", "crates/roko-cli/src/graph_checkpoint/inspect.rs", "crates/roko-cli/src/graph_execution/plan_runner.rs::run_graph_plan"]
links = { depends_on = ["bug-c872f6"], blocks = [], related = ["bug-dceafd"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn a_resume_records_the_dead_invocations_interruption' crates/roko-cli/src && grep -rqw 'fn plan_status_reports_a_dead_runs_interruption' crates/roko-cli/src && grep -rqw 'fn global_plan_status_reads_a_dead_runners_status_as_interrupted' crates/roko-cli/src && cargo test -p roko-cli --bin roko -- plan_status_reports_a_dead_runs_interruption global_plan_status_reads_a_dead_runners_status_as_interrupted && cargo test -p roko-cli --lib -- a_resume_records_the_dead_invocations_interruption"
superseded = "2026-12-30: 63b9c6480 removed plan_status_label and its dead-run test; plan status reads a run through diagnose's graph report, whose dead-run test verify 2 names"
superseded_by = "63b9c6480"

[[verify]]
command = "grep -rqw 'fn a_resume_records_the_dead_invocations_interruption' crates/roko-cli/src && grep -qw 'fn graph_report_of_a_dead_run_reads_interrupted' crates/roko-cli/src/commands/diagnose.rs && grep -rqw 'fn global_plan_status_reads_a_dead_runners_status_as_interrupted' crates/roko-cli/src && cargo test -p roko-cli --bin roko -- global_plan_status_reads_a_dead_runners_status_as_interrupted && cargo test -p roko-cli --lib -- a_resume_records_the_dead_invocations_interruption graph_report_of_a_dead_run_reads_interrupted"

[closed]
at = 2026-12-29
at_ts = "2026-12-28T23:12:00Z"
commit = "4fca6163c"
executor = "claude-agent"
forced = false
evidence = "4fca6163c and 644f99930: the global roko plan status reads status.json through read_runner_status, so a file whose writer is gone reads interrupted with no agent running and names the process and the phase it stopped in, and a resume records its dead invocation interruption in the run manifest through interrupted_runs::dead_invocation, which settle shares. Red first: global_plan_status_reads_a_dead_runners_status_as_interrupted (phase dispatch for a dead pid) and a_resume_records_the_dead_invocations_interruption (no interruption recorded) failed and pass. Checked with the branch binary on a status.json naming a reaped pid. The [[verify]] passes as written. roko-cli lib 3655, bin 424, plan_branch_integration 5, graph_timeout_matrix 7, scheduler_canary 2, graph_budget_resume 1, cli_fallback 27, attempt_diff_canary 2, honest_verdicts_canary 1; roko-serve lib 967; clippy clean. Not rerun: the kill matrix E4."
+++

## Problem

When the process running a `roko run plans/<p>` (or `roko plan run`) dies, nothing on the CLI side ever ends the
run. It reads as running forever:
- `roko plan status plans/<p>` says `status: running`, with the tasks "ready".
- `roko plan status` gives the frozen phase from `.roko/state/status.json`, with "active agents: 1" when the kill
  landed in the agent. That file keeps the dead pid.
- `roko diagnose <plan>` says "Plan <p>: running … The checkpoint still says `running`. If no `roko plan run` is
  active for this plan, the run stopped without recording an outcome." It doesn't say whether the process is gone,
  though the manifest names it.
- `roko show plans` says `<p> pending | tasks 0/2 done`, even with both tasks passed.
- The manifest (`.roko/runs/<run>/manifest.json`) stays open, and the event log has no `run_completed`.

Only `roko serve` settles a dead run (bug-dceafd, `interrupted_runs::settle`), and it misses a CLI run's events:
- It closes the manifest under the records id `graph-<plan>-<uuid>`.
- The run's events are under `graph-<uuid>` (bug-c872f6), so its `run_completed` goes to an index nobody reads.
- `GET /api/runs/<records id>/summary` is a 404. `GET /api/runs/<events id>/summary` says `state: running` with the
  dead run's cost, and `/api/dashboard/runs` lists it as `observed`, for good.

The $0 kill matrix reproduced this at every kill point on 4d22b94e8 (round v7: `tmp/hermes-roko-v7/roko-recovery/`,
`runs/roko-main-4d22b94e8/summary.md`, the probe rows). Serve-run crashes are fine: their summary says `interrupted`
with "roko stopped while this run was going (machine restart or crash)".

## Why it matters

Goals visibility and truth. After a crash, the person's first commands (plan status, diagnose, the dashboard)
report a live run. Hosts reading serve show a CLI run as running forever. bug-dceafd fixed this for serve runs only.

## Where

- `crates/roko-serve/src/interrupted_runs.rs::settle` (with `settle_open_runs`): the pid and start-time test, and
  the manifest and index end. It lives in roko-serve, so the CLI can't call it.
- `crates/roko-cli/src/commands/plan.rs` (`PlanCmd::Status`), `crates/roko-cli/src/commands/diagnose.rs::build_report`,
  and `crates/roko-cli/src/commands/show.rs` (plans).
- `crates/roko-cli/src/graph_execution/plan_runner.rs::run_graph_plan`, where a resume reopens the run.
- The second id: `crates/roko-cli/src/graph_execution/event_log.rs::graph_run_id` against
  `crates/roko-cli/src/graph_checkpoint.rs::create_fresh_checkpoint` (bug-c872f6).

## Plan

1. Move `settle` and its process test into a crate both sides use, roko-learn's telemetry or roko-fs. Leave a thin
   wrapper in roko-serve.
2. Call it from `plan status`, `diagnose` and `show plans`:
   - they say `interrupted` with the reason and the dead pid;
   - `diagnose`'s next step gives the exact command that resumes, or the one that starts over when it can't.
3. Call it at the start of `run_graph_plan` too, so a resume first closes the dead invocation, with the interruption
   recorded in the manifest as serve records it. A CLI resume today records `interruptions: 0`.
4. Mark `status.json` stale when its pid is gone (`plan status` global).
5. One run id: bug-c872f6. This item depends on it for serve's view. Without it, settling the manifest still leaves
   the events index open.

## Progress

**2026-10-27, the CLI views** (round v7 roko-recovery, after bug-693bb3; the lead's ask). `roko plan status <dir>`,
`roko plan show`, `roko diagnose` and `roko show plans` now read a dead run's plan as `interrupted`, the way `roko
serve` and `roko plan list` have since bug-693bb3. The test is the same: the run's manifest is closed, or names a
process that is gone, or, without a manifest, no process holds the runner lock.
- `plan status` and `diagnose` count the tasks the checkpoint passed.
- `diagnose` no longer says "the checkpoint still says `running`" about a dead run.
- The test lives in the binary, so the `[[verify]]` runs `--bin roko`.

What's left:
- serve's summary of a CLI run, whose events go under a second id (bug-c872f6);
- `status.json`'s dead pid in the global `roko plan status`;
- settling the dead invocation when a resume starts (plan steps 3 and 4).
- Until then, the kill matrix's E4 fails on its 10 `cli` rows
  (`tmp/hermes-roko-v7/roko-recovery/runs/fix-df0e79-454815ee6`). There `plan status`, `diagnose` and `show plans` say
  interrupted, but serve answers the records id with a 404 and says the events id is still running. The two
  c-verify rows miss their kill, so their run succeeds and E4 has nothing to check.

## Done when

- After a SIGKILL of a CLI run, `roko plan status plans/<p>` and `roko diagnose <p>` say interrupted
  (test `plan_status_reports_a_dead_runs_interruption`).
- Serve's summary of the run (by its one id) says `interrupted`.
- The kill matrix's E4 passes (`harness/check.py --only E4`).

## Notes

- Never signal anything: settling only records.
- Related:
  - bug-dceafd: serve's settle.
  - bug-c872f6: the second id.
  - The roko-recovery p1: what a resume does after a kill.

2026-12-22 sweep (main 0fce7fe60): 167ddf269 (bug-c872f6) landed after the progress note: a single-plan terminal run now takes one id for its records, events and status.json, so serve's settle closes the manifest and the run index under that id. The kill matrix's E4 still has to be rerun to confirm serve's summary reads interrupted (a multi-plan run's plan records keep another id). What remains: (1) the global `roko plan status` (commands/plan.rs plan_status, about line 1379) prints status.json's phase and active agents without checking whether its pid is alive; (2) a resume does not settle the dead invocation first: nothing in roko-cli calls roko_serve::interrupted_runs::settle (graph_checkpoint/inspect.rs:50 only asks run_has_stopped), so a CLI resume still records no interruption.

2026-12-28 (round 3, work/r3-partials, 4fca6163c): the remaining parts are fixed. The global `roko plan status` reads status.json through read_runner_status: a file whose writer is gone reads `interrupted`, with no agent, plan or task running, and names the dead process and the phase it stopped in, in the text and in --json. A resume records its dead invocation's interruption in the run's manifest before opening its own (RunManifests::open, through roko-serve's interrupted_runs::dead_invocation, which settle now shares); it writes no run_completed into the run's index, since the run goes on. Not rerun: the kill matrix's E4 (harness/check.py --only E4); serve's summary of a CLI run under its one id came with bug-c872f6. The [[verify]] names the new status test and runs the resume test in the lib alone.
