+++
id = "bug-55f868"
kind = "bug"
title = "[resources] log_rotation_max_mb is documented config that no appender reads: every .roko JSONL appender rotates at the built-in 100 MB"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["roko-fs/log_rotation"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "4f7b82cd8"
source = "tmp/refactor-2026-12-09/r4/audit/performance.md#PERF-11"
discovered_from = "audit:r4/performance.md PERF-11"
anchors = ["crates/roko-core/src/config/schema.rs::ResourcesConfig", "crates/roko-fs/src/log_rotation.rs::append_jsonl_line_sync"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -q 'pub log_rotation_max_mb' crates/roko-core/src/config/schema.rs && grep -q '\"resources.log_rotation_max_mb\"' crates/roko-core/src/config/loader.rs && cargo test -p roko-core --lib unread_keys_removed_from_the_schema_still_load_and_are_reported"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T20:10:31Z"
commit = "2530a4d03"
forced = false
evidence = "2530a4d03: [resources] log_rotation_max_mb is removed from ResourcesConfig, its doc example, the repository roko.toml and docs/v3 (13-TELEMETRY, cost-normalization); roko_fs::log_rotation::ROTATE_AT_MB (100) is what every appender passes (roko-cli runner/persist.rs x2 and plan_authoring.rs, roko-learn costs_log.rs, episode_logger.rs, feedback_service.rs x3, runtime_feedback/persistence.rs x2, roko-neuro episode_completion.rs) and what roko doctor disk reports against (its JSON field keeps its name). The key is in REMOVED_CONFIG_KEYS: an old roko.toml that sets it loads with a removal warning and roko config set refuses it. Red first: unread_keys_removed_from_the_schema_still_load_and_are_reported, given log_rotation_max_mb = 50, did not report it as removed; it passes now. roko-core lib 1919, roko-cli lib (doctor disk test now uses a sparse file of the rotation size) pass."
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
