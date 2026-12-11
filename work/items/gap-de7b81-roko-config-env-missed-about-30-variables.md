+++
id = "gap-de7b81"
kind = "gap"
title = "roko config env missed 27 variables roko reads, secrets among them, listed 10 nothing reads, and nothing kept the env registry whole (XCUT-11)"
status = "open"
triage = "verified"
severity = "p2"
goal = "tooling"
size = "M"
subsystem = ["roko-core/config"]
created = 2026-12-11
updated = 2026-12-11
last_verified = 2026-12-11
source = "tmp/refactor-2026-12-09/audit/xcut.md XCUT-11"
discovered_from = "agent:audit-xcut (refactor round 2026-12-09)"
anchors = ["crates/roko-core/src/config/env_registry.rs::env_registry"]
links = { depends_on = [], blocks = [], related = ["gap-5ee40c", "gap-362b00"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn registry_covers_every_variable_roko_reads' crates/roko-core/src && cargo test -p roko-core --lib registry_covers_every_variable_roko_reads"
+++

## Problem

`roko config env` prints the env registry (`crates/roko-core/src/config/env_registry.rs`), which said it catalogued
every variable roko reads. It missed 27 that production code reads by name or sets on its own child processes,
among them secrets (`ROKO_PLUGIN_MCP_TOKEN`, the `ROKO_SECRET_*` store), and listed 10 that nothing reads
(`ROKO_ACP_LEGACY`, `ROKO_SKIP_PREFLIGHT`, `ROKO_SCRIPTS_DIR`, the three `ROKO_MCP_SCRIPTS_*`, `ROKO_EVIDENCE_BUNDLE`,
`ROKO_FAST_SETTLEMENT_HEADROOM_SECS`, `ROKO_FAST_STARTUP_DEADLINE_SECS`, `ROKO_ATTEST_SIGNING_KEY_HEX`). The chat
platform tokens the audit counted (`DISCORD_TOKEN`, ...) are example `[[platforms]]` config in doc comments: a
platform names its token's variable, so roko reads none of them by name. Its module doc
told authors to "run the source-comparison check", which did not exist, and a blanket `#![allow(dead_code)]` hid
that 17 of its helpers (`resolve_*`, `parse_*_env`, `read_*_env`, `lookup_spec`, `warn_if_deprecated`, ...) had no
caller outside the file.

## Why it matters

Operators get an incomplete and partly false list, and a secret that is not registered is not marked secret.

## Where

`crates/roko-core/src/config/env_registry.rs` (`env_registry`, `print_env_list`), wired to `roko config env` in
`crates/roko-cli/src/commands/config_cmd.rs`.

## Current state

Done on work/refactor-xcut: the missing names are registered with their sensitivity (roko's child-process protocol
names as the new `Stability::Internal`), the dead entries and helpers are deleted, two FAST defaults are corrected
(6 turns, 300 s), and `registry_covers_every_variable_roko_reads` scans the production source under `crates/` for
env reads by name (`env::var`, `env::var_os`, `env!`, `option_env!`, clap `env =`), `"ROKO_…"` names and
`const …_ENV` strings, and fails on an unregistered one. A name read through config at run time is out of its reach.
apps/ (agent-relay's `ROKO_AGENT_RELAY_*`) is not scanned: those binaries are not roko.

## Plan

As above (XCUT-11 in tmp/refactor-2026-12-09/audit/xcut.md).

## Done when

The `[[verify]]` passes.

## Notes

dev.sh and scripts/run_evidence.py still export `ROKO_SKIP_PREFLIGHT` and `ROKO_FAST_SETTLEMENT_HEADROOM_SECS`,
which nothing reads; docs/v3/31-SELF-HOSTING.md still says FAST skips preflight that way.
