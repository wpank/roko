+++
id = "find-efc6bd"
kind = "finding"
title = "roko-demo, a chain-only demo binary, is a default workspace member that compiles alloy \"full\" on every workspace build, and its default --demo-dir no longer exists"
status = "done"
triage = "verified"
severity = "p2"
goal = "core"
size = "S"
subsystem = ["roko-demo"]
created = 2026-12-10
updated = 2026-12-16
last_verified = 2026-12-16
last_verified_rev = "8c1382895"
source = "audit compose-acp COMP-06 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RE2 (compose)"
anchors = ["crates/roko-demo/Cargo.toml", "crates/roko-demo/src/main.rs", "docker/demo.Dockerfile"]
links = { depends_on = [], blocks = [], related = ["spec-c89168"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -q 'demo/demo-old' crates/roko-demo/src/main.rs && cargo tree --workspace -i alloy --depth 0 2>&1 | grep -q 'did not match'"

[closed]
at = 2026-12-16
at_ts = "2026-12-16T19:37:16Z"
commit = "8c1382895"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-16T18:24:29Z"
forced = false
evidence = "roko-demo --demo-dir defaults to demo/demo-old (crates/roko-demo/src/main.rs); default_demo_dir_holds_the_manifest failed red with no manifest at demo/manifest.toml, then passed under rcargo test --manifest-path chain/Cargo.toml -p roko-demo; roko-demo was already out of the default workspace (find-0a8cdb), so cargo tree --workspace -i alloy matches nothing"
+++

## Problem

roko-demo depends on no roko crate; it deploys Solidity contracts to a mirage node and runs chain scenarios. As a
default workspace member, `cargo build/test/clippy --workspace` compile `alloy = { version = "1", features =
["full"] }` although decision 9201 parked chain and `alloy-backend`. Its manifest moved to
`demo/demo-old/manifest.toml`, so `roko-demo list` run from the repo root with the default `--demo-dir demo`
fails; only the Docker image (which copies demo-old to /app/demo) works.

## Why it matters

The largest dependency tree in the workspace is compiled for a demo nobody runs locally (build time, CI minutes,
RUSTSEC exposure through alloy). Audit COMP-06 (tmp/refactor-2026-12-09/audit/compose-acp.md); spec-c89168 records the alloy dependency.

## Where

The workspace `Cargo.toml` members list, `crates/roko-demo/Cargo.toml`, `crates/roko-demo/src/main.rs`
(`--demo-dir` default), `docker/demo.Dockerfile` (`-p roko-demo`).

## Current state

Unchanged. It needs the workspace manifest, which the services worker (RE3) owned in this round.

## Plan

Move roko-demo out of the default workspace (`[workspace] exclude`, or its own `demo/Cargo.toml` workspace) and build
it only in the demo Docker image and a manual CI job; change the default `--demo-dir` to `demo/demo-old` (or move the
manifest back). Do not delete it: chain is parked, not dropped.

## Done when

The verify passes and `docker build -f docker/demo.Dockerfile` still builds.

## Notes

Cargo.lock churn; CI jobs that build `--workspace` lose roko-demo coverage (intended).
