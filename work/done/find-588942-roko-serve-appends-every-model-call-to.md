+++
id = "find-588942"
kind = "finding"
title = "roko serve appends every model call to .roko/learn/gateway.jsonl through GatewayEventWriter, and nothing has read the file since round 2 deleted the gateway"
status = "done"
triage = "verified"
severity = "p2"
goal = "tooling"
size = "S"
subsystem = ["roko-serve"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "78b81b972"
source = "audit orphans ORPH-22 (refactor round 3, 2026-12-22)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/orphans.md#ORPH-22"
anchors = ["crates/roko-agent/src/model_call_service.rs::ModelCallService", "crates/roko-serve/src/service_factory.rs", "crates/roko-agent/src/lib.rs"]
lane = "rust-cold"
links = { depends_on = [], blocks = [], related = ["gap-cd657c"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test ! -e crates/roko-agent/src/gateway_events.rs && ! grep -rqwE 'GatewayEventWriter|GatewayEvent|with_gateway_event_writer|write_gateway_event' crates/ && ! grep -rq 'learn/gateway.jsonl' crates/roko-cli/src && cargo test -p roko-agent --lib model_call_service"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T18:21:50Z"
commit = "78b81b972"
forced = false
evidence = "78b81b972: deleted roko-agent src/gateway_events.rs (GatewayEvent, GatewayEventWriter, GatewayProjection, AggregateStats), ModelCallService gateway_event_writer, with_gateway_event_writer, write_gateway_event and its four call sites (which failed the model call on an I/O error), roko-serve service_factory.rs wiring, and the learn/gateway.jsonl row of roko-cli FROZEN_RUN_TELEMETRY: 494 lines out of crates/, 1 in. Re-checked at 6cc95ee07: nothing reads .roko/learn/gateway.jsonl since R2-19. Docs: roko-agent README, docs/v3/23-PAYMENTS-ECONOMY.md, docs/v3/20-GATEWAY.md. RokoLayout::gateway_events_path left to gap-cd657c. rcargo check --workspace --all-targets: 0 warnings; rcargo test -p roko-agent (lib 2066, 39 integration binaries), -p roko-serve (lib 957, 15 integration binaries), -p roko-cli (4,423 tests in 80 binaries): 0 failed."
+++

## Problem

`roko serve` appended a `GatewayEvent` to `.roko/learn/gateway.jsonl` on every model call through
`ModelCallService` (`crates/roko-serve/src/service_factory.rs` wired `GatewayEventWriter::for_workdir`;
`crates/roko-agent/src/model_call_service.rs::write_gateway_event` wrote it at four points), and nothing has read
the file since round 2 deleted the gateway and serve's gateway routes, its readers (R2-19) (orphans audit ORPH-22,
refactor round 3). `rg -n 'GatewayProjection|AggregateStats' crates` found only lib.rs's re-export. The writer
returned its I/O error with `?`, so a failed write of the unread file failed the model call. roko-cli's frozen-run
test still listed the file as telemetry "for serve's gateway routes".

## Why it matters

Goal `tooling`: an append-only file that grows without bound in every served workspace, plus a file write and lock
per serve model call, for nothing.

## Where

`crates/roko-agent/src/{gateway_events.rs,lib.rs,model_call_service.rs}`, `crates/roko-serve/src/service_factory.rs`,
`crates/roko-cli/src/graph_execution/plan_runner.rs` (`FROZEN_RUN_TELEMETRY`), `crates/roko-agent/README.md`,
`docs/v3/23-PAYMENTS-ECONOMY.md`, `docs/v3/20-GATEWAY.md`.

## Plan

Delete the writer, its wiring and its call sites, the module, the frozen-run row, and the docs that name it.
Older workspaces keep their file; nothing reads it in any version since R2-19.

## Done when

The `[[verify]]` passes and roko-agent, roko-serve and roko-cli build and test clean.

## Notes

`RokoLayout::gateway_events_path` (roko-core) loses its last caller; it is left to gap-cd657c, since roko-core was
another worker's crate this round.
