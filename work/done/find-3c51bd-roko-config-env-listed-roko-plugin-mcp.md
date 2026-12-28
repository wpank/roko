+++
id = "find-3c51bd"
kind = "finding"
title = "roko config env listed ROKO_PLUGIN_MCP_TOKEN, which nothing reads, and the env registry test never failed on a registered variable that nothing reads"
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
source = "audit orphans ORPH-40 (refactor round 3, 2026-12-22)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/orphans.md#ORPH-40"
anchors = ["crates/roko-core/src/config/env_registry.rs::env_registry"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -q ROKO_PLUGIN_MCP_TOKEN crates/roko-core/src/config/env_registry.rs && grep -qw 'fn every_registered_variable_is_read_somewhere' crates/roko-core/src/config/env_registry.rs && cargo test -p roko-core --lib env_registry"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T18:11:25Z"
commit = "cb98eef18"
by = "agent:refactor-2026-12-09 r3-orphans-core"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "cb98eef18 on work/r3-orphans-core deletes the ROKO_PLUGIN_MCP_TOKEN EnvVarSpec (nothing reads or sets it since 78d6a68f5) and adds every_registered_variable_is_read_somewhere, which fails on a registered name no production code holds as a string (a TestOnly name: no test), sharing workspace_sources and code_text with the forward test: 1 file, +99/-25. Red first: with the entry put back the new test failed naming exactly ROKO_PLUGIN_MCP_TOKEN; green without it. ROKO_MCP_CONFIG must go with ORPH-05's deletion of roko-agent process/mcp.rs. Checks on 2e861004f: rcargo check --workspace --all-targets 0 warnings; rcargo test --no-fail-fast on roko-core, roko-fs, roko-graph, roko-compose, roko-gate, roko-runtime, roko-std, roko-conductor, roko-serve, roko-agent and roko-cli: 12140 passed, 0 failed, 60 ignored (lib roko-core 1914, roko-graph 477, roko-gate 579, roko-cli 3644, roko-serve 953; layout_ratchet passes); rcargo clippy --workspace --no-deps -D warnings clean; roko-layer-check clean; nightly fmt."
+++

## Problem

`roko config env` lists `ROKO_PLUGIN_MCP_TOKEN` ("on a CLI agent, the bearer token of the plugin MCP server it
may call"), which nothing reads or sets since 78d6a68f5 (round 2) deleted the test-only CLI invocation builder
(audit ORPH-40). The registry test `registry_covers_every_variable_roko_reads` fails on a variable roko reads that
is not registered, but not on a registered variable nothing reads, so each deleted reader can leave an entry behind
silently.

## Why it matters

The env list documents a variable that does nothing, here a secret one, and nothing stops the next such entry.

## Where

`crates/roko-core/src/config/env_registry.rs`: the `ROKO_PLUGIN_MCP_TOKEN` spec, `secret_vars_are_marked`, and the
coverage test.

## Current state

A scan of the production source (comments stripped, test items dropped) finds every other non-family name as a
string literal; the three test-only names (`ROKO_TEST_OLLAMA`, `ROKO_TEST_REPO_ROOT`, `ROKO_TEST_RPC_URL`) are read
in test code. `ROKO_MCP_CONFIG` is still read, by `crates/roko-agent/src/process/mcp.rs`, which ORPH-05 (another
worker) deletes: its entry must go in the same merge, or the new reverse check fails.

## Plan

Delete the `ROKO_PLUGIN_MCP_TOKEN` entry. Add `every_registered_variable_is_read_somewhere`: every registered name
that is not a family appears as a string in production code (a test-only name: in test code), sharing the scan
`registry_covers_every_variable_roko_reads` uses.

## Done when

The `[[verify]]` passes.

## Notes

Audit: tmp/refactor-2026-12-09/r3/audit/orphans.md ORPH-40 (refactor round 3).
