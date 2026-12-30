+++
id = "find-ef7325"
kind = "finding"
title = "episodes.jsonl has three growth controls: EpisodeLogger::compact, which keeps headline episodes and has no production caller, serve's tail-keep and the appenders' size rotation"
status = "open"
triage = "unverified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["roko-serve/retention"]
created = 2026-12-30
updated = 2026-12-30
source = "tmp/refactor-2026-12-09/r4/audit/performance.md#PERF-10"
discovered_from = "audit:r4/performance.md PERF-10"
anchors = ["crates/roko-learn/src/episode_logger.rs::EpisodeLogger", "crates/roko-serve/src/retention.rs::default_retention_policies"]
links = { depends_on = [], blocks = [], related = ["bug-a40f30"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -qE 'EpisodeRetentionPolicy|CompactStats' crates/roko-learn/src/episode_logger.rs && ! test -e crates/roko-core/src/retention.rs && grep -qw 'fn a_rotated_episode_log_still_reads_every_episode' crates/roko-serve/src/retention.rs && cargo test -p roko-serve --lib a_rotated_episode_log_still_reads_every_episode"
+++

## Problem

`.roko/episodes.jsonl` has three growth controls that do not know about each other:

1. `EpisodeLogger::compact` (`crates/roko-learn/src/episode_logger.rs`) with its `EpisodeRetentionPolicy` and
   `CompactStats`: keeps the newest episodes by age and count across every archive generation and never drops
   a `headline` episode. No production code calls it, only its own tests; it alone uses
   `roko_fs::log_rotation::replace_jsonl_generations_sync`, and only it (and a dead
   `ArtifactRetentionPolicy::from_core_policy`) uses `roko_core::retention::RetentionPolicy`.
2. `roko serve`'s retention `TailKeep { entries: 10_000 }`, which rewrote the live file to its newest lines
   (dropping headline episodes with the rest; bug-a40f30 for its locking).
3. The size rotation every episode appender applies (`roko_fs::log_rotation::append_jsonl_line_sync`).

## Why it matters

Dead code with its own policy types and tests, and a documented invariant ("headline episodes are never
pruned") that production never kept. Audit finding PERF-10 (`tmp/refactor-2026-12-09/r4/audit/performance.md`,
p3).

## Plan

Keep the one control production uses, `roko_fs::log_rotation`'s locked size rotation: the appenders rotate at
its size and serve's retention through the same function (bug-a40f30), deleting archive generations older than
a week, the newest kept. Delete `compact`, its policy and stats types, their tests, the generation-replacing
function only it used, and `roko_core::retention`. Episode readers (`EpisodeLogger::read_all`/`read_all_lossy`)
read every generation, so a rotation hides nothing from them; check that with a test.

## Done when

The `[[verify]]` passes.
