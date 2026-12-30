+++
id = "find-d93b6c"
kind = "finding"
title = "Bad input still exits 2 as a plain error where a command looks something up: diagnose of an unknown plan, replay of a malformed hash, recipe of an unknown id (CLI-07 remainder)"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "M"
subsystem = ["roko-cli"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "c8bfd5b9f"
source = "audit cli-consistency CLI-07 lookups (refactor round 4, 2026-12-30)"
discovered_from = "audit:tmp/refactor-2026-12-09/r4/audit/cli-consistency.md#CLI-07"
anchors = ["crates/roko-cli/src/commands/diagnose.rs", "crates/roko-cli/src/commands/replay.rs::cmd_replay", "crates/roko-cli/src/commands/recipe.rs::cmd_recipe"]
lane = "rust-cold"
links = { depends_on = [], blocks = [], related = ["find-b32ae0"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "cargo build -p roko-cli --bin roko && d=$(mktemp -d) && mkdir -p \"$d/.roko\" && (target/debug/roko --workdir \"$d\" diagnose no-such-plan >/dev/null 2>&1; test $? -eq 1) && (target/debug/roko --workdir \"$d\" replay nothex >/dev/null 2>&1; test $? -eq 1)"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T22:41:33Z"
commit = "c8bfd5b9f"
forced = false
evidence = "CommandFailure::not_found (cli_output.rs: exit 1, code not_found, a hint) at the lookups in commands/: diagnose of a plan with no run state (message and checkpointed plans kept), replay of a malformed hash (replay_invalid_hash, JSON under --format json too), recipe show/validate/run, plan show/validate/regenerate/revise, plan queue show/validate, graph run/validate/show, show <subject>, job show/cancel/execute/recover (JobError::NotFound), research enhance-plan/tasks, learn experiments conclude/report, config mcp test, config preset model, config plugins install. A value outside fixed choices stays exit 2, as clap refusals do; docs/v3/28-CLI.md says so, and a validator input that is not there is now not_found like any lookup. tests/cli_failures.rs a_lookup_that_finds_nothing_exits_one_with_a_hint (14 lookups, text and --json); the item verify passes and fails on main 9d6877e56. Library-level lookups (agent status/delete, knowledge retire) and hand-printed failures filed as find-4ab3c8."
+++

## Problem

Exit 2 means "something outside the request stopped the command" (`crates/roko-cli/src/exit_codes.rs`), and every
error a command returns without classifying it exits 2. Several commands still return a plain error for bad input,
so a typo exits 2: `roko diagnose no-such-plan` ("No run state for plan …", `commands/diagnose.rs`, via
`roko_cli::commands::diagnose`), `roko replay <not-64-hex>` ("invalid hash", `commands/replay.rs`), `roko recipe
show|validate|run <no-such-id>` (`commands/recipe.rs`, `RecipeStore::load`'s I/O error), and the `bail!`s on unknown
names elsewhere in `commands/`.

## Why it matters

A script keyed on exit 2 as "retry later, the system is down" retries a typo forever; under `--json` it reads the same
error document either way but cannot tell bad input from an outage by the code.

## Where

The sites above; `crates/roko-cli/src/cli_output.rs::CommandFailure` is the typed failure (exit 1 by default) that
`main` reports.

## Current state

The CLI-07 change (branch `work/r4-cli-errors`) added `CommandFailure`, moved the CLI-09 sites onto it, and
documented that an unclassified error exits 2. It did not reclassify the lookup errors above: `diagnose.rs` is the
file of another round-4 worker (r4-cli-status) in the same wave, and the rest are many small sites.

## Plan

At each lookup that fails because the name or id the person gave is not there, return
`CommandFailure::new(…).with_hint(…).with_code("not_found")` instead of a plain error. Keep plain errors (exit 2) for
I/O and config.

## Done when

The `[[verify]]` passes: `roko diagnose no-such-plan` and `roko replay nothex` exit 1 with a hint.

## Notes

Audit: `tmp/refactor-2026-12-09/r4/audit/cli-consistency.md` CLI-07 ("give argument/lookup errors a typed `UserError`
… that maps to `EXIT_FAILURE`").
