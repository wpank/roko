+++
id = "find-023b97"
kind = "finding"
title = "roko-learn's heuristics module has no caller outside itself"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["roko-learn"]
created = 2026-12-28
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "c58b9dbd4"
source = "found while doing find-03841b (refactor round 3, 2026-12-28)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/orphans.md#ORPH-61"
anchors = ["crates/roko-learn/src/heuristics.rs::Heuristic", "crates/roko-learn/src/lib.rs"]
lane = "rust-cold"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test ! -e crates/roko-learn/src/heuristics.rs && ! grep -q 'pub mod heuristics' crates/roko-learn/src/lib.rs && cargo check -p roko-learn --all-targets"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T16:33:21Z"
commit = "3b021bbc5"
executor = "claude-agent"
via = "manual"
size = "S"
claimed_at = "2026-12-30T13:38:39Z"
forced = false
evidence = "3b021bbc5 deleted crates/roko-learn/src/heuristics.rs (Heuristic, Claim, Paper, Predicate, Worldview, ReplicationLedger, cluster_worldviews, detect_dissonance and the rest, 792 lines with its tests; -794 lines net) and its lib.rs module line and doc-map mention. Re-checked first: rg -n heuristics:: over crates, apps, tests and chain found only the pub mod line; no held or open item names the module. globset lost this user and left roko-learn in 3d68b73e5 with its last one. Verify static part passes; rcargo check --workspace --all-targets 0 warnings, clippy --workspace -D warnings clean, nightly fmt clean, layer check clean, the CI parked-feature builds incl. roko-learn --features active-inference pass; roko-learn tests 1124 passed, roko-compose 160 passed."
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
