+++
id = "find-bd233f"
kind = "finding"
title = "roko-acp declared a dependency on roko-serve and never used it, so every roko-serve change recompiled the editor-protocol crate"
status = "done"
triage = "verified"
severity = "p3"
goal = "core"
size = "S"
subsystem = ["roko-acp"]
created = 2026-12-10
updated = 2026-12-10
last_verified = 2026-12-10
last_verified_rev = "253671b1b"
source = "audit compose-acp COMP-03 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RE2 (compose)"
anchors = ["crates/roko-acp/Cargo.toml"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -q 'roko-serve' crates/roko-acp/Cargo.toml && ! grep -rq 'roko_serve' crates/roko-acp/src crates/roko-acp/tests && cargo check -p roko-acp --tests"

[closed]
at = 2026-12-10
at_ts = "2026-12-10T20:51:47Z"
commit = "253671b1b"
forced = false
evidence = "253671b1b on work/refactor-compose. crates/roko-acp/Cargo.toml no longer names roko-serve, and no roko-acp source or test used roko_serve; cargo test -p roko-acp --lib build_system_prompt built the lib tests without it (Cargo.lock drops the edge)."
+++

## Problem

`crates/roko-acp/Cargo.toml` declared `roko-serve = { path = "../roko-serve" }`, but no file in roko-acp (src or
tests) names `roko_serve`. The dependency arrived in `39bec0899` (2026-08-05, "status-quo wave 13") and was never
used.

## Why it matters

The editor-protocol crate depended on the whole HTTP control plane (axum, its routes and their dependency tree): a
layering inversion that lengthened every roko-acp build and made each roko-serve change recompile ACP. Audit finding
COMP-03 (tmp/refactor-2026-12-09/audit/compose-acp.md).

## Where

`crates/roko-acp/Cargo.toml`.

## Current state

The line is deleted; roko-acp builds and tests without it.

## Plan

Done as above.

## Done when

The verify passes: the manifest names no roko-serve and roko-acp's test targets build.

## Notes

None.
