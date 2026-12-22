+++
id = "bug-dee062"
kind = "bug"
title = "Dream consolidation merges entries that share two tags by concatenating their text"
status = "open"
triage = "verified"
severity = "p2"
goal = "learning"
hold = "Set aside per tldr/05 §3; Will chose hold over park on 2026-09-29 (dec-e70592). Remove this line to revive."
subsystem = ["roko-dreams/consolidation"]
created = 2026-09-28
updated = 2026-12-22
last_verified = 2026-12-22
last_verified_rev = "0fce7fe60"
source = "local-audit-2026-09-26"
discovered_from = "audit:local-defect-review-2026-09-26 (untracked design notes)"
anchors = ["crates/roko-dreams/src/runner.rs::shared_tag_count", "crates/roko-dreams/src/runner.rs:1011", "crates/roko-dreams/src/runner.rs::merge_knowledge_group"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -q 'shared_tag_count(&entries\\[index\\], &entries\\[candidate\\]) < 2' crates/roko-dreams/src/runner.rs && grep -rqw 'fn consolidation_does_not_merge_unrelated_entries_sharing_tags' crates/roko-dreams/ && cargo test -p roko-dreams consolidation_does_not_merge_unrelated_entries_sharing_tags"
+++

The merge step links same-kind, non-frozen entries when they share at least two tags (`runner.rs:990`, `shared_tag_count` at `:1368`) and fuses each connected component of three or more into one `dream_consolidated_*` entry: member texts joined with blank lines, mean confidence, promoted tier.
Tags alone (often provenance tags such as a source name) decide the merge, with no semantic similarity or contradiction check, so unrelated rules become one promoted blob.
Fix: merge on a provenance-free semantic key, keep the originals with provenance links, and summarise instead of concatenating.

2026-12-22 sweep: unchanged at 0fce7fe60; the merge test is now at runner.rs:1011, shared_tag_count at :1392 and merge_knowledge_group at :1408. The [[verify]] command cannot run: its trailing note in parentheses is part of the command, so bash stops with a syntax error before any step runs, and its cargo filter names a test that does not exist yet without a guard.
