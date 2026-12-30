+++
id = "bug-27c6f4"
kind = "bug"
title = "roko plan status with no run printed nothing and exited 1: its only message went to the log file"
status = "done"
triage = "verified"
severity = "p2"
goal = "tooling"
size = "S"
subsystem = ["roko-cli/plan-status"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "63b9c6480"
source = "audit cli-consistency CLI-02 (refactor round 4, 2026-12-30)"
discovered_from = "audit:tmp/refactor-2026-12-09/r4/audit/cli-consistency.md#CLI-02"
anchors = ["crates/roko-cli/src/commands/plan.rs::plan_status", "crates/roko-cli/src/commands/plan.rs::no_plan_run_lines"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qw 'fn plan_status_with_no_run_says_so' crates/roko-cli/tests/cli_fallback.rs && cargo test -p roko-cli --test cli_fallback plan_status_with_no_run_says_so"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T19:05:04Z"
commit = "63b9c6480"
forced = false
evidence = "63b9c6480: roko plan status with no plan run on record (no .roko/state/status.json) is a view with nothing to show, as roko status and roko plan status <dir> say it: crates/roko-cli/src/commands/plan.rs::plan_status prints no_plan_run_lines (the run view header and: No plan has run here yet. Run one with roko run plans/<plan>.) on stdout and exits 0; --json prints {\"run_id\": null} and exits 0. Red on main behaviour (warm build of b983bde81): it printed nothing and exited 1 (its one message was a tracing warning, which reaches the log file). Green: plan_status_with_no_run_says_so (crates/roko-cli/tests/cli_fallback.rs) passes, and the branch binary prints the view; rcargo test -p roko-cli all pass."
+++

## Problem

`roko plan status` with no plan directory, in a workspace where no plan has run (no `.roko/state/status.json`),
printed nothing and exited 1: its only message was a `tracing::warn!`, which reaches the log file, not the terminal,
unless `-v`, `ROKO_LOG` or `RUST_LOG` is set. The hint inside it (`roko plan run plans/`) named a command that runs
every plan in the tree. `--json` printed `{"error": "no status file found — is a plan running?"}`, also exit 1.

## Why it matters

On a fresh workspace `roko plan status` (in CLAUDE.md's command reference) was a silent exit 1. Audit CLI-02 (p2) of
the round-4 CLI audit; CLI-09 lists the same site among the silent failure exits.

## Where

`crates/roko-cli/src/commands/plan.rs::plan_status` (the no-status-file branch) and `no_plan_run_lines`.

## Current state

Fixed on `work/r4-cli-status`. No run yet is a view with nothing to show, as the two sibling views already say it
(`roko status` on an empty workspace, `roko plan status <dir>` for a plan that never ran, both exit 0): it prints the
run view's header and `No plan has run here yet. Run one with `roko run plans/<plan>`.` on stdout and exits 0;
`--json` prints `{"run_id": null}` and exits 0.

## Plan

Done as above.

## Done when

`plan_status_with_no_run_says_so` (crates/roko-cli/tests/cli_fallback.rs) passes.

## Notes

The exit code moves from 1 to 0 on purpose (the audit asked to decide it); nothing read the old message or exit
code. r4-cli-errors (CLI-07/09) was told this branch is a view and does not go through its failure helper.
