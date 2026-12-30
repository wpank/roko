+++
id = "bug-ac770a"
kind = "bug"
title = "roko learn efficiency and learn episodes accept --limit, --tail, --since, --plan, --task and --status and apply none of them"
status = "open"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["roko-cli/learn"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
source = "found while doing find-9e9384 (refactor round 4, 2026-12-30)"
discovered_from = "item:find-9e9384"
anchors = ["crates/roko-cli/src/commands/learn.rs::LearnCmd", "crates/roko-cli/src/commands/learn.rs::learn_view"]
lane = "rust-cold"
links = { depends_on = [], blocks = [], related = ["find-9e9384"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn learn_episodes_applies_its_filters' crates/roko-cli && cargo test -p roko-cli learn_episodes_applies_its_filters"
+++

## Problem

`roko learn efficiency` takes `--limit`, `--tail`, `--since`, `--plan` and `--task`, and `roko learn episodes` those
and `--status`, and neither applies any of them: `run_learn` dispatches `LearnCmd::Efficiency { .. }` and
`LearnCmd::Episodes { .. }` to `learn_view(cli, json, "efficiency" | "episodes")`, which drops every field
(`crates/roko-cli/src/commands/learn.rs`). `roko learn episodes --plan p --tail 5` prints the same as
`roko learn episodes`. docs/v3/28-CLI.md documents the filters (with a `--model <slug>` one).

## Why it matters

A filter that is accepted and ignored answers a question the person did not ask, with no sign of it; the learn
views are what people read to judge routing and cost.

## Where

`crates/roko-cli/src/commands/learn.rs` (`LearnCmd::Efficiency`, `LearnCmd::Episodes`, `run_learn`, `learn_view`),
the views behind them (`cmd_learn`, `cmd_learn_json`), `docs/v3/28-CLI.md` ("roko learn efficiency", "roko learn
episodes").

## Plan

Either apply the filters in both views (text and `--json`) or delete the flags and their docs. A model filter must
not be a local `--model`: the global `--model` owns that id (CLI-04, find-9e9384, deleted the local copies, which
were ignored too); read `cli.model` or name the flag differently.

## Done when

`learn_episodes_applies_its_filters` (or a test that the flags are gone) passes.

## Notes

Found by the r4-cli-misc worker while doing find-9e9384 (round 4, 2026-12-30): the filters were already ignored
before 4e723c27b split `dispatch_learn`.
