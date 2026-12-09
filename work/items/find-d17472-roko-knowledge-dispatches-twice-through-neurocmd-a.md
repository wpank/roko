+++
id = "find-d17472"
kind = "finding"
title = "roko knowledge dispatches twice through NeuroCmd, a mirror of the removed roko neuro command tree"
status = "open"
triage = "unverified"
severity = "p3"
goal = "core"
size = "M"
subsystem = ["roko-cli/commands"]
created = 2026-12-09
updated = 2026-12-09
source = "audit agent-cmd CMD-20 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RC3 (commands)"
anchors = ["crates/roko-cli/src/commands/knowledge.rs::NeuroCmd", "crates/roko-cli/src/commands/knowledge.rs::cmd_neuro"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }
+++

## Problem

e.g. `KnowledgeCmd::Stats { workdir } => { ...; cmd_neuro(cli, NeuroCmd::Stats { workdir: Some(wd) }) .await }` (knowledge.rs:382-388); 16 `NeuroCmd::` constructions; both layers resolve the workdir and take locks.

## Why it matters

every knowledge operation is defined twice (variant + mirror variant) and dispatched twice; a leftover of the `neuro` -> `knowledge` rename.

## Where

commands/knowledge.rs:285-342 (`NeuroCmd`, "Internal enum used by cmd_neuro — mirrors the old top-level NeuroCmd"), knowledge.rs:359-521 (`dispatch_knowledge` rebuilds a `NeuroCmd` per arm), knowledge.rs:825-1301 (`cmd_neuro` matches it again)

## Current state

Not done in the 2026-12-09 refactor round (RC3 reached CMD-01..06, 08, 12 and 13 on work/refactor-cmd). Note
that work/refactor-cmd already removed the per-command `--workdir`/`--json` fields, the deprecated commands and
the typed-overrides layer, so line numbers in the audit text below have moved.

## Plan

split `cmd_neuro` into one function per operation (`knowledge_query(cli, &wd, topic, limit, verbose)`, `knowledge_stats(...)`, ...) and call them from `dispatch_knowledge`; delete `NeuroCmd`.

## Done when

`rg -n 'NeuroCmd' crates/roko-cli/src` empty; knowledge CLI tests pass (memory: knowledge_changes_need_census_test applies only to roko-neuro, which this does not touch).

## Notes

Risk: none external.
Audit: tmp/refactor-2026-12-09/audit/cli-cmd.md CMD-20 (existing: none   reverses: none).
