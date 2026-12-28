+++
id = "find-04fdcb"
kind = "finding"
title = "roko-dreams compiles phase-2 dream type shells and rehearsal.rs that no production code calls (about 3,000 lines)"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "M"
subsystem = ["roko-dreams"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "15e2b612e"
source = "audit orphans ORPH-02 (refactor round 3, 2026-12-22)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/orphans.md#ORPH-02"
anchors = ["crates/roko-dreams/src/phase2/mod.rs", "crates/roko-dreams/src/phase2/advanced.rs::DreamJournal", "crates/roko-dreams/src/lib.rs"]
lane = "rust-cold"
links = { depends_on = [], blocks = [], related = ["gap-fadf83"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test ! -e crates/roko-dreams/src/rehearsal.rs && test ! -e crates/roko-dreams/src/phase2/oneirography.rs && test ! -e crates/roko-dreams/src/phase2/imagination.rs && test ! -e crates/roko-dreams/src/phase2/shared.rs && ! grep -rqwE 'rehearse_threats|NightmareDetector|MapElitesArchive|SleepwalkerMode|LucidDreamMonitor' crates/ && cargo test -p roko-dreams --lib phase2"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T16:20:18Z"
commit = "15e2b612e"
forced = false
evidence = "15e2b612e: roko-dreams keeps only the phase-2 parts the dream cycle uses. Deleted (no production caller, re-checked with rg over crates, apps and tests at 6cc95ee07): phase2/divergence, hauntology, integration, oneirography, rendering, replay, threat, imagination, synthesis, hypnagogia, cycle and shared.rs, rehearsal.rs, and the dead items of advanced.rs (nightmare detector, lucid monitors, constitutional critique and the rest), evolution.rs (MAP-Elites) and sleep_time.rs (Sleepwalker mode, precomputation), with their tests: 4,320 lines out of crates/, 41 in (net -4,279; -4,338 with docs). Kept: the journal, the archive, the compute budget and the fitness classes. Docs: crate README, docs/v3/10-DREAMS.md, advanced-dream-concepts.md, sleep-time-compute.md, data-flow-diagrams.md. rcargo check -p roko-dreams --all-targets: no warnings; rcargo test -p roko-dreams: lib 72 passed, consolidation_roundtrip 3 passed, doctests passed. Filed gap-fadf83 (archive has no writer, compute budget never configured)."
+++

## Problem

roko-dreams compiled about 3,000 lines of "phase 2" dream designs that no production code calls (orphans audit
ORPH-02, refactor round 3). Outside `phase2/`, production code uses only `phase2::DreamJournal` and
`phase2::DreamArchive` (`roko knowledge dream journal|archive`, the runner's journal entry),
`phase2::sleep_time`'s budget types and `phase2::evolution`'s fitness classes (`cycle.rs`). Everything else was type
shells and stubs with no caller: `phase2/{divergence,hauntology,integration,oneirography,rendering,replay,threat}.rs`,
`rehearsal.rs` (`rehearse_threats` appeared only in lib.rs's `pub use` list), and, the audit's follow-up,
`phase2/{imagination,synthesis,hypnagogia,cycle,shared}.rs`, the nightmare detector, lucid-dream monitors and
constitutional critique in `advanced.rs`, the MAP-Elites archive in `evolution.rs`, and Sleepwalker mode and
sleep-time precomputation in `sleep_time.rs`.

## Why it matters

Goal `tooling`: dead "dream features" read as features that exist, and CLAUDE.md's rule 1 sends agents to them.

## Where

`crates/roko-dreams/src/phase2/`, `crates/roko-dreams/src/rehearsal.rs`, `crates/roko-dreams/src/lib.rs`, the crate
README, `docs/v3/10-DREAMS.md`, `docs/v3/depth/10-dreams/{advanced-dream-concepts,sleep-time-compute}.md`,
`docs/v3/depth/35-architecture/data-flow-diagrams.md`.

## Plan

Delete the files and items with no production caller, with their tests; keep `DreamJournal`, `DreamJournalEntry`,
`DreamTrendAnalysis` (a field of the journal), `DreamArchive` and its entry types, `BayesianMemeticFitness`,
`FitnessClassification`, `DreamComputeBudget`, `PhaseAllocations`, `DreamPhaseKind` and `DreamBudgetTracker`. Fix
the docs that name the deleted code as live.

## Done when

The `[[verify]]` passes and roko-dreams builds and tests clean.

## Notes

Found on the way (filed, not fixed here): the dream archive has a reader and no writer, and no production caller
configures the per-phase compute budget (gap-fadf83).
