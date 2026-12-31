+++
id = "find-958289"
kind = "finding"
title = "EXIT_AGENT_FAILURE, an alias of EXIT_FAILURE kept for backward compat, still has eleven uses in run_cmd.rs (CLI-07 remainder)"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["roko-cli"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "c8bfd5b9f"
source = "audit cli-consistency CLI-07 (refactor round 4, 2026-12-30)"
discovered_from = "audit:tmp/refactor-2026-12-09/r4/audit/cli-consistency.md#CLI-07"
anchors = ["crates/roko-cli/src/exit_codes.rs::EXIT_AGENT_FAILURE", "crates/roko-cli/src/commands/run_cmd.rs"]
lane = "rust-cold"
links = { depends_on = [], blocks = [], related = ["find-b32ae0"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rqw EXIT_AGENT_FAILURE crates/ && cargo check -p roko-cli --all-targets"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T22:41:12Z"
commit = "c8bfd5b9f"
forced = false
evidence = "EXIT_AGENT_FAILURE is deleted (exit_codes.rs), with main.rs import, exit_code_constants and the CLI-09 lint list. Its ten run_cmd.rs sites use the code each means: a failed run or plan generation EXIT_FAILURE; the empty prompt, a missing or planless path and the options refusal a CommandFailure (exit 1, stderr, the document under --json, where they printed CliOutput text on stdout); an error before the run has a report is returned with context roko run failed (exit 2), which on the --serve route was a silent exit 1 told only to tracing. grep finds no EXIT_AGENT_FAILURE under crates/; roko-cli lib 3623 and bin 429 tests pass; clippy -D warnings clean."
+++

## Problem

`crates/roko-cli/src/exit_codes.rs` keeps `EXIT_AGENT_FAILURE`, "Agent or gate failure (alias for `EXIT_FAILURE`,
kept for backward compat)". Both are 1. Its only uses are eleven `Ok(EXIT_AGENT_FAILURE)` exits in
`crates/roko-cli/src/commands/run_cmd.rs`, plus `main.rs`'s import and `main_tests.rs`'s `exit_code_constants`.
Nothing outside the crate reads it (it is a `pub const` of the CLI crate only).

## Why it matters

Two names for one exit code make a reader wonder whether they differ; the exit-code contract (CLI-07,
`docs/v3/28-CLI.md` "Exit codes") names three codes, `EXIT_SUCCESS`, `EXIT_FAILURE` and `EXIT_SYSTEM_ERROR`.

## Where

- `crates/roko-cli/src/exit_codes.rs::EXIT_AGENT_FAILURE`
- `crates/roko-cli/src/commands/run_cmd.rs` (the eleven exits), `crates/roko-cli/src/main.rs` (the import),
  `crates/roko-cli/src/main_tests.rs::exit_code_constants`.

## Current state

The CLI-07 change (branch `work/r4-cli-errors`) documented the three codes and left the alias, because run_cmd.rs is
the file of another round-4 worker (r4-cli-consent, CLI-11) in the same wave.

## Plan

Replace each `EXIT_AGENT_FAILURE` with `EXIT_FAILURE`, drop it from `main.rs`'s import and from
`exit_code_constants`, and delete the constant.

## Done when

The `[[verify]]` passes: no `EXIT_AGENT_FAILURE` in `crates/`, and roko-cli builds with its tests.

## Notes

Audit: `tmp/refactor-2026-12-09/r4/audit/cli-consistency.md` CLI-07 ("Delete `EXIT_AGENT_FAILURE` … in the same
pass"). Do it after r4-cli-consent's branch merges, to keep off its hunks.
