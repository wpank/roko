+++
id = "find-423acc"
kind = "finding"
title = "roko --help's hand-written COMMAND GROUPS omit a third of the commands, and plan's about lists 6 of its 20 subcommands"
status = "done"
triage = "verified"
severity = "p3"
goal = "core"
size = "S"
subsystem = ["roko-cli/commands"]
created = 2026-12-09
updated = 2026-12-16
last_verified = 2026-12-16
last_verified_rev = "a5f1b8207"
source = "audit agent-cmd CMD-15 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RC3 (commands)"
anchors = ["crates/roko-cli/src/main.rs::Cli", "crates/roko-cli/src/commands/plan.rs::PlanCmd"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn command_groups_cover_the_visible_commands' crates/roko-cli/src/ && cargo test -p roko-cli --bin roko command_groups_cover_the_visible_commands"

[closed]
at = 2026-12-16
at_ts = "2026-12-16T16:22:40Z"
commit = "853c874b8"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-16T15:15:20Z"
forced = false
evidence = "853c874b8: COMMAND_GROUPS is one table written into roko --help's long help; main_tests command_groups_cover_the_visible_commands checks every visible command is in exactly one group, every name is visible, and no about lists subcommands; plan's about reads Manage, generate and run plans; CLAUDE.md's chat row names bare roko."
+++

## Problem

`roko --help` long form lists `Server: up, serve, acp, daemon, deploy, worker`, advertising the hidden, deprecated `up`, and omits `show`, `diagnose`, `github`, `safety`, `effects`, `audit`, `showcase`, `cache`, `run-index`, `backlog`, `graph`, `feed`, `recipe`, `trigger`, `setup`, `screenshot`, `login`/`logout`/`whoami`, `vision-loop`, `resume`, `impact`, `demo`. `Plan`'s about says "(list, show, create, validate, run, generate)" of 20 subcommands. CLAUDE.md says "`roko chat` REPL", but there is no `chat` subcommand: bare `roko` on a terminal starts `unified::cmd_unified_chat` (main.rs:1932), and `roko agent chat` is the per-agent REPL. `plan run --fresh` says it "ignores the unified state snapshot and legacy files" (Runner-v2 vocabulary).

## Why it matters

the first screen a new user reads names a removed command and hides a third of the real ones.

## Where

main.rs:266-280 (`after_long_help` COMMAND GROUPS), main.rs:850 (`Plan` about), CLAUDE.md (component table "TUI and chat", CLI tables: `learn tune`, `backlog`, `do`/`prd` sentence), commands/plan.rs:181-198 (`plan run` examples)

## Current state

Not done in the 2026-12-09 refactor round (RC3 reached CMD-01..06, 08, 12 and 13 on work/refactor-cmd). Note
that work/refactor-cmd already removed the per-command `--workdir`/`--json` fields, the deprecated commands and
the typed-overrides layer, so line numbers in the audit text below have moved.

## Plan

generate COMMAND GROUPS from clap (`help_heading`/`next_help_heading` on the variants, which clap renders itself) instead of a hand-written string; fix the `Plan` about to "Manage, generate and run plans"; update CLAUDE.md (`roko chat` -> "bare `roko`"; drop `learn tune`; `backlog` per CMD-11). Add a test that every command named in the long help exists and is not hidden.

## Done when

test walking `after_long_help` words against `Cli::command().get_subcommands()` (non-hidden).

## Notes

Risk: none.
Audit: tmp/refactor-2026-12-09/audit/cli-cmd.md CMD-15 (existing: none   reverses: none).
