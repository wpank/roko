+++
id = "bug-11d0a6"
kind = "bug"
title = "roko-runtime EventBus::emit takes its seq outside the ring lock and broadcasts after it, so concurrent emitters put events into the ring and onto subscribers out of seq order"
status = "done"
triage = "verified"
severity = "p3"
goal = "visibility"
size = "S"
subsystem = ["roko-runtime/event_bus"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "15c2dfbfb"
source = "audit async-concurrency ASYNC-04 (refactor round 3, 2026-12-22)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/async-concurrency.md#ASYNC-04"
anchors = ["crates/roko-runtime/src/event_bus.rs::Shared::emit_inner", "crates/roko-runtime/src/event_bus.rs::EventBus::total_emitted"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn concurrent_emitters_keep_seq_order_in_ring_and_broadcast' crates/roko-runtime/src && cargo test -p roko-runtime --lib concurrent_emitters_keep_seq_order_in_ring_and_broadcast"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T14:00:05Z"
commit = "15c2dfbfb"
forced = false
evidence = "15c2dfbfb: Shared::emit_inner (crates/roko-runtime/src/event_bus.rs) reads the seq, pushes the envelope into the ring, broadcasts it (a broadcast send never blocks) and stores the next seq, all under the ring lock, so seq, ring and broadcast order are one; total_emitted reads the stored seq; EventBus::subscribe_from (used by /ws, bug-6f2358) relies on it. Red first on 552af8dad with only the test added: event_bus::tests::concurrent_emitters_keep_seq_order_in_ring_and_broadcast (8 threads x 10,000 events) failed with: the ring holds seq 107 before seq 106. Green: it passes, with subscribe_from_hands_over_from_replay_to_live_without_gap_or_repeat. rcargo test -p roko-runtime: lib 137 passed, 68 integration passed, doctests passed; -p roko-serve: lib 951 passed, 196 integration passed; clippy -p roko-runtime -p roko-serve -p roko-cli --no-deps -D warnings clean; nightly fmt."
+++

## Problem

roko-runtime's `EventBus::emit` (`Shared::emit_inner`) took its `seq` with `fetch_add` before taking the ring lock
and broadcast after releasing it. Two emitters at once could push seq N+1 into the ring before seq N, and send them
in either order. A reader that keeps a high-water mark (`/ws`'s `resume_last_seq`, a `seq < floor` skip like the SSE
handler's) then dropped the late lower seq, and `replay_from` returned a slice out of order, which a gap check reads
as a gap. Serve's `EventBus<ServerEvent>` is shared by every route and background task, so it has concurrent
emitters; the StateHub serialised its own emits under its publish lock.

Red on 552af8dad: `event_bus::tests::concurrent_emitters_keep_seq_order_in_ring_and_broadcast` (8 threads, 10,000
events each): "the ring holds seq 107 before seq 106".

## Why it matters

An occasional lost or misordered event on `/ws` and in replays. Audit ASYNC-04 (p3) of the round-3 async audit; the
atomic subscribe of `/ws` (the ASYNC-03 item) depends on one emit order.

## Where

`crates/roko-runtime/src/event_bus.rs::Shared::emit_inner` and `EventBus::total_emitted`.

## Current state

Fixed on `work/r3-event-hub`: the seq is read, the envelope pushed into the ring and broadcast (a broadcast send
never blocks), and the next seq stored, all under the ring lock; `total_emitted` reads the stored value.

## Plan

Done as above.

## Done when

`concurrent_emitters_keep_seq_order_in_ring_and_broadcast` passes: the ring and a live subscriber see strictly
increasing seqs.

## Notes

The critical section grows by one non-blocking send.
