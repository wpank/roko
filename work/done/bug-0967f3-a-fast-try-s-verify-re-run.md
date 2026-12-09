+++
id = "bug-0967f3"
kind = "bug"
title = "A FAST try's verify re-run on its best checked tree drops the dev-fast rewrite: the re-run is a second, drifted copy of the step loop"
status = "done"
triage = "verified"
severity = "p2"
size = "M"
subsystem = ["roko-cli/graph_task_dispatch"]
created = 2026-12-09
updated = 2026-12-09
last_verified = 2026-12-09
last_verified_rev = "53c31e267"
source = "tmp/refactor-2026-12-09/audit/cli-task.md#TASK-06"
anchors = ["crates/roko-cli/src/graph_task_dispatch/verification.rs::run_verify_steps", "crates/roko-cli/src/graph_task_dispatch/fast.rs::verify_command"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rq 'ShellGate::verify_step(&step.command' crates/roko-cli/src/graph_task_dispatch/ && grep -rqw 'fn a_fast_try_rerun_on_its_best_checked_tree_builds_in_the_fast_profile' crates/roko-cli/src/ && cargo test -p roko-cli --lib a_fast_try_rerun_on_its_best_checked_tree_builds_in_the_fast_profile"

[closed]
at = 2026-12-09
at_ts = "2026-12-09T21:32:07Z"
commit = "53c31e267"
by = "commit trailer"
executor = "claude-agent"
forced = false
evidence = "53c31e267: run_steps is the one verify step loop for the first run and both re-runs (auto-fix, best checked tree), building every gate from verify_command; StepsRun replaces StepsRerun. Red first: a_fast_try_rerun_on_its_best_checked_tree_builds_in_the_fast_profile passed the FAST try on the old loop and fails it on the new one (exit 101 on the undefined dev-fast profile). rcargo test -p roko-cli --lib graph_task_dispatch 512 passed; clippy clean"
+++

## Problem

A task's verify steps ran in two loops in `graph_task_dispatch/verification.rs`: the first run inside
`run_verify_steps`, and `rerun_verify_steps`, a drifted copy used after an applied `cargo fix` and after the best checked
tree is put back (gap-56f761). The first run builds each step's gate from `self.verify_command(&step.command)`, the FAST
lane's rewrite of a simple cargo command into the `dev-fast` profile; the re-run built it from `step.command`. The
best-tree re-run is not gated on FAST (`restore_checked_best` runs in any run), so in a FAST run whose try ended behind
its best checked tree the re-run built in the default profile: from cold, past FAST's 90 s bound, and judged by a
different command than the first run. Red test: a FAST try whose `dev-fast` build fails but whose default build passes
was passed by the re-run (`roko.gate.verdict = passed`). Both loops also handed back the same seven accumulators, which
the caller copied field by field twice.

## Why it matters

FAST runs must be judged by the command they build with, within their bound; and every per-step change had to be made
in two loops, which is how the re-run lost the rewrite. Audit finding TASK-06
(tmp/refactor-2026-12-09/audit/cli-task.md).

## Where

`crates/roko-cli/src/graph_task_dispatch/verification.rs`: `run_verify_steps`, the new `run_steps` and `rerun_steps`
(in place of `rerun_verify_steps`), `StepsRun` (in place of `StepsRerun`), `StepRun`, `StepRunCtx`. Test:
`best_try.rs::a_fast_try_rerun_on_its_best_checked_tree_builds_in_the_fast_profile`.

## Current state

Fixed on branch work/refactor-task: one loop, `run_steps`, runs the first run and both re-runs and always builds the
gate from `verify_command`. The first run's extras (self-checked skip, gap-6df2bf; sibling settle, gap-1920ba; promise
tracker, P4-03; coding oracle; regression continue, gap-fefdf5) apply in `StepRun::First` only, as before; a re-run
holds its own verifying lease and replaces the first run's results and step verdicts, as before.

## Plan

Done.

## Done when

The verify passes: the FAST re-run test passes and no gate in graph_task_dispatch is built from the raw command.

## Notes

The rest of `run_verify_steps` (kind rungs, auto-fix, best tree, judge, depth checks, learning, the failure tail) is
TASK-07's split; not done here.
