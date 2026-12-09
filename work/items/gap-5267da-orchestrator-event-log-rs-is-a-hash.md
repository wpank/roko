+++
id = "gap-5267da"
kind = "gap"
title = "orchestrator/event_log.rs is a hash-chained event log that nothing constructs"
status = "open"
triage = "verified"
severity = "p3"
size = "S"
subsystem = ["roko-cli/orchestrator"]
created = 2026-12-09
updated = 2026-12-09
last_verified = 2026-12-09
source = "tmp/refactor-2026-12-09/audit/cli-plan.md#PLAN-04"
discovered_from = "audit:tmp/refactor-2026-12-09/audit/cli-plan.md"
anchors = ["crates/roko-cli/src/orchestrator/event_log.rs::EventLog"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! test -e crates/roko-cli/src/orchestrator/event_log.rs && ! grep -rqE 'orchestrator::(event_log|EventLog)' crates"
+++

## Problem

`crates/roko-cli/src/orchestrator/event_log.rs` (647 lines) is a hash-chained "integrity" event log
(`EventLog`, `EventEntry`, `EventKind`, `EventLogSnapshot`, `IntegrityError`) that nothing constructs. The live run
event log is `graph_execution/event_log.rs` (`.roko/events.jsonl`).

## Why it matters

It looks like the audit trail but records nothing, and sits beside two live event-log concepts.

## Where

`crates/roko-cli/src/orchestrator/event_log.rs` and its `pub mod`/`pub use` lines in
`crates/roko-cli/src/orchestrator/mod.rs`.

## Plan

Delete the file and its re-export lines.

## Done when

The `[[verify]]` passes: the file is gone and no source names `orchestrator::EventLog`.

## Notes

Found by the 2026-12-09 refactor audit (tmp/refactor-2026-12-09/audit/cli-plan.md, PLAN-04). The outside hits for
`EventLog`/`EventKind` (roko-gateway's error variant, notify's `EventKind`) are unrelated types.
