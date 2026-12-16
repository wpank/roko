+++
id = "find-cad0d6"
kind = "finding"
title = "surface_inventory.rs calls itself the single source of truth for commands but lists commands that do not exist and omits about 25 that do"
status = "done"
triage = "verified"
severity = "p3"
goal = "core"
size = "M"
subsystem = ["roko-cli/commands"]
created = 2026-12-09
updated = 2026-12-16
last_verified = 2026-12-16
last_verified_rev = "a5f1b8207"
source = "audit agent-cmd CMD-14 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RC3 (commands)"
anchors = ["crates/roko-cli/src/surface_inventory.rs::full_inventory"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! test -e crates/roko-cli/src/surface_inventory.rs && ! grep -q 'surfaces' crates/roko-cli/src/commands/status.rs"

[closed]
at = 2026-12-16
at_ts = "2026-12-16T16:22:40Z"
commit = "853c874b8"
executor = "claude-agent"
via = "work-batch"
size = "M"
claimed_at = "2026-12-16T15:15:20Z"
forced = false
evidence = "853c874b8: surface_inventory.rs and roko status --surfaces are deleted (the option the item names): the clap tree (help, completions, the checked COMMAND_GROUPS) lists the commands and tui::tabs::Tab the tabs; docs/v3/22-SURFACES.md and legacy-tab-mapping say so."
+++

## Problem

it lists commands that do not exist under those names: `dream run`, `dream report`, `neuro query`, `neuro backup`, `custody list`, `dreams archive`, `model list`, `provider list`, `plugin list`, `event-sources list`, `experiment`, `chat`, `update`, plus the deprecated `tune`. It omits about 25 live ones: `show`, `diagnose`, `github`, `safety`, `effects`, `audit`, `cache`, `run-index`, `backlog`, `learn ...`, `knowledge ...`, `job`, `bench`, `graph`, `feed`, `recipe`, `trigger`, `acp`, `daemon`, `dashboard`, `screenshot`, `login`, `resume`, `history`, `impact`, `setup`, `think`, `note`. Its `status` row still says "Signal counts, episodes, gate verdicts, efficiency, cost, health, c-factor", the pre-gap-7a3f11 report. No test ties it to the clap tree; `util.rs:2141 build_completion_tree()` already walks `Cli::command()` correctly.

## Why it matters

an operator or agent asking roko what it can do gets a wrong answer from the "source of truth".

## Where

crates/roko-cli/src/surface_inventory.rs:1-7 and 131-~700 (hand-written `full_inventory()`), reached only by `roko status --surfaces` (commands/util.rs:736-740)

## Current state

Not done in the 2026-12-09 refactor round (RC3 reached CMD-01..06, 08, 12 and 13 on work/refactor-cmd). Note
that work/refactor-cmd already removed the per-command `--workdir`/`--json` fields, the deprecated commands and
the typed-overrides layer, so line numbers in the audit text below have moved.

## Plan

generate the CLI rows from `Cli::command()` (as the completion tree does) and keep only the TUI tab/modal rows hand-written, with a test that every non-hidden subcommand has a row; or delete `status --surfaces` and the CLI half of the module (a mode of `status` is an odd home for it anyway).

## Done when

a test that walks `Cli::command()` and asserts each visible subcommand path appears in the inventory.

## Notes

Risk: none external.
Audit: tmp/refactor-2026-12-09/audit/cli-cmd.md CMD-14 (existing: none   reverses: none).
