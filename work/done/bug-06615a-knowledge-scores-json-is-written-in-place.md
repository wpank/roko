+++
id = "bug-06615a"
kind = "bug"
title = "knowledge-scores.json is written in place and loads as no scores when it does not parse, so a crash mid-write loses the learned scores for good"
status = "done"
triage = "verified"
severity = "p2"
goal = "learning"
size = "S"
subsystem = ["roko-learn/feedback_service"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "e842ee91a"
source = "audit durability DUR-04 (refactor round 3, 2026-12-22)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/durability.md#DUR-04"
anchors = ["crates/roko-learn/src/feedback_service.rs::save_score_snapshots", "crates/roko-learn/src/feedback_service.rs::load_knowledge_scores"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -q 'atomic_write_json(&self.data_dir.join(KNOWLEDGE_SCORES_FILE)' crates/roko-learn/src/feedback_service.rs && grep -rqw 'fn unreadable_knowledge_scores_are_set_aside_not_saved_over' crates/roko-learn/src/ && cargo test -p roko-learn --lib unreadable_knowledge_scores_are_set_aside_not_saved_over"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T18:07:58Z"
commit = "d3d8df0e3"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "d3d8df0e3: save_score_snapshots writes knowledge-scores.json through roko_fs::atomic_write_json, and load_knowledge_scores sets a file that cannot be read or does not parse aside as knowledge-scores.json.corrupt-<unix ms> with a warning and starts from no scores (crates/roko-learn/src/feedback_service.rs). Red first: unreadable_knowledge_scores_are_set_aside_not_saved_over found no set-aside copy; now the copy holds the torn bytes and a reload reads the new score. Checks: cargo test on roko-fs, roko-graph, roko-neuro, roko-learn, roko-daimon, roko-dreams, roko-compose, roko-acp and roko-serve: 4122 passed, 0 failed, 6 ignored (lib, integration and doctests); clippy -D warnings on the ten crates and nightly fmt clean."
+++

## Problem

`FeedbackService` saved the knowledge scores with `std::fs::write(data_dir.join("knowledge-scores.json"), json)`
(truncate, then write, in place) and loaded them with
`read_to_string(..).ok().and_then(from_str(..).ok())..unwrap_or_default()`. A kill or power loss mid-write leaves a
truncated file; the next service loads it as no scores without a word, and its next save writes the near-empty map
over it, so the scores are gone for good. A reader in another process (serve beside a run) could also catch the file
half written.

## Why it matters

Goal learning: the knowledge scores are what retrieval ranks entries by (`knowledge_scores`). The section effects
saved beside them already use `roko_fs::atomic_write_json`. Found by the round-3 durability audit (DUR-04).

## Where

- `crates/roko-learn/src/feedback_service.rs::save_score_snapshots`: the in-place write.
- `crates/roko-learn/src/feedback_service.rs::load_knowledge_scores`: a parse error read as an empty map.

## Current state

At main 6cc95ee07 as described.

## Plan

1. Save through `roko_fs::atomic_write_json` (unique staging file, synced, renamed, directory synced).
2. On a file that cannot be read or does not parse, rename it aside as `knowledge-scores.json.corrupt-<unix ms>` (the
   agents registry's pattern), warn, and start from no scores, so the next save writes a new file instead of the
   empty map over the evidence.

## Done when

A torn `knowledge-scores.json` is set aside with its bytes when a service loads it, the next save writes a new file,
and a reload reads the new scores; the static check finds no `std::fs::write` of the scores. The `[[verify]]` runs it.

## Notes

`SectionEffectivenessRegistry::load_or_new` (`section_effect.rs`) also reads a file that does not parse as empty; its
writes are atomic already, so only external damage or a format change reaches that path. Not changed here.
