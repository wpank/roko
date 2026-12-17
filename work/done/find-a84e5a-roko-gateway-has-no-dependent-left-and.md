+++
id = "find-a84e5a"
kind = "finding"
title = "roko-gateway has no dependent left, and serve's ServerEvent::Inference* variants and AgentCapability::Inference outlive the routes find-83dd18 removed"
status = "done"
triage = "verified"
severity = "p3"
goal = "core"
size = "M"
subsystem = ["roko-gateway"]
created = 2026-12-17
updated = 2026-12-17
last_verified = 2026-12-17
last_verified_rev = "7923929a9"
source = "find-b54aa9 split (refactor round 2, R2-16, 2026-12-17)"
discovered_from = "find-b54aa9"
anchors = ["crates/roko-gateway/src/lib.rs", "crates/roko-serve/src/events.rs"]
links = { depends_on = [], blocks = [], related = ["find-b54aa9", "find-83dd18"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rq 'ServerEvent::Inference' crates/roko-serve/src"

[[verify]]
command = "! test -e crates/roko-gateway && ! grep -q 'roko-gateway' Cargo.toml && grep -rqw 'fn stored_tokens_that_name_inference_still_load' crates/roko-serve/src && cargo test -p roko-serve --lib stored_tokens_that_name_inference_still_load"

[closed]
at = 2026-12-17
at_ts = "2026-12-17T16:33:01Z"
commit = "7923929a9"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "M"
claimed_at = "2026-12-17T15:42:47Z"
forced = false
evidence = "crates/roko-gateway deleted from the workspace (Cargo.toml, Cargo.lock) with docker's placeholder gateway image; serve's ServerEvent::Inference* variants and AgentCapability::Inference removed, stored agent and relay tokens naming Inference load through stored_capabilities without it (routes/auth.rs; test stored_tokens_that_name_inference_still_load passes); docs rows, layer lists, 24-AUTH and 20-GATEWAY updated. rcargo test -p roko-serve green, check --workspace --all-targets clean, Docs Lint link and member-README checks pass; both verify commands pass."
+++

## Problem

`crates/roko-gateway` has no dependent: no workspace crate's `Cargo.toml` names it since find-83dd18 removed serve's
`/api/inference/*`, `/api/gateway/*` and `/api/rate-limits` routes (refactor round 2, 2026-12-16), and its own
`gateway_routes` router was never mounted (audit SERVE-07). Two leftovers went with the routes: roko-serve's
`ServerEvent::InferenceStarted/Completed/Failed` (`crates/roko-serve/src/events.rs`) are no longer published, and
`AgentCapability::Inference`, which agent tokens persist, authorizes no route.

## Why it matters

A workspace member that nothing builds against still costs CI time, docs rows and the next reader's attention, and
the unpublished event variants and the capability look live. find-b54aa9 split it off: Will's decision there ("keep
both") covers `/api/meta/agents` and `/api/team` only.

## Where

`crates/roko-gateway/` (the crate and its README), the workspace `Cargo.toml` members, `docs/README.md`'s crate
row, `crates/roko-serve/src/events.rs` (the three `ServerEvent::Inference*` variants and their mapping around
line 1204), `AgentCapability::Inference` (agent tokens persist it: keep it readable on load).

## Plan

SERVE-07's open choice (`tmp/refactor-2026-12-09/audit/serve.md`): park roko-gateway behind a feature (decision
9201's pattern) or delete it. Either way drop the three unpublished `ServerEvent::Inference*` variants, and make
`AgentCapability::Inference` a value that still deserializes from a stored token but grants nothing (or remove it
with a serde alias), with a test that an old token still loads.

## Done when

No default-build crate depends on roko-gateway or it is gone; `rg -n 'ServerEvent::Inference' crates/roko-serve/src`
is empty; the token-load test passes.
