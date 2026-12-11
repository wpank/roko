+++
id = "find-b1c7a7"
kind = "finding"
title = "The ladder climbs a task after two harness failures of one kind on a rung, though a harness failure says nothing about the rung's model"
status = "open"
triage = "unverified"
severity = "p3"
size = "S"
subsystem = ["roko-cli/graph_task_dispatch"]
created = 2026-12-11
updated = 2026-12-11
source = "refactor round 2026-12-09, RH2 policy, while doing find-b8bbec"
discovered_from = "find-b8bbec"
anchors = ["crates/roko-cli/src/graph_task_dispatch/ladder.rs::infra_failure_class"]
links = { depends_on = [], blocks = [], related = ["find-b8bbec", "bug-9b65dc"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn harness_failures_never_climb_the_ladder' crates/roko-cli/src/graph_task_dispatch && cargo test -p roko-cli --lib harness_failures_never_climb_the_ladder"
+++

## Problem

The ladder counts a run of infra failures on a rung for every try that was not the agent's failure
(`verdict.blame != Blame::Agent` in `crates/roko-cli/src/graph_task_dispatch/ladder.rs::note_ladder_outcome`), and
that includes the harness's own failures (`Blame::Harness`: a prompt that failed to assemble, a cost ledger that
could not record a call, a budget stop, a cancellation). Two such failures of one class in a row on a rung climb the
task (`INFRA_FAILURES_PER_RUNG`), though they say nothing about the rung's model: the next rung fails the same way.

## Why it matters

bug-9b65dc's rule is that the same infra failure twice on a rung "says the rung's model cannot run the task here"; a
harness failure says the opposite. A climb it causes spends a stronger model on a try the harness will fail again.

## Where

`crates/roko-cli/src/graph_task_dispatch/ladder.rs` (`note_ladder_outcome`, `note_infra_failure`,
`infra_failure_class`).

## Current state

Open. Since find-b8bbec, `infra_failure_class` counts a try that no provider call failed by its outcome alone
(`harness_error`, `budget_exhausted`, `cancelled`), as it counted them before by outcome and text kind.

## Plan

Have `infra_failure_class` return `None` (end the run) for a try whose settled attempt has no call class
(`SettledAttempt::call_failure` is `None`), and test that two harness failures in a row on a rung do not climb.

## Done when

Two harness-blamed failures in a row on a rung leave the task's ladder step unchanged (a ladder test).

## Notes

Behaviour change to the ladder: needs the lead's approval.
