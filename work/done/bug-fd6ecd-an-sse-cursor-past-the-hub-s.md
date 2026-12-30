+++
id = "bug-fd6ecd"
kind = "bug"
title = "An SSE cursor past the hub's head, as an open portal sends after roko serve restarts, got neither replay nor a gap snapshot, so the client kept the old serve's state"
status = "done"
triage = "verified"
severity = "p2"
goal = "visibility"
size = "S"
subsystem = ["roko-serve/sse"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "15b693de9"
source = "audit portal PORTAL-05 (refactor round 4, 2026-12-30)"
discovered_from = "audit:tmp/refactor-2026-12-09/r4/audit/portal.md#PORTAL-05"
anchors = ["crates/roko-serve/src/routes/sse.rs::replay_requires_snapshot", "crates/roko-serve/src/routes/sse.rs::gap_payload"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qw 'fn a_reconnect_from_past_the_head_opens_with_the_current_snapshot' crates/roko-serve/src/routes/sse.rs && grep -qw 'fn a_cursor_past_the_head_requires_a_snapshot' crates/roko-serve/src/routes/sse.rs && cargo test -p roko-serve --lib past_the_head"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T18:30:39Z"
commit = "b1fea6542"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "routes/sse.rs: replay_requires_snapshot skips the snapshot only for a cursor at the hub head; a cursor past it numbers another ring (a restarted serve) and gets the gap frame a cursor the ring no longer holds gets, and gap_payload counts every event of the ring as missed. Red first at c95f4bfc7: a_reconnect_from_past_the_head_opens_with_the_current_snapshot (route test through build_router with lastEventId head+40) read event: keepalive as the first frame and a_cursor_past_the_head_requires_a_snapshot failed; both pass at b1fea6542 with the 12 other SSE tests. At the branch tip: roko-serve full suite 1180 passed, 0 failed (17 binaries); clippy -p roko-serve --no-deps -D warnings clean; nightly fmt --check clean."
+++

## Problem

`GET /api/events` decides between replaying from a client's cursor and sending one gap snapshot in
`replay_requires_snapshot`, whose first line was `if requested_seq >= next_seq { return false; }`. A cursor equal
to the hub's head (`next_seq`) is the normal caught-up case, but a cursor past it numbers another ring's events:
`roko serve` restarted, and numbers its events from 0 again, while a client stayed open. That client reconnects
with `?lastEventId=<old high seq>` (the portal) or `Last-Event-ID` (Hermes' relay); serve replayed nothing, sent no
gap, and streamed live events from its new head, so the client went on folding new events onto the dead serve's
state. With `[serve.auth] enabled = false` (or any session that outlives a restart) an open portal showed the old
serve's plans, tasks and spend until a reload, and lost every event published between the restart and the
reconnect. A gap frame for such a cursor would also have said `missed_events: 0` (`saturating_sub`).

## Why it matters

Goal visibility: the portal's live state must match serve's. The portal already replaces its state on a gap frame
(`sse-client.ts` `handleGapFrame` → `replace`), and Hermes' relay rebuilds every card on one, so the only thing
missing was serve sending it.

## Where

- `crates/roko-serve/src/routes/sse.rs::replay_requires_snapshot`, `gap_payload`, `sse_handler`.
- Clients: `apps/portal/src/api/sse-client.ts` (reconnects with its last id), Hermes' `live_relay.py` (`on_sse`).

## Current state

Re-checked at c95f4bfc7: the `>=` early return was there; no test covered a cursor past the head.

## Plan

`replay_requires_snapshot` returns false only for a cursor at the head and true for one past it, so such a cursor
gets the one gap frame a cursor the ring no longer holds gets. `gap_payload` counts every event of this ring as
missed for such a cursor. A route test opens `/api/events?lastEventId=<head+40>` through the router.

## Done when

- `a_reconnect_from_past_the_head_opens_with_the_current_snapshot` (route test: the stream opens with `event: gap`,
  numbered at the head, holding the current state) and `a_cursor_past_the_head_requires_a_snapshot` pass, and the
  existing replay tests (`reconnect_replays_exact_suffix_without_snapshot`, ...) still do.
- The `[[verify]]` passes.

## Notes

- Source: `tmp/refactor-2026-12-09/r4/audit/portal.md` PORTAL-05 (refactor round 4, 2026-12-30).
- Contract: `GET /api/events` is an external contract (Hermes). A client that sends a cursor past the head now gets a
  gap frame instead of silence; a caught-up client (`== head`) is unchanged.
- An epoch in the event id would tell rings apart even when the new ring has caught up past the old cursor; not
  done here.
