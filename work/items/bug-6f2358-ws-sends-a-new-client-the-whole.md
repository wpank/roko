+++
id = "bug-6f2358"
kind = "bug"
title = "/ws sends a new client the whole backlog before it subscribes, so an event published while the backlog is sent never reaches that client"
status = "open"
triage = "verified"
severity = "p2"
goal = "visibility"
size = "S"
subsystem = ["roko-serve/ws"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "552af8dad"
source = "audit async-concurrency ASYNC-03 (refactor round 3, 2026-12-22)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/async-concurrency.md#ASYNC-03"
anchors = ["crates/roko-serve/src/routes/ws.rs::handle_ws", "crates/roko-runtime/src/event_bus.rs::EventBus::subscribe_from", "crates/roko-serve/src/event_bus.rs::EventBus::subscribe_from"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn ws_event_published_while_the_backlog_is_sent_arrives_once' crates/roko-serve/tests && cargo test -p roko-serve --test api_integration ws_event_published_while_the_backlog_is_sent_arrives_once"
+++

## Problem

`/ws` (`routes/ws.rs::handle_ws`) took the backlog with `event_bus.replay_from(0)`, sent it frame by frame (each
`sink.send` awaits the socket), and only then called `event_bus.subscribe()`. Every event published between the
backlog read and the subscribe was lost for that client: on a slow client the window is the whole backlog send.
A `run_completed`, `plan_completed` or `error` published in it never reached the dashboard, which showed the run
running until a reload. The `cursor` replay of a subscribe message replayed from the ring while live events were
still queued on the receiver, so those were sent twice.

Red on 552af8dad: `api_integration::ws_event_published_while_the_backlog_is_sent_arrives_once` publishes 8 MiB of
backlog, reads the first frame through small socket buffers, publishes a marker: "the event published while the
server sent the backlog never came (1024 of 1024 backlog frames read)".

## Why it matters

`/ws` is how the portal follows a run; reconnecting during a run is common. Audit ASYNC-03 (p2) of the round-3 async
audit; the SSE handler already used an atomic subscribe (`StateHub::subscribe_events_from`).

## Where

- `crates/roko-runtime/src/event_bus.rs::EventBus::subscribe_from`: the retained events from a seq and a live
  receiver taken under the ring lock, with the next seq.
- `crates/roko-serve/src/event_bus.rs::EventBus::subscribe_from`: serve's wrapper.
- `crates/roko-serve/src/routes/ws.rs::handle_ws`: subscribes with the backlog, and skips live envelopes below a
  floor that every replay (backlog, cursor, resume) raises.

## Current state

Fixed on `work/r3-event-hub`, with the emit order fix of the bus (the ASYNC-04 item) it relies on: emit assigns,
records and broadcasts under the ring lock, so a subscriber installed under it gets each event once.

## Plan

Done as above.

## Done when

`ws_event_published_while_the_backlog_is_sent_arrives_once` passes: the marker arrives once, after all 1024 backlog
frames, and the next live event follows it with no repeat.

## Notes

The WS frame shapes are unchanged (contract).
