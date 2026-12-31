+++
id = "dec-997222"
kind = "decision"
title = "Run the kill matrix in CI: a scheduled job, the PR test job, or by hand"
status = "open"
triage = "unverified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["ci"]
created = 2026-12-31
updated = 2026-12-31
source = "TQ-10 part 2 (refactor round 4, 2026-12-30): the kill matrix is ignored as slow"
discovered_from = "audit:tmp/refactor-2026-12-09/r4/audit/test-quality.md#TQ-10"
anchors = ["crates/roko-cli/tests/kill_matrix.rs", ".github/workflows"]
links = { depends_on = [], blocks = [], related = ["find-3d5bb1", "gap-d0c5d9", "bug-055951"], supersedes = [], duplicate_of = "" }
+++

## Problem

The kill matrix (`crates/roko-cli/tests/kill_matrix.rs`, find-3d5bb1) is `#[ignore = "slow: kill matrix"]`, so no
CI job runs it: a change that breaks resume after a crash passes CI and is found only by whoever runs
`cargo test -p roko-cli --test kill_matrix -- --ignored` by hand.

## Why it matters

Crash recovery regressed before (bug-b7f6a8, found by the round v7 matrix outside the repo). The matrix is $0 (a
scripted fake Claude CLI) and needs no secrets.

## Where

`.github/workflows/` (a new scheduled job); the test target above.

## Current state

Locally the three resume cases take about 10 to 30 seconds once the debug `roko` binary is built (the build is the
cost). They wait on files, not sleeps. `a_call_finished_before_a_kill_in_its_check_is_billed` is red until
bug-055951 is fixed, so a job should filter on `a_run_killed_in` until then.

## Plan

Options for Will:
1. A weekly (or nightly) scheduled job on ubuntu that builds roko-cli's tests and runs
   `cargo test -p roko-cli --test kill_matrix -- --ignored a_run_killed_in`; on failure it opens an issue or
   fails the scheduled run.
2. Run it in the existing PR test job (un-ignore it): adds the build of the `roko` binary, which that job already
   does for other integration tests, plus well under a minute.
3. Leave it manual, listed in CONTRIBUTING's pre-merge checks for changes under `graph_checkpoint/`,
   `graph_execution/` and `graph_task_dispatch/`.

The kill relies on `ps` and SIGSTOP/SIGKILL, which ubuntu runners have; it has been run on macOS only so far.

## Done when

Will picks an option; if 1 or 2, the job exists and has run green once.

## Notes

No CI job was added with the test (the brief left that to Will).
