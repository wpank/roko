+++
id = "gap-cd657c"
kind = "gap"
title = "roko-core and roko-fs keep the accessors, cache scan and env registry entry that the round-3 orphan deletions left without a caller"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["roko-fs"]
created = 2026-12-28
updated = 2026-12-29
last_verified = 2026-12-29
last_verified_rev = "a70df3268"
source = "what ORPH-05, ORPH-22, ORPH-30, ORPH-31 and gap-c332f6 left in roko-core and roko-fs (refactor round 3, 2026-12-28)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/orphans.md#ORPH-30"
anchors = ["crates/roko-core/src/layout.rs::gateway_events_path", "crates/roko-core/src/layout.rs::retrieval_outcomes_path", "crates/roko-core/src/layout.rs::context_tuning_path", "crates/roko-core/src/layout.rs::context_pack_cache_dir", "crates/roko-fs/src/target_cleanup.rs::scan_context_cache", "crates/roko-core/src/config/env_registry.rs:1334", "crates/roko-core/src/config/learning.rs:183"]
lane = "rust-cold"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rqwE 'fn (gateway_events_path|retrieval_outcomes_path|context_tuning_path|context_pack_cache_dir|scan_context_cache)' crates/roko-core/src crates/roko-fs/src && ! grep -rq '\"ROKO_MCP_CONFIG\"' crates/roko-core/src && ! grep -rq 'post-gate-reflections' crates/roko-core/src && cargo test -p roko-fs --lib target_cleanup"

[closed]
at = 2026-12-29
at_ts = "2026-12-28T23:02:15Z"
commit = "9bb3598da"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "9999cb36f deleted RokoLayout gateway_events_path, retrieval_outcomes_path, context_tuning_path and context_pack_cache_dir with their layout test, and roko-fs target_cleanup scan_context_cache, the ContextCache candidate kind, the policy budget, the report context_cache_bytes and real_child_entries (only the scan used it); roko cache prune loses --context-budget-mb and the status view its context cache line; learning.rs frozen doc drops post-gate-reflections.json and holdout-state.json; 28-CLI and 07-fast-development follow. 9bb3598da fixes cache_dir own doc. -103 lines (+1 doc). ROKO_MCP_CONFIG was already gone on main (e0f4195b5). Re-checked with rg over crates, apps, tests and docs: no other caller (the loop census reads retrieval-outcomes.jsonl by its own constant). Verify static part passes; cargo test -p roko-fs --lib target_cleanup passes within roko-fs lib 153 passed; roko-core lib 1917 and roko-cli lib 3620 passed (its one failure is the known load flake bug-5c77d6); check --workspace --all-targets 0 warnings."
+++

## Problem

The round-3 deletions in roko-agent, roko-serve, roko-learn and roko-neuro (orphans audit ORPH-05, ORPH-22, ORPH-30,
ORPH-31 and gap-c332f6) left these in roko-core and roko-fs, which another worker owned at the time:

- `RokoLayout::gateway_events_path` (`.roko/learn/gateway.jsonl`): its writer, roko-agent's `GatewayEventWriter`,
  is deleted (ORPH-22).
- `RokoLayout::retrieval_outcomes_path` (`.roko/learn/retrieval-outcomes.jsonl`): its only caller, serve's
  `GET /api/retrieval/stats`, is deleted (gap-c332f6). The loop census reads a leftover file by its own constant.
- `RokoLayout::context_tuning_path` (`.roko/learn/context-tuning.jsonl`): its writer, roko-neuro's
  `log_context_tuning`, is deleted (ORPH-31).
- ORPH-30's third reader: `roko cache prune` still scans `.roko/cache/context-pack-cache`
  (`crates/roko-fs/src/target_cleanup.rs`, `scan_context_cache` and its report field; accessor
  `RokoLayout::context_pack_cache_dir`), which nothing writes since d974a2638 deleted the context-pack cache.
- `ROKO_MCP_CONFIG` in `crates/roko-core/src/config/env_registry.rs`: its only reader was roko-agent's
  `process/mcp.rs::find_mcp_launch`, deleted with ORPH-05, so `roko config env` lists a variable nothing reads.
- `crates/roko-core/src/config/learning.rs` (`frozen`'s doc) lists `post-gate-reflections.json` (deleted with
  gap-c332f6) and `holdout-state.json` (no writer since 0403958e0) as learned state.

## Why it matters

Goal `tooling`: an accessor or registry entry with no caller is the quickest sign of a file nothing reads or writes,
and the layout ratchet keeps counting them.

## Where

`crates/roko-core/src/layout.rs`, `crates/roko-core/src/config/env_registry.rs`, `crates/roko-core/src/config/learning.rs`,
`crates/roko-fs/src/target_cleanup.rs`, and the `roko cache` view in roko-cli if it prints the context-cache row.

## Plan

Delete the three accessors, the context-cache scan with its report field and accessor, and the env registry entry;
fix the `frozen` doc. Check with `rg` that nothing else names them (docs/v3's layout tables included).

## Done when

The `[[verify]]` passes and roko-core, roko-fs and roko-cli build and test clean.
