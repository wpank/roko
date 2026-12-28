+++
id = "bug-7280ac"
kind = "bug"
title = "roko serve writes serve.json before its launch token, so a client can pair the new address with the previous serve's token"
status = "open"
triage = "verified"
severity = "p3"
goal = "visibility"
size = "S"
subsystem = ["roko-serve/endpoint"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
source = "audit durability DUR-09 (refactor round 3, 2026-12-22)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/durability.md#DUR-09"
anchors = ["crates/roko-serve/src/endpoint.rs::advertise", "crates/roko-serve/src/lib.rs"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -q 'endpoint::advertise(' crates/roko-serve/src/lib.rs && grep -rqw 'fn a_token_that_cannot_be_written_advertises_nothing' crates/roko-serve/src/ && cargo test -p roko-serve --lib endpoint::tests::"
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
