+++
id = "find-f7e12f"
kind = "finding"
title = "Graph run code still explains itself by reference to the deleted Runner-v2 (about 60 comment lines)"
status = "open"
triage = "verified"
severity = "p3"
size = "S"
subsystem = ["roko-cli/graph_execution"]
created = 2026-12-10
updated = 2026-12-10
last_verified = 2026-12-10
source = "tmp/refactor-2026-12-09/audit/cli-exec.md#EXEC-16"
anchors = ["crates/roko-cli/src/graph_execution/plan_runner.rs::run_graph_plan", "crates/roko-cli/src/execution_control.rs"]
links = { depends_on = [], blocks = [], related = ["find-8fd6c5"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rqiE 'runner-v2|runner v2|runner_v2' crates/roko-cli/src/graph_execution/ crates/roko-cli/src/execution_control.rs"
+++

## Problem

Three months after Runner-v2 was deleted (2026-09-06, 6b5da8616), comments in the Graph run code explain live code by
reference to it: "Build the same provider/config/extension foundation used by runner-v2", "Merge CLI flag with config
(same logic as runner-v2)", "Replicates the runner-v2 approval TUI pattern", "Mirrors Runner-v2's CodingOracle", the
`run_graph_plan` doc ("Loads plans using the Runner v2 plan_loader"), execution_control.rs's header (which lists
"runner-v2"), disk_admission.rs and runner/types.rs ("consumed by the runner event loop every 250 ms"). `rg -i
'runner-v2|runner v2|runner_v2' crates/roko-cli/src` finds about 60 lines outside tests. The `--resume-plan` sentinel
half of the audit finding (`DEFAULT_RUNNER_RESUME_PATHS`, `is_runner_default`, `roko resume` passing
`.roko/state/executor.json`) is find-8fd6c5.

## Why it matters

Readers chase a module that no longer exists to understand live code. Audit finding EXEC-16.

## Where

`crates/roko-cli/src/graph_execution/plan_runner.rs`, `crates/roko-cli/src/execution_control.rs`,
`crates/roko-cli/src/graph_execution/disk_admission.rs`, `crates/roko-cli/src/runner/types.rs`, and the rest of the
`rg` hits.

## Current state

Unchanged (not reached in the 2026-12-09 refactor round, RD2), apart from the comments RC2 removed with the code they
described.

## Plan

Rewrite each comment to say what the code does and why, with no Runner-v2 reference; delete the ones that only narrate
history. Do the sentinel with find-8fd6c5.

## Done when

`rg -n -i 'runner-v2|runner v2|runner_v2' crates/roko-cli/src -g '!**/tests*'` returns nothing beyond deliberate
history notes (none expected), and `cargo test -p roko-cli` passes.
