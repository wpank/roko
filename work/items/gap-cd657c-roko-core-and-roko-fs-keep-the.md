+++
id = "gap-cd657c"
kind = "gap"
title = "roko-core and roko-fs keep the accessors, cache scan and env registry entry that the round-3 orphan deletions left without a caller"
status = "open"
triage = "unverified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["roko-fs"]
created = 2026-12-28
updated = 2026-12-28
source = "what ORPH-05, ORPH-22, ORPH-30, ORPH-31 and gap-c332f6 left in roko-core and roko-fs (refactor round 3, 2026-12-28)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/orphans.md#ORPH-30"
anchors = ["crates/roko-core/src/layout.rs::gateway_events_path", "crates/roko-core/src/layout.rs::retrieval_outcomes_path", "crates/roko-core/src/layout.rs::context_tuning_path", "crates/roko-core/src/layout.rs::context_pack_cache_dir", "crates/roko-fs/src/target_cleanup.rs::scan_context_cache", "crates/roko-core/src/config/env_registry.rs:1334", "crates/roko-core/src/config/learning.rs:183"]
lane = "rust-cold"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rqwE 'fn (gateway_events_path|retrieval_outcomes_path|context_tuning_path|context_pack_cache_dir|scan_context_cache)' crates/roko-core/src crates/roko-fs/src && ! grep -rq '\"ROKO_MCP_CONFIG\"' crates/roko-core/src && ! grep -rq 'post-gate-reflections' crates/roko-core/src && cargo test -p roko-fs --lib target_cleanup"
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
