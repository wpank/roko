+++
id = "gap-cb14f0"
kind = "gap"
title = "neuro/knowledge-confirmations.jsonl grows for good: its appender takes the store's lock, not the log's, and four readers read the whole live file, so retention cannot rotate it yet"
status = "open"
triage = "unverified"
severity = "p3"
goal = "tooling"
size = "M"
subsystem = ["roko-neuro/knowledge_store"]
created = 2026-12-31
updated = 2026-12-31
source = "gap-e35f2b (round 4 wave 3) plan step 3; audit r4/performance.md PERF-12"
discovered_from = "agent:r4-retention-table (gap-e35f2b)"
anchors = ["crates/roko-neuro/src/knowledge_store/mod.rs::append_rows", "crates/roko-learn/src/runtime_feedback/cfactor_snapshot.rs::compute_cfactor_snapshot", "crates/roko-fs/src/retention.rs::retention_policies"]
links = { depends_on = [], blocks = [], related = ["gap-e35f2b"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn a_confirmation_appended_during_a_rotation_is_kept' crates/roko-neuro/src/ && cargo test -p roko-neuro --lib a_confirmation_appended_during_a_rotation_is_kept"
+++

## Problem

`.roko/neuro/knowledge-confirmations.jsonl` grows for good (5.6 MB, 14,309 lines in the r4 audit's workspace), and
the retention table (`crates/roko-fs/src/retention.rs`, gap-e35f2b) cannot bound it yet:

- **Its appender does not take the log's own lock.** `KnowledgeStore::append_confirmations` appends through
  `append_rows` (`crates/roko-neuro/src/knowledge_store/mod.rs`) under the store's write guard, which locks
  `knowledge.jsonl.lock`, not `knowledge-confirmations.jsonl.lock`. A rotation through
  `roko_fs::log_rotation::rotate_if_needed_sync` would not wait for an append in progress, and a row appended to
  the handle opened before the rename would land in the archive.
- **Four readers read the whole live file:**
  - the c-factor snapshot (`crates/roko-learn/src/runtime_feedback/cfactor_snapshot.rs`), which uses a 168-hour
    window of it;
  - the dashboard's knowledge snapshot (`crates/roko-cli/src/tui/dashboard_model.rs`,
    `load_knowledge_store_snapshot`), which counts its lines as records;
  - `roko knowledge backup/restore` (`crates/roko-cli/src/commands/knowledge.rs`, `neuro_live_files`);
  - the agent sidecar's backup (`crates/roko-cli/src/agent_serve.rs`).
  A rotation would hide the rotated rows from each.

## Why it matters

Audit PERF-12: the c-factor snapshot reads the whole file on every `roko status --cfactor`, and the file grows with
every knowledge ingest.

## Plan

1. Append confirmations through `roko_fs::log_rotation::append_jsonl_line_sync` (the log's own lock), or rotate
   under the store's write guard.
2. Have each reader above read the generations it needs: the c-factor its window, the backup every generation, the
   dashboard a count that includes the archives.
3. Give it a Rotate entry in the retention table, with the archive age the backup and the c-factor need.

## Done when

The retention table rotates the file, and a test shows a confirmation appended during a rotation is kept and the
c-factor and backup read the same before and after.
