+++
id = "bug-dbd58f"
kind = "bug"
title = "every conductor watcher's `cell_id()` is a mangled string (\"LIteration-LLoop-LWatcher\") from a bulk codegen"
status = "done"
triage = "verified"
severity = "p3"
goal = "truth"
size = "S"
subsystem = ["roko-conductor/watchers"]
created = 2026-12-10
updated = 2026-12-15
last_verified = 2026-12-15
last_verified_rev = "612e0eaf0"
source = "audit engine ENG-12 (refactor round 2026-12-09)"
discovered_from = "tmp/refactor-2026-12-09/audit/engine.md"
anchors = ["crates/roko-conductor/src/watchers/ghost_turn.rs"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rqE '\"L[A-Z][a-z]+-L' crates --include='*.rs' && cargo build -p roko-conductor"

[closed]
at = 2026-12-15
at_ts = "2026-12-15T14:05:15Z"
commit = "612e0eaf0"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-15T12:25:46Z"
forced = false
evidence = "612e0eaf0 on work/r2-engine: every surviving watcher's cell_id() returns its kebab-case WATCHER_NAME (the mangled ids of the seven deleted watchers went with them); every_watcher_cell_id_is_its_name pins it. The verify passes: rg for the mangled L-prefixed pattern over crates is empty and roko-conductor builds; rcargo test -p roko-conductor lib 255 passed."
+++

## Problem

`grep -A2 'fn cell_id' crates/roko-conductor/src/watchers/*.rs` shows all 13 with an `L` before each word; introduced by 812fcc234 "feat(core): add Cell supertrait to protocol traits + 40 impls (E20)".

## Why it matters

these ids reach any Cell-level telemetry or registry listing; they read as garbage and no test pins them. Engine audit ENG-12 (`tmp/refactor-2026-12-09/audit/engine.md`).

## Where

crates/roko-conductor/src/watchers/*.rs (`fn cell_id`), e.g. iteration_loop.rs:81, ghost_turn.rs:79, retrieval_precision.rs:85 ("LRetrievalPrecision-LWatcher")

## Current state

Not started: the 2026-12-09 refactor round's engine worker (RD4) did not reach it.

## Plan

return the kebab-case watcher name (`WATCHER_NAME` constant each file already has: e.g. "iteration-loop"), i.e. `fn cell_id(&self) -> &str { WATCHER_NAME }`; grep the other 40 impls from 812fcc234 for the same `"L[A-Z]` pattern (`rg -n '"L[A-Z][a-z]+-L' crates -g '!target'`).

## Done when

The verify passes. The audit's check: `rg -n '"L[A-Z][a-z]+-L' crates -g '!target'` empty.

## Notes

Risk: none.. Existing: none        reverses: none.
