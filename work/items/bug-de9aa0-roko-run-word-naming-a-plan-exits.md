+++
id = "bug-de9aa0"
kind = "bug"
title = "roko run <word> naming a plan exits 0 having run nothing, and prints human text under --json"
status = "open"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["roko-cli/run"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
source = "round 4 CLI audit, finding CLI-16 (refactor round 4, 2026-12-30)"
discovered_from = "audit:tmp/refactor-2026-12-09/r4/audit/cli-consistency.md#CLI-16"
anchors = ["crates/roko-cli/src/commands/run_cmd.rs::cmd_run"]
lane = "rust-cold"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn run_word_naming_a_plan_runs_nothing_and_says_so' crates/roko-cli && cargo test -p roko-cli run_word_naming_a_plan_runs_nothing_and_says_so"
+++

## Problem

`roko run <word>`, when the one word names a plan (`named_plan_dir`), prints "Plan found … Run with roko run
plans/<x>" and exits 0, having run nothing (`crates/roko-cli/src/commands/run_cmd.rs`, the `#278` branch of
`cmd_run`). Under `--json` it prints that human text instead of JSON.

## Why it matters

A script doing `roko run foo && next-step` goes on as if the run happened; a `--json` caller cannot parse the answer.
Refusing to run a one-word prompt as a plan is by design (#278); exiting 0 for it is not.

## Where

`crates/roko-cli/src/commands/run_cmd.rs::cmd_run` (the "One word that names a plan" branch), `named_plan_dir`.

## Plan

Exit 1 (nothing ran) and, under `--json`, print `{"ran": false, "plan_dir": "…", "next": "roko run plans/<x>"}`;
or decide that the word runs the plan. Add a test that the branch exits non-zero and prints JSON under `--json`.

## Done when

`run_word_naming_a_plan_runs_nothing_and_says_so` passes.

## Notes

From the round 4 CLI audit, finding CLI-16 (one of its small items, `tmp/refactor-2026-12-09/r4/audit/
cli-consistency.md`). Left by the r4-cli-misc worker, which fixed the finding's other items (see its item), because
run_cmd.rs is the file the r4-cli-consent worker changes in the same wave (CLI-11, CLI-12: run's routes and consent),
and the exit code is a small design choice (exit 1 versus running the plan) better made with those changes.
