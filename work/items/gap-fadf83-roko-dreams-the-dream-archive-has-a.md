+++
id = "gap-fadf83"
kind = "gap"
title = "roko-dreams: the dream archive has a reader and no writer, and no production caller configures the per-phase compute budget"
status = "open"
triage = "unverified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["roko-cli/commands"]
created = 2026-12-28
updated = 2026-12-28
source = "found while doing ORPH-02 (refactor round 3, 2026-12-28)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/orphans.md#ORPH-02"
anchors = ["crates/roko-dreams/src/phase2/advanced.rs::DreamArchive", "crates/roko-cli/src/commands/knowledge.rs::dispatch_knowledge_dream", "crates/roko-cli/src/tui/dashboard_model.rs:1404", "crates/roko-dreams/src/cycle.rs::configure_compute_budget", "crates/roko-dreams/src/phase2/sleep_time.rs::DreamBudgetTracker"]
lane = "rust-cold"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "( ! grep -rqw 'DreamArchive' crates/roko-cli/src || grep -rqw 'DreamArchive' crates/roko-dreams/src/cycle.rs crates/roko-dreams/src/runner.rs ) && ( ! grep -rqw 'configure_compute_budget' crates/roko-dreams/src/cycle.rs || grep -rqw 'configure_compute_budget' crates/roko-dreams/src/runner.rs crates/roko-cli/src crates/roko-serve/src )"
+++

## Problem

Two dream surfaces read state that no production path produces:

- `.roko/dreams/archive.jsonl`: `roko knowledge dream archive` (`crates/roko-cli/src/commands/knowledge.rs`,
  `KnowledgeDreamCmd::Archive`) reads it through `roko_dreams::phase2::DreamArchive::read_recent`, and the TUI's
  dream view reads it (`crates/roko-cli/src/tui/dashboard_model.rs`, `layout.dream_archive_path()`;
  `crates/roko-cli/src/tui/state/mod.rs` `archive_recent`). Nothing appends to it: `rg -n 'archive\.append|DreamArchive::append' crates`
  finds only `DreamArchive::append`'s definition and its unit tests in `phase2/advanced.rs`. A new workspace shows
  "no dream archive entries found", an old one never changes.
- The per-phase compute budget: `DreamCycle::configure_compute_budget` (`crates/roko-dreams/src/cycle.rs`) is the
  only way to give a cycle a `DreamBudgetTracker`, and only `cycle.rs`'s own test calls it, so `phase_tracker` is
  `None` in every real cycle and the report's per-phase budget fields stay empty. `DreamPhaseKind::model_tier` (the
  per-phase tier map) has no production caller either.

Found while deleting phase2's dead modules (ORPH-02, refactor round 3).

## Why it matters

Goal `tooling`: a reader of a file nothing writes looks like "no data yet" and invites someone to wire a writer for
the wrong reason (ORPH-30's pattern). Same for a budget knob that nothing sets.

## Where

- `crates/roko-dreams/src/phase2/advanced.rs::DreamArchive`, `crates/roko-cli/src/commands/knowledge.rs` (the
  `Archive` arm), `crates/roko-cli/src/tui/dashboard_model.rs` (`dream_archive_path`), `crates/roko-cli/src/tui/state/mod.rs`
  (`DreamArchiveEntry`, `archive_recent`), `crates/roko-core/src/layout.rs::dream_archive_path`.
- `crates/roko-dreams/src/cycle.rs::DreamCycle::configure_compute_budget`, `phase_tracker`;
  `crates/roko-dreams/src/phase2/sleep_time.rs`.

## Plan

Decide per surface: wire a writer (the cycle archiving what it promotes) or delete the reader with its CLI
subcommand, TUI panel, accessor and docs; and either have `DreamRunner` configure the budget from `[dreams]` or delete
`configure_compute_budget`, `phase_tracker`, `sleep_time.rs` and the report fields. Deleting is the default
(Will's "remove as much code as possible"); the accessor is in roko-core.

## Done when

The `[[verify]]` passes: nothing reads `archive.jsonl` without a writer, and the compute budget either has a
production caller or is gone.

## Notes

`docs/v3/depth/10-dreams/sleep-time-compute.md` and `crates/roko-dreams/src/phase2/mod.rs` describe both as they
are now.
