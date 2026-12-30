+++
id = "gap-36f3fb"
kind = "gap"
title = "Interrupted in-flight task side effects are unrecorded"
status = "open"
triage = "verified"
severity = "p2"
goal = "core"
subsystem = ["roko-graph/checkpoint"]
created = 2026-09-25
updated = 2026-12-22
last_verified = 2026-12-22
last_verified_rev = "0fce7fe60"
source = "tmp/dogfood/2026-09-25-portal-programme-run.md#P3-3. In-flight work is orphaned"
discovered_from = "audit:tmp/dogfood/2026-09-25-portal-programme-run.md#P3-3. In-flight work is orphaned"
anchors = ["crates/roko-graph/src/replay.rs::ActivityRecorder::record", "crates/roko-graph/src/engine.rs::reconcile_running_status", "crates/roko-cli/src/graph_checkpoint.rs::WORKSPACE_ATTEMPT_EXTENSION", "crates/roko-cli/src/graph_checkpoint/prepared.rs", "crates/roko-cli/src/graph_checkpoint/abandoned.rs", "crates/roko-cli/src/graph_execution/workspaces.rs::reconcile", "crates/roko-cli/src/graph_execution/plan_runner.rs::terminate_in_flight_agents"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn interrupted_attempt_is_recorded_and_reconciled_on_resume' crates/roko-cli/src && grep -rq 'WORKSPACE_ATTEMPT_EXTENSION' crates/roko-cli/src/graph_execution/ crates/roko-cli/src/graph_task_dispatch/ && cargo test -p roko-cli --lib interrupted_attempt_is_recorded_and_reconciled_on_resume"
+++
A task that wrote files but had not reached the Ok arm leaves on-disk changes with no activity record, so workspace and checkpoint diverge on interrupt.

Imported without verification from:
- `tmp/dogfood/2026-09-25-portal-programme-run.md#P3-3. In-flight work is orphaned`

How to verify: Interrupt mid-task and compare git diff with checkpoint.

Check on 2026-09-28 was inconclusive: No per-task 'attempt started' activity record was found in graph_execution or graph_checkpoint.rs. The checkpoint's Running status is plan-level (graph_checkpoint.rs:72, :981), and the interrupt path only cancels or kills in-flight agents (graph_execution/plan_runner.rs:259, :354-366) without recording their workspace changes. However, the checkpoint has a workspace/attempt extension (WORKSPACE_ATTEMPT_EXTENSION roko.workspace.attempt@1, graph_checkpoint.rs:59, lease_id test :2218), and graph_checkpoint.rs has 830 uncommitted added lines. To decide: check whether that extension is written when an attempt starts (before the Ok arm) and whether resume reconciles the retained worktree or in-place diff, or run the item's interrupt-and-compare check.

Checked statically on 2026-09-29 at d9e79e9d8: still true. Activity records are written only when a node completes (roko-graph replay.rs ActivityRecorder::record, called from engine.rs:764, :1216, :1977, :2453). WORKSPACE_ATTEMPT_EXTENSION (graph_checkpoint.rs:59) is used only in tests, so no attempt or lease record is written when an attempt starts. The workspace lease reconcile (graph_execution/workspaces.rs:113) is never called, and on restore engine.rs:1479 resets a Running node to Pending through reconcile_running_status without inspecting the retained worktree or the in-place diff. The interrupt path (plan_runner.rs:355-367, :2100-2111) only signals or kills agent processes. A fix should write the attempt extension (lease path, attempt id, base commit) when an attempt starts and reconcile it on resume.

## Notes

- 2026-10-01 (wk-tamper): PARTIAL on work/gap-7147bb; cargo verification deferred to the batch check. The premise
  still holds at ebdc0f5d5. First step: the dispatcher already writes an S01 `attempt_open` line before prompt
  assembly (`graph_task_dispatch/attempt.rs`), so a resume now reads the run's `.roko/runs/<run_id>/attempts.jsonl`
  and records, under a new checkpoint extension `roko.attempt.interrupted@1` (`graph_checkpoint.rs`
  `INTERRUPTED_ATTEMPT_EXTENSION`, `record_interrupted_attempts`, called from `resume_checkpoint`), each task whose
  latest attempt never settled or was cancelled and whose node recorded no output, and warns that its checkout may
  hold unrecorded changes. Test: `resume_records_the_attempts_a_stop_cut_off`.
  Still open: (1) record the attempt's workspace when it starts (lease path, base commit) under
  `WORKSPACE_ATTEMPT_EXTENSION`, which stays reserved for that; the place is the dispatcher's attempt open in
  `graph_task_dispatch/attempt.rs`, outside the checkpoint code. (2) Reconcile on resume: reset the checkout to the
  attempt's base, or keep its partial work for the re-run. That choice needs Will. The `[[verify]]` (the grep in
  `graph_execution/` and `interrupted_attempt_is_recorded_and_reconciled_on_resume`) belongs to that full fix.

