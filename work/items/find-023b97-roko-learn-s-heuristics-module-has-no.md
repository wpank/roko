+++
id = "find-023b97"
kind = "finding"
title = "roko-learn's heuristics module has no caller outside itself"
status = "open"
triage = "unverified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["roko-learn"]
created = 2026-12-28
updated = 2026-12-28
source = "found while doing find-03841b (refactor round 3, 2026-12-28)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/orphans.md#ORPH-61"
anchors = ["crates/roko-learn/src/heuristics.rs::Heuristic", "crates/roko-learn/src/lib.rs"]
lane = "rust-cold"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test ! -e crates/roko-learn/src/heuristics.rs && ! grep -q 'pub mod heuristics' crates/roko-learn/src/lib.rs && cargo check -p roko-learn --all-targets"
+++

## Problem

roko-learn's `heuristics` module (`crates/roko-learn/src/heuristics.rs`, about 790 lines: `Heuristic`, `Claim`,
`Paper`, `Predicate`, `Worldview`, `ReplicationLedger`, `cluster_worldviews`, `detect_dissonance`, ...) has no caller
outside itself. `rg -n 'heuristics::' crates apps tests` finds only `pub mod heuristics;` in roko-learn's lib.rs, and no
crate names its types (`KnowledgeKind::Heuristic` in roko-neuro is an unrelated enum variant, which is why the orphans
audit's name scan counted the module as used and listed only ten of its items in Appendix A). Its own doc calls it
"shells ... leaving runtime scoring and calibration behavior to future work", and roko-learn's lib doc says roko-dreams
and roko-neuro use it, which they do not.

Found while deleting its `Calibrator` trait and `Verdict` (find-03841b, ORPH-61).

## Why it matters

Goal `tooling`: about 790 lines that compile into every build, and a lib doc that sends readers to callers that do not
exist.

## Where

`crates/roko-learn/src/heuristics.rs`, `crates/roko-learn/src/lib.rs` (`pub mod heuristics;` and the "Other crates" doc
line), `crates/roko-learn/README.md` if it names the module.

## Plan

Delete the module and its tests, the lib.rs line and the doc mention. `globset` and `roko_primitives::hdc` may lose a
user in roko-learn: check the crate still uses them.

## Done when

The `[[verify]]` passes.
