+++
id = "bug-982600"
kind = "bug"
title = "A ModelCallService cache hit counts as a fresh router trial and adds cost in the gateway stats"
status = "done"
triage = "verified"
severity = "p3"
goal = "learning"
size = "S"
subsystem = ["roko-learn", "roko-serve"]
created = 2026-10-01
updated = 2026-12-30
last_verified = 2026-10-02
last_verified_rev = "40d55e0b7"
source = "tmp/cybernetic-harness/workstreams/PROGRESS.md"
discovered_from = "bug-c1f6b8"
anchors = ["crates/roko-learn/src/feedback_service.rs", "crates/roko-serve/src/routes/gateway.rs", "crates/roko-agent/src/gateway_events.rs::GatewayEvent::billed_cost_usd"]
lane = "rust-cold"
links = { depends_on = [], blocks = [], related = ["bug-c1f6b8"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "cargo test -p roko-learn --lib cache_hits_are_not_router_trials"
superseded = "2026-12-30: d50c25c82: nothing trains the cascade router from a bare model call, cached or not; the test went with that path"
superseded_by = "d50c25c82"

[closed]
at = 2026-10-02
at_ts = "2026-10-02T01:17:33Z"
by = "coordinator (session 7622b882)"
executor = "claude-agent"
size = "S"
claimed_at = "2026-10-01T22:34:31Z"
forced = false
evidence = "Gate 6f on 9d7b62cbd plus its fixes, re-checked at 41c59176b and merged as 40d55e0b7 (crates and Cargo.lock identical to the gated tree): cargo check --workspace --tests, nightly fmt and clippy -D warnings clean; lib tests pass (roko-cli 3425, roko-core 1985, roko-learn 1233, roko-gate 700); all eight canaries, golden_path_suite, secret_canary and C2 pass; graph_plan_callers and smoke pass; bin 445; scripts/test_run_evidence_graph.py 9/9; all 245 --help pages identical to the pre-split binary once the binary name is normalized; Cargo.lock unchanged. Implemented in this round; the item's notes name the change and its test."
+++

## Problem

FeedbackService observes every ModelCall event, so a cache hit counts as a fresh router trial. Serve's gateway stats route (`stats_by_model`, `routes/gateway.rs:412`) also sums cache hits' cost. The `cache_hit` field bug-c1f6b8 added lets both skip them.

## Plan

Skip cache hits in router learning and in the gateway's cost sums. Add a test named `cache_hits_are_not_router_trials`.

## Done when

- The test passes.

## Notes

- Reported on 2026-10-01 by wk-learn2, working on bug-c1f6b8, during the evening close-out round.
- 2026-10-02 (wk-settle): PARTIAL on work/bug-f9ae3e; cargo verification deferred to the batch check.
  - Gateway cost: the gateway log's `GatewayEvent` already records `cache_hit`, and a cache hit's event repeats the
    cached call's usage. `GatewayEvent::billed_cost_usd` is 0 for a cache hit, and the projection's per-model,
    per-provider, per-caller and total cost sums use it, so serve's `/api/gateway/stats` no longer adds cache hits'
    cost. Test: `cache_hits_add_no_gateway_cost`; `stats_by_model_aggregates_correctly` now expects the cache hit's
    cost left out.
  - Left: router learning. `FeedbackEvent::ModelCall` has no `cache_hit` at `c7560e213`; bug-c1f6b8 adds it in gate
    6d. Once that is on this branch, `FeedbackService::record` skips `observe_model_call` for a cache hit, with the
    test `cache_hits_are_not_router_trials` (this item's verify).
- 2026-10-02 (wk-settle): implemented on work/bug-f9ae3e after merging gate 6d (`a788dfd8d`); cargo verification
  deferred to the batch check. `FeedbackService::record` no longer observes a cache hit on the cascade router (cost
  rows already skip one, bug-c1f6b8). Test: `cache_hits_are_not_router_trials`.
