+++
id = "find-3d5bb1"
kind = "finding"
title = "No test killed a real plan run with SIGKILL in a check or in delivery and resumed it: the round v7 kill matrix lived in tmp/"
status = "done"
triage = "verified"
severity = "p2"
goal = "tooling"
size = "L"
subsystem = ["roko-cli/graph_execution"]
created = 2026-12-31
updated = 2026-12-31
last_verified = 2026-12-31
last_verified_rev = "21d84218d"
source = "audit test-quality TQ-10 (refactor round 4, 2026-12-30), part 2"
discovered_from = "audit:tmp/refactor-2026-12-09/r4/audit/test-quality.md#TQ-10"
anchors = ["crates/roko-cli/tests/kill_matrix.rs::kill_and_resume", "crates/roko-cli/src/graph_checkpoint/resume.rs::prepare_graph_checkpoint_for_run"]
links = { depends_on = [], blocks = [], related = ["gap-d0c5d9", "bug-055951", "bug-02e0d3", "bug-f6d1a3", "bug-b7f6a8"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test -f crates/roko-cli/tests/kill_matrix.rs && grep -qw 'fn a_run_killed_in_delivery_after_the_branch_update_resumes' crates/roko-cli/tests/kill_matrix.rs && cargo test -p roko-cli --test kill_matrix -- --ignored a_run_killed_in"

[closed]
at = 2026-12-31
at_ts = "2026-12-31T00:02:38Z"
commit = "c7460d93f"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "crates/roko-cli/tests/kill_matrix.rs: roko run plans/kills over the scripted fake Claude CLI, the whole process tree frozen and SIGKILLed (power_cut) in T2 agent mid-turn, in T1 check, and after the batch update-ref held by a reference-transaction hook, each on a file mark, then --resume-plan. Each case checks the run ends as an uninterrupted one (one batch with exactly one.txt and two.txt, one commit per task, operator checkout unchanged) and nothing done twice (agent calls, checks, plan check, attempts opened, settled, billed); the attempt and delivery cases check cost rows against the checkpoint committed spend. cargo test -p roko-cli --test kill_matrix -- --ignored a_run_killed_in: 3 passed, six runs in a row under load. The check case found bug-055951 (filed; red test a_call_finished_before_a_kill_in_its_check_is_billed); dec-997222 asks about CI; gap-d0c5d9 noted."
+++

## Problem

No repo test killed a real plan run with SIGKILL in a check or in delivery and resumed it. Canary C3
(`plan_branch_integration.rs`) kills roko alone, its children left running, during a task's call;
`a_resumed_delivery_continues_the_dead_runs_batch` (plan_runner.rs) drops a run's future in process at the delivery
points, which leaves spawned tasks and unflushed state alive. The round v7 kill matrix that exercised the rest
(`tmp/hermes-roko-v7/roko-recovery/`, gap-d0c5d9) lives in `tmp/`, so nothing in the repo or CI runs it.

## Why it matters

TQ-10 (round 4 test-quality audit): a crash is the normal way a long run dies, and a resume that loses work, does
work twice or loses spend is one change away at each kill point.

## Where

`crates/roko-cli/tests/kill_matrix.rs`: a two-task plan (T2 after T1, each with a counted check, and a counted plan
check) run by `roko run plans/kills` over the scripted fake Claude CLI, in per-task worktrees with batch delivery.

## Current state

Three kill points of the v7 matrix, each a power cut of the run's whole process tree (frozen, then killed, so no
child sees another die), triggered by a file the agent, the check or a `reference-transaction` hook writes, never a
sleep, then `roko run plans/kills --resume-plan`:

- in an attempt (T2's agent holds mid-turn after T1 passed): T2 runs again, T1 does not;
- in a check (T1's check holds): the cut-short attempt settles `abandoned` and T1 runs again, agent and check;
- in delivery after the branch update (the batch moved to the checked merge; the hook holds roko before it records
  the move): nothing merges or checks again.

Each asserts the run ends as an uninterrupted one does (plan succeeded, one batch branch holding exactly the two
files, one commit per task on the plan branch, the operator's checkout unchanged) and that nothing is done twice
(agent calls and checks per task, the plan check once, no attempt opened or billed twice, every attempt settled
once, the dead run's cost rows kept). At the attempt and delivery points the cost rows also bill what the plan's
ledger holds. At the check point they do not: bug-055951 (filed), shown by
`a_call_finished_before_a_kill_in_its_check_is_billed`, red until it is fixed.

## Plan

Done as above; the tests are `#[ignore = "slow: kill matrix"]`. A scheduled CI run is a separate decision
(the decision item filed with this one).

## Done when

`cargo test -p roko-cli --test kill_matrix -- --ignored a_run_killed_in` runs the three resume cases and they pass.

## Notes

- Not covered here (gap-d0c5d9 keeps them): the serve path (MCP or REST resume), the other v7 points (model
  stream, tool call, between tries or tasks, after merge or commit), other ways back (`roko resume`, a plain re-run,
  `--fresh`), and roko killed alone (bug-02e0d3).
- The three resume cases passed six runs in a row with other workers' cargo builds going.