2026-10-15 decision (Will delegated it to the coordinator's recommendation, tmp/status-quo/2026-10-15/DECISIONS-2026-10-15.md, decision 9; he can veto it): Reset to base, but save the partial work first. Before resetting, write the checkout's tracked diff and untracked files as a patch under the run (.roko/runs/<run>/interrupted/<task>.patch), record the patch path in the interrupted-attempt checkpoint extension, warn with that path, then reset the checkout to the attempt's recorded base so the re-run starts clean. Never discard without the patch. The item's verify stays; its test also checks that the patch exists and the checkout is at base. Why: On restore the engine maps a persisted Running node to Pending (crates/roko-graph/src/engine.rs:48), and activity records are written only when a node completes, so the checkpoint knows nothing about an interrupted attempt's edits. Keeping them would put half-written, unverified changes from a killed attempt into the re-run's diff. They would then be accepted, and credited to the re-run's model in attempts, routing and audits, under a verdict that never checked them. Resetting restores agreement between workspace and checkpoint, and the patch means nothing is lost. The work so far (resume_records_the_attempts_a_stop_cut_off, INTERRUPTED_ATTEMPT_EXTENSION) already finds these attempts; this decides what reconciliation does. If vetoed: With 'keep the partial work', the re-run starts on the killed attempt's edits, and the resume warning tells the agent and operator that the checkout holds unrecorded changes. No patch or reset happens.

- 2026-10-26 (roko-recovery, round v7; 4d22b94e8): reproduced live and at zero cost. The 2026-10-15 decision is
  still not implemented.
  - **Live.** Undertow phase 4.1's run 6059db44 died in the 2026-10-26 reboot during T1#1's gate check.
    - Its serve resume (92b8071f) logged "resume: the task's last attempt stopped before it settled; anything it wrote
      is still in the task's checkout, and the task runs again on top of it", and "re-attached the attempt checkout
      an earlier process of the run kept".
    - T1#2 then ran on T1#1's uncommitted `Look.cpp`/`Status.cpp` edits and passed.
    - See `tmp/hermes-roko-v7/findings/hermes-pilot.md`, 11:09–11:25.
  - **Kill matrix.** The zero-cost matrix (`tmp/hermes-roko-v7/roko-recovery/`, kill points c, d, d' and d''; CLI and
    serve paths alike) shows the same: every resume re-attaches the dead attempt's tree, untracked edits included.
    - In the matrix's first version, the resumed try's blind `write_file` was refused (`RequireToolBeforeEdit`)
      because the dead try's file was there. The try then passed on the dead try's content, which is the risk the
      decision names.
  - **Starting over.** A run that starts over (`--fresh`, `--force-resume`, serve's resume that can't continue) sets
    the tree aside as `attempt-<id>-<run8>` and keeps it for good (bug-f6d1a3).
  - When a kill in flight makes the run unresumable at all, that's bug-b7f6a8 (p1).

Checked 2026-10-27: 2026-10-26: unchanged since the item's 2026-10-01/10-15 notes - recording exists and is committed, reconciliation (patch + reset to base) does not exist yet.

2026-12-22 sweep: unchanged in substance at 0fce7fe60. 1c6d50f1e split graph_checkpoint.rs into child modules: the extension constants stay in graph_checkpoint.rs (WORKSPACE_ATTEMPT_EXTENSION :135, INTERRUPTED_ATTEMPT_EXTENSION :171), the interrupted-attempt recording is in graph_checkpoint/prepared.rs and the abandoned-attempt settlement in graph_checkpoint/abandoned.rs. Patch-then-reset on resume still does not exist, and the workspace provider's reconcile has no production caller.
