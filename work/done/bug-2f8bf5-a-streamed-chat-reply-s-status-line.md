+++
id = "bug-2f8bf5"
kind = "bug"
title = "A streamed chat reply's status line reads $0.0000 and 0 in / 0 out until the reply ends: nothing calls StreamingState::update_usage"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["roko-cli/chat_inline"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "2585e9ae0"
source = "found while doing find-57a76c (refactor round 4, 2026-12-30)"
discovered_from = "item:find-57a76c"
anchors = ["crates/roko-cli/src/inline/primitives/streaming.rs::StreamingState::update_usage", "crates/roko-cli/src/chat_inline/event_loop.rs", "crates/roko-cli/src/chat_inline/dispatch.rs"]
lane = "rust-cold"
links = { depends_on = [], blocks = [], related = ["find-57a76c", "find-7c5e23"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rq 'update_usage(' crates/roko-cli/src/chat_inline/"

[[verify]]
command = "grep -rqw 'fn a_streamed_reply_shows_the_usage_it_has_reported' crates/roko-cli/src && cargo test -p roko-cli --lib a_streamed_reply_shows_the_usage_it_has_reported"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T22:43:16Z"
commit = "2585e9ae0"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "2585e9ae0: the chat loop takes each live event through take_stream_event (chat_inline/event_loop.rs), which prices a TokenUsage event with usage_cost, the cost function a finished turn's usage line uses too, at the model the turn answers with, and calls StreamingState::update_usage; StreamingState keeps the latest tokens in and out and their cost, and shows no spend and no token counts until a report comes; StreamingState::new gets the answering model (answering_model) instead of \"resolving...\". streaming_status_shows_no_usage_before_any_is_reported was red on main (zero spend, 0 in / 0 out); it, streaming_status_shows_the_usage_reported and a_streamed_reply_shows_the_usage_it_has_reported (added as the item's second verify) pass, and so does the full roko-cli suite."
+++

## Problem

While a chat reply streams (`Phase::Streaming`, `crates/roko-cli/src/chat_inline/render.rs`), the bottom line comes
from `StreamingState::render_status` (`crates/roko-cli/src/inline/primitives/streaming.rs`), which prints
`styled::status_bar(cost_usd, token_count, 0, model, None)`: `$0.0000  ·  0 in / 0 out  ·  <model>`.
`token_count` and `cost_usd` start at zero and only `StreamingState::update_usage` changes them, and nothing calls
it (`rg -n 'update_usage\(' crates` finds only its definition). So the line reads zero spend and zero tokens for the
whole reply, however long it runs. The model label is whatever `StreamingState::new` was given: `""` in the chat
event loop, `"resolving..."` or `"decomposing tasks..."` in `chat_inline/dispatch.rs`.

The orphans audit listed `update_usage` as a dead pub item (ORPH-21, Appendix A); find-57a76c kept it, because
deleting it would hard-wire the zeros.

## Why it matters

The one live readout of a reply's cost shows `$0.0000` while the reply spends; the usage line that follows the reply
(`push_usage_line`) is the first true figure.

## Where

`crates/roko-cli/src/chat_inline/event_loop.rs` (where text deltas reach `session.streaming.append` and the turn's
usage arrives), `crates/roko-cli/src/inline/primitives/streaming.rs` (`update_usage`, `render_status`),
`crates/roko-cli/src/chat_inline/dispatch.rs` (`StreamingState::new` labels).

## Plan

Call `update_usage` when a usage or cost event reaches the chat loop mid-reply (or, if none arrives before the reply
ends, drop the cost and token fields from the streaming status line instead of printing zeros), and give
`StreamingState::new` the model that answers. Add a render test that a streamed reply with usage shows it.

## Done when

The `[[verify]]` passes: the chat loop calls `update_usage`.
