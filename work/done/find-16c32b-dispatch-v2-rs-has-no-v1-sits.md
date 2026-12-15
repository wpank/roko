+++
id = "find-16c32b"
kind = "finding"
title = "dispatch_v2.rs has no v1, sits outside dispatch/, and mixes provider resolution, the agent bridge, CLI classification and pricing; the Dispatcher facade forwards a dozen ModelRouter builders"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "M"
subsystem = ["roko-cli/dispatch"]
created = 2026-12-09
updated = 2026-12-15
last_verified = 2026-12-15
last_verified_rev = "ca111eb0c"
source = "audit cli-runner RUN-13 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RC2 (runner)"
anchors = ["crates/roko-cli/src/dispatch_v2.rs", "crates/roko-cli/src/dispatch/mod.rs::Dispatcher"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test ! -e crates/roko-cli/src/dispatch_v2.rs && ! grep -rqE 'mod dispatch_v2|dispatch_v2::|dispatch_v2\\.rs|DispatcherV2|DispatchV2' crates/ docs/ARCHITECTURE.md && cargo build --workspace"

[closed]
at = 2026-12-15
at_ts = "2026-12-15T14:05:54Z"
commit = "ca111eb0c"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "M"
claimed_at = "2026-12-15T12:25:36Z"
forced = false
evidence = "dispatch_v2.rs moved into dispatch/ as provider.rs (ProviderDispatcher, ProviderDispatchError), cli_provider.rs and pricing.rs; DispatchResult and ToolOutput went to chat_inline/types.rs; the test-only Dispatcher::dispatch and AgentResultBridge are gone; module docs rewritten. The verify passes: no dispatch_v2 path, file or type name in crates/ or ARCHITECTURE.md, and smoke item_01 checks the workspace. Step 2 (the Dispatcher forwarders) was filed as find-cd3998 and done in 237536f7f."
+++

## Problem

There is no `AgentDispatcher` v1 (the older path was runner/agent_stream.rs, deleted with find-4cc978); "v2" makes
readers hunt for one. dispatch_v2.rs sits outside `dispatch/` and holds four jobs: provider resolution
(`ProviderDispatchResolver`, `AgentDispatcherV2` and its one bridge), CLI provider classification
(`CliProviderConfig`, `CliProtocol`), provider-health classification, and pricing (`pricing_snapshot`,
`usage_token_counts`, `price_target_usage`, `fill_usage_cost_from_pricing`, `usage_is_priced`, `api_equiv`, also used
by agent_exec). The `Dispatcher` facade re-exposes about a dozen of `ModelRouter`'s builder methods one for one.

## Why it matters

One large file with four concerns, under a name that implies a predecessor.

## Where

- `crates/roko-cli/src/dispatch_v2.rs`, `crates/roko-cli/src/dispatch/mod.rs`, `crates/roko-cli/src/lib.rs`

## Current state

Open. After find-4cc978/find-b43521 (2026-12-09) it has one bridge; find-30598f (the test-only CLI invocation
builder) should go first.

## Plan

1. Move dispatch_v2.rs into `dispatch/` as `provider.rs` (`ProviderDispatcher`, `ProviderDispatchError`),
   `cli_provider.rs` and `pricing.rs`.
2. Let factory.rs configure the `ModelRouter` directly and drop the forwarding methods.
3. `Dispatcher::dispatch` and its `AgentResultBridge` trait are reached only from dispatch/mod.rs's tests (a stub
   bridge): delete them, or make the Graph path use them.
4. Fix both module docs.

## Done when

The verify passes.

## Notes

- roko-learn's provider_health.rs names `AgentDispatcherV2` in a comment.
- runner/types.rs still holds Runner-v2 types (`RunnerEvent`, lifecycle and attempt projections) used by the
  projection module and its tests; a separate pass.
- Source: tmp/refactor-2026-12-09/audit/cli-runner.md, RUN-13.
- 2026-12-15: the verify greps for the module's paths, file and type names, not for every `dispatch_v2`: a
  dispatch's model-call rows keep `role = "dispatch_v2"` and the `dispatch-v2-` request-id prefix (named constants in
  dispatch/provider.rs), because rows already on disk carry them and readers group cost rows by role; roko-learn's
  census fixture and two parser tests hold such rows.
