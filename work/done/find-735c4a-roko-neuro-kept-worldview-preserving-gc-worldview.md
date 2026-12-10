+++
id = "find-735c4a"
kind = "finding"
title = "roko-neuro kept worldview-preserving GC, worldview and HDC clustering and lib.rs's falsification records that only its own tests called (about 400 lines)"
status = "done"
triage = "verified"
severity = "p3"
size = "S"
subsystem = ["roko-neuro"]
created = 2026-12-10
updated = 2026-12-10
last_verified = 2026-12-10
last_verified_rev = "9579c4366"
source = "tmp/refactor-2026-12-09/audit/learn.md#LEARN-11"
anchors = ["crates/roko-neuro/src/lib.rs", "crates/roko-neuro/src/knowledge_store/gc.rs"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rqE 'gc_preserving_worldviews|gc_with_worldview_preservation|hdc_cluster\\b|HdcCluster|record_falsification|falsification_warning|cluster_worldviews|WorldviewCluster' crates/roko-neuro/ && cargo test -p roko-neuro --lib knowledge_tier_multiplier_matches_spec"

[closed]
at = 2026-12-10
at_ts = "2026-12-10T20:41:17Z"
commit = "9579c4366"
by = "commit trailer"
executor = "claude-agent"
forced = false
evidence = "9579c4366: roko-neuro's worldview GC, worldview and HDC clustering and lib.rs falsification records deleted with their tests. The grep in [[verify]] is empty; roko-neuro lib 254 passed."
+++

## Problem

roko-neuro's lib.rs kept four groups that only its own tests called:

- worldview-preserving GC: `gc_with_worldview_preservation`, its helper `effective_confidence_for_gc`, and
  `KnowledgeStore::gc_preserving_worldviews`, its only caller, which nothing called;
- worldview clustering: `WorldviewCluster` and `cluster_worldviews`. The audit kept them for roko-learn's heuristics,
  but `roko-learn/src/heuristics.rs` has its own `cluster_worldviews`; nothing used roko-neuro's;
- HDC clustering: `HdcCluster` and `hdc_cluster` (NEURO-09), used only by two lib.rs tests;
- falsification records: lib.rs's `FalsifierRecord`, `record_falsification` and `falsification_warning` (NEURO-12),
  used only by one test. `tier_progression.rs`'s own `FalsifierRecord`, which heuristic replay writes, stays.

## Why it matters

About 400 lines of a 1,830-line lib.rs that a reader cannot tell from the live knowledge model. Audit finding LEARN-11.

## Where

`crates/roko-neuro/src/lib.rs`, `crates/roko-neuro/src/knowledge_store/gc.rs`, `crates/roko-neuro/README.md`.

## Current state

Deleted on branch work/refactor-learn, with their tests and the README line.

## Plan

Done as above. Left alone, as the audit asks: `apply_demurrage`, `demurrage_reference_boost` and the freeze/thaw
helpers, which belong to the held knowledge-decay area (bug-dd5dca, bug-429315, bug-8c5d32). The lib.rs split into
`entry.rs` is not done.

## Done when

`[[verify]]` passes.

## Notes

roko-learn's `HdcCluster` (`hdc_clustering.rs`) and `cluster_worldviews` (`heuristics.rs`) are different items and stay.
