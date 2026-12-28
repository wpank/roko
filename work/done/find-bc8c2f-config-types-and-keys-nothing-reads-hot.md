+++
id = "find-bc8c2f"
kind = "finding"
title = "Config types and keys nothing reads: hot_reload's ReloadPolicy, ConfigReloadRequest and ConfigWatchCallback, two [learning.knowledge] keys, and the removed conductor watchers' sections and keys"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["roko-core/config"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "2e861004f"
source = "audit orphans ORPH-42 (refactor round 3, 2026-12-22)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/orphans.md#ORPH-42"
anchors = ["crates/roko-core/src/config/hot_reload.rs", "crates/roko-core/src/config/learning.rs::KnowledgeProgressionConfig", "crates/roko-core/src/config/schema.rs::WatcherThresholds", "crates/roko-cli/src/graph_task_dispatch/inert_settings.rs::graph_engine_inert_settings"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -qE 'ReloadPolicy|ConfigReloadRequest|ConfigWatchCallback|fn touch_changed' crates/roko-core/src/config/hot_reload.rs && ! grep -qE 'consolidated_age_days|demotion_balance_threshold' crates/roko-core/src/config/learning.rs roko.toml && ! grep -qE 'struct (ContextWindowPressureConfig|CostOverrunConfig|ReviewLoopConfig|SpecDriftConfig|StuckPatternConfig|TimeOverrunConfig|WorktreeCountConfig)' crates/roko-core/src/config/schema.rs && grep -qw 'fn removed_knowledge_and_watcher_keys_still_load_and_are_reported' crates/roko-core/src/config/loader.rs && cargo test -p roko-core --lib removed_knowledge_and_watcher_keys_still_load_and_are_reported"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T18:11:27Z"
commit = "ceeee998d"
by = "agent:refactor-2026-12-09 r3-orphans-core"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "ceeee998d on work/r3-orphans-core deletes hot_reload's ConfigWatchCallback, ConfigReloadRequest, ReloadPolicy and touch_changed, and moves learning.knowledge.consolidated_age_days and demotion_balance_threshold, the seven removed watchers' [conductor.watchers.*] sections (the audit listed six) and the three context-window [conductor] keys to REMOVED_CONFIG_KEYS, deleting their fields, structs, sentinels and roko-cli's inert-setting entries: 13 files, +188/-398. removed_knowledge_and_watcher_keys_still_load_and_are_reported covers all twelve keys. Proof: rg -w found no reader of any outside its definition, the sentinel and inert_settings. Checks on 2e861004f: rcargo check --workspace --all-targets 0 warnings; rcargo test --no-fail-fast on roko-core, roko-fs, roko-graph, roko-compose, roko-gate, roko-runtime, roko-std, roko-conductor, roko-serve, roko-agent and roko-cli: 12140 passed, 0 failed, 60 ignored (lib roko-core 1914, roko-graph 477, roko-gate 579, roko-cli 3644, roko-serve 953; layout_ratchet passes); rcargo clippy --workspace --no-deps -D warnings clean; roko-layer-check clean; nightly fmt."
+++

## Problem

Config types and keys that nothing reads (audit ORPH-42):

- `crates/roko-core/src/config/hot_reload.rs`: `ConfigWatchCallback` (also ORPH-61: no implementation),
  `ConfigReloadRequest`, `ReloadPolicy` and `ConfigFreshness::touch_changed` appear nowhere outside the file. Serve's
  config route uses `config_diff`, `apply_hot_reload` and the journal functions.
- `[learning.knowledge] consolidated_age_days` and `demotion_balance_threshold`
  (`crates/roko-core/src/config/learning.rs`): `PromotionRule` reads only `transient_confirmations` and
  `working_contexts`; nothing reads these two.
- The seven `[conductor.watchers.*]` sections of the watchers round 2 deleted (find-06bbc6, find-a2f66a):
  `context_window_pressure`, `cost_overrun`, `review_loop`, `spec_drift`, `stuck_pattern`, `time_overrun` and
  `worktree_count` (the audit listed six), with their seven config structs, and the three `[conductor]` keys of the
  same removed watcher, `context_window_small_tokens`, `context_window_opus_tokens` and
  `context_pressure_lookback`. Their only reader is `graph_engine_inert_settings`, which warns that they do nothing.

## Why it matters

About 250 lines of typed fields, defaults, sentinels and docs for settings that do nothing.

## Where

`crates/roko-core/src/config/{hot_reload.rs, learning.rs, schema.rs, mod.rs, loader.rs}`,
`crates/roko-cli/src/graph_task_dispatch/inert_settings.rs`, `roko.toml`, and the docs/v3 config and conductor pages.

## Current state

The structs deny unknown fields, so the keys go through `REMOVED_CONFIG_KEYS` rather than a plain delete: an old
roko.toml that sets one still loads, with a warning that says why it went, and `roko config validate` reports it
as removed, where before `plan run` and `roko config validate` reported it as inert.

## Plan

Delete the four hot_reload items. Move the two knowledge keys, the seven watcher sections and the three conductor
keys to `REMOVED_CONFIG_KEYS`, delete their fields, structs, defaults and sentinels, and drop their inert-setting
entries.

## Done when

The `[[verify]]` passes: `removed_knowledge_and_watcher_keys_still_load_and_are_reported` loads a config that sets
all of them, strict parse included, each reported as removed and the live keys beside them kept.

## Notes

Audit: tmp/refactor-2026-12-09/r3/audit/orphans.md ORPH-42 (refactor round 3).
