+++
id = "bug-2c7ce7"
kind = "bug"
title = "A Claude CLI chat turn ran its own agent loop with no spend limit, so one turn could pass the session's or the day's cap"
status = "done"
triage = "verified"
severity = "p2"
goal = "core"
size = "S"
subsystem = ["roko-cli/chat"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "598045fd3"
source = "audit spend-limits SL-04 (refactor round 3, 2026-12-22)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/spend-limits.md#SL-04"
anchors = ["crates/roko-cli/src/chat_session.rs::turn_agent", "crates/roko-cli/src/chat_session.rs::ChatSpend"]
links = { depends_on = [], blocks = [], related = ["bug-8793bc", "gap-027d52", "bug-219ca7"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn a_chat_turn_gets_the_smallest_cap_left_as_its_spend_limit' crates/roko-cli/ && cargo test -p roko-cli --lib a_chat_turn_gets_the_smallest_cap_left_as_its_spend_limit"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T22:35:27Z"
commit = "598045fd3"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "598045fd3: a Claude CLI chat turn gets --max-budget-usd at SpendLeft::tightest_usd, the smallest of max_turn_usd and what is left of max_session_usd and max_daily_usd: ChatSpend::admit returns it and ChatAgentSession::turn_agent sets it on send_turn and send_turn_streaming; with no cap set there is no flag. claude --help of Claude Code 2.1.282 lists --max-budget-usd for --print runs. a_chat_turn_gets_the_smallest_cap_left_as_its_spend_limit was red on 72adfe066 (no flag) and passes; roko-cli all targets pass; clippy and fmt clean."
+++

## Problem

A Claude CLI chat turn (bare `roko`, `roko agent chat --provider`) runs Claude Code's own agent loop with the
session's tools, bounded only by the session timeout: `ChatAgentSession::build_agent` never set the CLI's spend
limit (audit SL-04). The round 3 spend-ceilings merge (01af26fb8) holds every turn to `max_daily_usd` and the new
`max_session_usd` before it starts and gives `SpendLeft`, but the turn itself could still spend past them.

## Why it matters

With `timeout_ms` raised for long turns, one turn on an Opus-class model can spend tens of dollars past a session
or daily cap the person set.

## Where

`crates/roko-cli/src/chat_session.rs`: `ChatSpend::admit`, `ChatAgentSession::turn_agent`, `send_turn`,
`send_turn_streaming`.

## Current state

Fixed on `work/r3-spend-pricing`, on Will's 2026-12-28 decision: a Claude CLI chat turn gets `--max-budget-usd` =
the smallest cap left of the turn's (`[budget] max_turn_usd`), the session's (`max_session_usd`) and the day's
(`max_daily_usd`), from `SpendLeft::tightest_usd`. With none of them set (the defaults) the turn gets no flag, so a
default user sees no change. `claude --help` (2.1.282) lists `--max-budget-usd` for `--print` runs, which every
chat turn is.

## Plan

Done. Test `a_chat_turn_gets_the_smallest_cap_left_as_its_spend_limit`: red on 72adfe066 (no flag), green after.

## Done when

The `[[verify]]` command passes.

## Notes

The chat's API-provider turns go through `ModelCallService`; they are held to the session and day before each
turn, not inside it (out of this item).
