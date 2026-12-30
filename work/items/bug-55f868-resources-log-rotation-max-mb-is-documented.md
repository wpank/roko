+++
id = "bug-55f868"
kind = "bug"
title = "[resources] log_rotation_max_mb is documented config that no appender reads: every .roko JSONL appender rotates at the built-in 100 MB"
status = "open"
triage = "unverified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["roko-fs/log_rotation"]
created = 2026-12-30
updated = 2026-12-30
source = "tmp/refactor-2026-12-09/r4/audit/performance.md#PERF-11"
discovered_from = "audit:r4/performance.md PERF-11"
anchors = ["crates/roko-core/src/config/schema.rs::ResourcesConfig", "crates/roko-fs/src/log_rotation.rs::append_jsonl_line_sync"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -q 'pub log_rotation_max_mb' crates/roko-core/src/config/schema.rs && grep -q '\"resources.log_rotation_max_mb\"' crates/roko-core/src/config/loader.rs && cargo test -p roko-core --lib unread_keys_removed_from_the_schema_still_load_and_are_reported"
+++

## Problem

`[resources] log_rotation_max_mb` (`crates/roko-core/src/config/schema.rs` `ResourcesConfig`) is documented as
the size at which `.roko/` JSONL logs rotate, and the repository's own `roko.toml` sets it, but no appender
reads a loaded config: every one passes `ResourcesConfig::default().log_rotation_max_mb` (roko-cli
`runner/persist.rs` and `plan_authoring.rs`, roko-learn `costs_log.rs`, `episode_logger.rs`,
`feedback_service.rs`, `runtime_feedback/persistence.rs`, roko-neuro `episode_completion.rs`). Only
`roko doctor disk` read the loaded value, to say which logs are over it. A user who lowers it to bound disk
use still gets 100 MB files.

## Why it matters

A setting that does nothing misleads. Audit finding PERF-11 (`tmp/refactor-2026-12-09/r4/audit/performance.md`,
p3).

## Plan

Remove the key: one constant in `roko_fs::log_rotation` is the size every appender rotates at, and
`roko doctor disk` reports against it. The key goes into the loader's `REMOVED_CONFIG_KEYS`, so an old
roko.toml that sets it still loads, with a warning. Wiring it instead would thread a loaded config into a
dozen appenders across four crates, most of which have none at hand.

## Done when

The `[[verify]]` passes: the schema has no such key, and a config that sets it loads and is told it was
removed.
