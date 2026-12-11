+++
id = "find-7d94a4"
kind = "finding"
title = "Nine dependency declarations no source of their crate uses, among them roko-agent-server's roko-learn and roko-runtime's three roko dev-dependencies (XCUT-02, rechecked 2026-12-11)"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["workspace"]
created = 2026-12-11
updated = 2026-12-11
last_verified = 2026-12-11
last_verified_rev = "fa6fe813a"
source = "tmp/refactor-2026-12-09/audit/xcut.md XCUT-02"
discovered_from = "agent:audit-xcut (refactor round 2026-12-09)"
anchors = ["crates/roko-runtime/Cargo.toml", "crates/roko-agent-server/Cargo.toml", "crates/roko-cli/Cargo.toml", "crates/roko-core/Cargo.toml", "crates/roko-gateway/Cargo.toml", "tests/Cargo.toml"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -q '^roko-learn' crates/roko-agent-server/Cargo.toml && ! grep -q '^wasmi' crates/roko-cli/Cargo.toml && ! grep -q '^rand = ' crates/roko-core/Cargo.toml && ! grep -qE '^(roko-compose|roko-learn|roko-gate|http-body-util) ' crates/roko-runtime/Cargo.toml && ! grep -q '^tower' crates/roko-gateway/Cargo.toml && ! grep -q '^async-trait' tests/Cargo.toml && cargo check -p roko-core -p roko-runtime -p roko-gateway -p roko-agent-server -p roko-cli -p roko-tests --all-targets"

[closed]
at = 2026-12-11
at_ts = "2026-12-11T01:51:26Z"
commit = "fa6fe813a"
by = "agent:refactor-2026-12-09 RG4 (xcut)"
executor = "claude-agent"
forced = false
evidence = "fa6fe813a on work/refactor-xcut: the nine unused dependency lines are deleted and Cargo.lock drops the same nine edges. roko-core, roko-runtime, roko-gateway, roko-agent-server and roko-tests build and pass their tests without them; roko-cli's lib and bin tests pass."
+++

## Problem

Nine dependency declarations that no source of their crate uses (rechecked 2026-12-11 against XCUT-02's list;
roko-acp's roko-serve edge was already gone): roko-agent-server's `roko-learn`, roko-cli's `wasmi` (only roko-plugin
uses it), roko-core's `rand` (only comments saying the code avoids it), roko-runtime's dev-dependencies
`roko-compose`, `roko-learn`, `roko-gate` and `http-body-util`, roko-gateway's dev-dependency `tower`, and the
roko-tests dev-dependency `async-trait`.

## Why it matters

`cargo test -p roko-runtime` compiled roko-learn, roko-gate and roko-compose for nothing, and roko-agent-server waited
on roko-learn in every build.

## Where

`crates/roko-agent-server/Cargo.toml`, `crates/roko-cli/Cargo.toml`, `crates/roko-core/Cargo.toml`,
`crates/roko-runtime/Cargo.toml`, `crates/roko-gateway/Cargo.toml`, `tests/Cargo.toml`.

## Current state

Deleted on work/refactor-xcut. Left: roko-demo's dev-dependency `tempfile` (the chain workspace, its own
`chain/Cargo.lock`), roko-serve's unused dev-dependency `roko-graph` and the `otlp` optional deps (XCUT-03).

## Plan

Delete the lines; `cargo check --workspace --all-targets` proves nothing used them.

## Done when

The `[[verify]]` passes.

## Notes

Found by `tmp/refactor-2026-12-09/audit/xcut.md` (XCUT-02).
