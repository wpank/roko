+++
id = "bug-7280ac"
kind = "bug"
title = "roko serve writes serve.json before its launch token, so a client can pair the new address with the previous serve's token"
status = "done"
triage = "verified"
severity = "p3"
goal = "visibility"
size = "S"
subsystem = ["roko-serve/endpoint"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "e842ee91a"
source = "audit durability DUR-09 (refactor round 3, 2026-12-22)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/durability.md#DUR-09"
anchors = ["crates/roko-serve/src/endpoint.rs::advertise", "crates/roko-serve/src/lib.rs"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -q 'endpoint::advertise(' crates/roko-serve/src/lib.rs && grep -rqw 'fn a_token_that_cannot_be_written_advertises_nothing' crates/roko-serve/src/ && cargo test -p roko-serve --lib endpoint::tests::"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T18:08:01Z"
commit = "b3500e80b"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "b3500e80b: serve advertises itself through endpoint::advertise (crates/roko-serve/src/endpoint.rs), which writes the launch token first and serve.json and the registry entry last, and advertises nothing when the token cannot be written. Red first: a_token_that_cannot_be_written_advertises_nothing found serve.json written; now neither record is until the way is clear, and then all three are. Checks: cargo test on roko-fs, roko-graph, roko-neuro, roko-learn, roko-daimon, roko-dreams, roko-compose, roko-acp and roko-serve: 4122 passed, 0 failed, 6 ignored (lib, integration and doctests); cargo test -p roko-cli, all 80 test binaries: 4426 passed, 0 failed, 23 ignored (learning_wiring_census 4/4) (serve_lifecycle and smoke among them); clippy -D warnings on the ten crates and nightly fmt clean."
+++

## Problem

Once its listener was up, `roko serve` advertised itself in this order: `serve.json`, then `serve.token`, then its
entry in the machine's registry (`crates/roko-serve/src/lib.rs`, the `advertise_endpoint` block). A client that
follows `serve.json` (Hermes, `roko serve --detach`'s caller, `roko serve link`) could read the new address while
`serve.token` still held the previous serve's token, which a crashed serve leaves behind until cleaned (bug-d63b33),
and get 401s. A token that could not be written still left `serve.json` advertising the server.

## Why it matters

Goal visibility: `serve.json` is the commit point clients follow to reach serve. Found by the round-3 durability
audit (DUR-09).

## Where

- `crates/roko-serve/src/lib.rs`: where serve advertises itself once listening.
- `crates/roko-serve/src/endpoint.rs::write_endpoint`, `write_token`, `write_registry_entry`.

## Current state

At main 6cc95ee07 as described.

## Plan

Move the advertisement into `endpoint::advertise(workdir, endpoint, token, registry)`, which writes the token first
and the records clients follow last; a token that cannot be written advertises nothing, with a warning. All three
files go through `roko_core::io` (DUR-05).

## Done when

With the token's path blocked, `advertise` writes neither `serve.json` nor the registry entry; once clear, it writes
all three. The `[[verify]]` runs the endpoint tests.
