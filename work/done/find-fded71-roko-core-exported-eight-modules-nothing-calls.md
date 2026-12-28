+++
id = "find-fded71"
kind = "finding"
title = "roko-core exported eight modules nothing calls (gitops, run_id, secret audit log, derived feeds, tool discovery, execution records, trace finish guard, memory pointers), and tool relevance scoring served only one of them"
status = "done"
triage = "verified"
severity = "p2"
goal = "tooling"
size = "M"
subsystem = ["roko-core"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "e4216df3e"
source = "audit orphans ORPH-03 (refactor round 3, 2026-12-22)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/orphans.md#ORPH-03"
anchors = ["crates/roko-core/src/lib.rs", "crates/roko-core/src/tool/mod.rs", "crates/roko-core/src/secrets/mod.rs", "crates/roko-core/src/feeds/mod.rs"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! test -e crates/roko-core/src/gitops.rs && ! test -e crates/roko-core/src/run_id.rs && ! test -e crates/roko-core/src/secrets/audit.rs && ! test -e crates/roko-core/src/feeds/derived.rs && ! test -e crates/roko-core/src/tool/discovery.rs && ! test -e crates/roko-core/src/tool/execution_record.rs && ! test -e crates/roko-core/src/tool/trace_finish_guard.rs && ! test -e crates/roko-core/src/tool/pointer.rs && ! test -e crates/roko-core/src/tool/relevance.rs && ! grep -rqw -e GitOpsConfig -e RunId -e SecretAuditLog -e DerivedFeedCell -e TraceFinishGuard -e ToolExecutionRecord -e MemoryPointer -e ToolRelevanceScorer crates && cargo test -p roko-core --lib tool"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T16:54:24Z"
commit = "e4216df3e"
by = "agent:refactor-2026-12-09 r3-orphans-core"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "e4216df3e on work/r3-orphans-core deletes roko-core gitops.rs, run_id.rs, secrets/audit.rs, feeds/derived.rs and tool/{discovery,execution_record,trace_finish_guard,pointer}.rs, plus tool/relevance.rs whose one user was discovery.rs, with their tests, declarations, the roko-agent and roko-runtime gitops re-exports, and the docs naming them: 19 files, -2468/+24 lines. Proof of no caller: rg -w on each type name over crates, apps, tests, chain, fuzz, examples, benchmarks, tools and scripts found only definitions, pub use lines and comments; no use roko_core brace import names them; no held item does. rcargo check --workspace --all-targets: 0 warnings; rcargo test -p roko-core --lib: 1924 passed."
+++

## Problem

roko-core exported eight modules that nothing calls (audit ORPH-03): `gitops.rs` (`GitOpsConfig`,
`GitOpsRetryPolicy`, `ConfigDrift`), `run_id.rs` (`RunId`), `secrets/audit.rs` (`SecretAuditLog`, `AuditEntry`,
`AuditAction`), `feeds/derived.rs` (`DerivedFeedCell`, `FeedTransform`), `tool/discovery.rs` (`for_call*`,
`DiscoverySummary`), `tool/execution_record.rs` (`ToolExecutionRecord`, `ToolExecutionEnvelope`),
`tool/trace_finish_guard.rs` (`TraceFinishGuard`) and `tool/pointer.rs` (`MemoryPointer`). `rg -w <name>` over
crates, apps, tests and the chain workspace finds only their definitions, `pub use` lines, comments and the
roko-agent and roko-runtime lifecycle re-exports of the gitops types. `tool/relevance.rs` (`ToolRelevanceScorer`,
`KeywordOverlapScorer`) had one user, `tool/discovery.rs`, so it goes with it.

## Why it matters

roko-core is the kernel crate agents read first. About 2,400 lines of tool-trace, secret-audit, feed and
discovery types that nothing runs make it look larger and more wired than it is (CLAUDE.md rule 1: search before
writing finds them and treats them as live).

## Where

`crates/roko-core/src/{gitops.rs, run_id.rs, secrets/audit.rs, feeds/derived.rs}`,
`crates/roko-core/src/tool/{discovery.rs, execution_record.rs, trace_finish_guard.rs, pointer.rs, relevance.rs}`,
their declarations in `lib.rs`, `secrets/mod.rs`, `feeds/mod.rs`, `tool/mod.rs`; the gitops re-exports in
`crates/roko-agent/src/lifecycle.rs` and `crates/roko-runtime/src/{lifecycle.rs, lib.rs}`.

## Current state

c2ddf0fe9 removed `ToolRegistry`'s call into `tool/discovery.rs`, and 3f3a05bbd deleted roko-runtime's
run_registry.rs, `RunId`'s last user. The other six were dead before round 1. None is serialized to a file any
binary reads (no reader or writer exists), and no held work item names them.

## Plan

Delete the nine files, their `mod`/`pub use` lines, the lifecycle re-exports, the module-doc rows naming them, and
the docs/v3 taxonomy cells that list `ToolRelevanceScorer`.

## Done when

The `[[verify]]` passes: the files are gone, no crate names the types, roko-core builds and its tests pass.

## Notes

Audit: tmp/refactor-2026-12-09/r3/audit/orphans.md ORPH-03 (refactor round 3).
