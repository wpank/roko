+++
id = "find-8208c3"
kind = "finding"
title = "Eleven [timeouts] keys only Runner-v2 read did nothing, and an old roko.toml that sets one is not told"
status = "done"
triage = "verified"
severity = "p2"
goal = "tooling"
size = "S"
subsystem = ["roko-core/config"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "2e861004f"
source = "audit orphans ORPH-41 (refactor round 3, 2026-12-22)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/orphans.md#ORPH-41"
anchors = ["crates/roko-core/src/config/timeouts.rs::TimeoutConfig", "crates/roko-core/src/config/loader.rs::REMOVED_CONFIG_KEYS", "roko.toml"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -qE '\\b(hard_run_secs|task_attempt_secs|gate_effect_secs|agent_silence_secs|scheduler_no_progress_secs|dream_consolidation_secs|workspace_lock_secs|post_run_cleanup_secs|acp_request_ms|graph_node_secs|lost_effect_secs)\\b' crates/roko-core/src/config/timeouts.rs roko.toml && grep -qw 'fn removed_timeout_keys_still_load_and_are_reported' crates/roko-core/src/config/loader.rs && cargo test -p roko-core --lib removed_timeout_keys_still_load_and_are_reported"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T18:11:26Z"
commit = "9ea0a1d24"
by = "agent:refactor-2026-12-09 r3-orphans-core"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "9ea0a1d24 on work/r3-orphans-core moves the eleven [timeouts] keys only Runner-v2 read to REMOVED_CONFIG_KEYS with reasons, deletes their fields, defaults, accessors and tests, drops them from roko.toml, twelve plan and demo configs and the schema sentinel, and lists them in the docs/v3 removed-keys table: 16 files, +121/-243. removed_timeout_keys_still_load_and_are_reported loads a file setting all eleven (strict parse too), each reported as removed, live keys kept. Proof of no reader: rg -w on each field and accessor over crates, apps, tests and chain found none outside timeouts.rs and loader fixtures. Checks on 2e861004f: rcargo check --workspace --all-targets 0 warnings; rcargo test --no-fail-fast on roko-core, roko-fs, roko-graph, roko-compose, roko-gate, roko-runtime, roko-std, roko-conductor, roko-serve, roko-agent and roko-cli: 12140 passed, 0 failed, 60 ignored (lib roko-core 1914, roko-graph 477, roko-gate 579, roko-cli 3644, roko-serve 953; layout_ratchet passes); rcargo clippy --workspace --no-deps -D warnings clean; roko-layer-check clean; nightly fmt."
+++

## Problem

Eleven `[timeouts]` keys do nothing (audit ORPH-41): `hard_run_secs`, `task_attempt_secs`, `gate_effect_secs`,
`agent_silence_secs`, `scheduler_no_progress_secs`, `dream_consolidation_secs`, `workspace_lock_secs`,
`post_run_cleanup_secs`, `acp_request_ms`, `graph_node_secs` and `lost_effect_secs`
(`crates/roko-core/src/config/timeouts.rs`). Only Runner-v2, deleted on 2026-09-06, ever read them. No production
code reads the fields or calls their accessors (`hard_run()` … `lost_effect()`, and `tool_execution_ms_val()`);
loader.rs only sets five of them in its schema sentinel. Someone who sets `task_attempt_secs = 600` expects a
per-attempt cap, gets none, and is not told. roko's own roko.toml and ten demo configs set some of them.

## Why it matters

A setting that silently does nothing misleads whoever tunes roko. `TimeoutConfig` denies unknown fields, so the
keys cannot simply be deleted: an old roko.toml would stop loading.

## Where

`crates/roko-core/src/config/timeouts.rs`, `crates/roko-core/src/config/loader.rs` (`REMOVED_CONFIG_KEYS`, the
schema sentinel, the full-config fixture), `roko.toml`, the demo roko.toml files under `plans/demos/` and `demo/`,
and docs/v3/depth/21-config/01-schema-sections.md ("Removed keys").

## Current state

The live keys (`agent_dispatch_secs`, the three gate steps, `llm_call_secs`, `http_request_secs`,
`health_check_secs`, `plan_total_secs`, `tool_execution_ms`, `tool_execution_max_ms`) are untouched.

## Plan

Move the eleven keys to `REMOVED_CONFIG_KEYS`, each with why it went (the find-7356b9 mechanism: an old file loads,
the key is dropped with a warning, `roko config validate` reports it, `roko config set` refuses it). Delete the
fields, defaults and accessors and their tests, and drop the keys from the repo's configs.

## Done when

The `[[verify]]` passes: `removed_timeout_keys_still_load_and_are_reported` loads a config setting all eleven,
strict parse included, with each reported as removed and the live keys beside them kept.

## Notes

Audit: tmp/refactor-2026-12-09/r3/audit/orphans.md ORPH-41 (refactor round 3).
