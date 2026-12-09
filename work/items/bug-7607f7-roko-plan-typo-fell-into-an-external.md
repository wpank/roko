+++
id = "bug-7607f7"
kind = "bug"
title = "roko plan <typo> fell into an external_subcommand catch-all and started a paid plan generation (roko plan lsit wrote plans/lsit/)"
status = "open"
triage = "unverified"
severity = "p2"
goal = "core"
size = "S"
subsystem = ["roko-cli/commands"]
created = 2026-12-09
updated = 2026-12-09
source = "audit agent-cmd CMD-05 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RC3 (commands)"
anchors = ["crates/roko-cli/src/commands/plan.rs::PlanCmd", "crates/roko-cli/src/main.rs::PlanCmd::should_rebuild_indexes"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn plan_rejects_an_unknown_subcommand_instead_of_generating_a_plan' crates/roko-cli/src && ! grep -q 'external_subcommand' crates/roko-cli/src/commands/plan.rs && cargo test -p roko-cli --bin roko plan_rejects_an_unknown_subcommand_instead_of_generating_a_plan"
+++

## Problem

Any word under `roko plan` that is not a subcommand was captured by `PlanCmd::Shorthand`
(`#[command(external_subcommand)]`) and sent to `PlanCmd::Generate`. So `roko plan lsit` or
`roko plan stauts plans/x` called the planner model (paid) and wrote a stray `plans/<slug>/`, and clap's
"did you mean" suggestion never appeared for a mistyped plan subcommand. No test covered it.

## Why it matters

A typo spends money and leaves a plan directory behind. The top level already guards exactly this case
(`OneShotPromptParser`, bug-17f0e4): a single word is refused "so a typo or a stale command fails instead of
starting an agent run".

## Where

- `crates/roko-cli/src/commands/plan.rs`: `PlanCmd::Shorthand` and its dispatch arm in `cmd_plan`
- `crates/roko-cli/src/main.rs`: `PlanCmd::should_rebuild_indexes` listed it

## Current state

Fixed on work/refactor-cmd: the shorthand is deleted. `roko plan generate "<prompt>"` and
`roko run --plan "<prompt>"` are the documented ways to write a plan (CLAUDE.md, README); the shorthand was
documented only in docs/v2/CLI-REFERENCE.md, which now says a word after `roko plan` that names no
subcommand is a usage error.

## Plan

Delete `Shorthand` and its arm; add a parse test.

## Done when

`roko plan lsit`, `roko plan stauts plans/x` and `roko plan "add cursor support"` are clap usage errors
(`InvalidSubcommand`, exit 2) and `lsit` gets the suggestion `list`; the verify passes.

## Notes

Anyone typing `roko plan "add X"` must now type `roko plan generate "add X"`.
