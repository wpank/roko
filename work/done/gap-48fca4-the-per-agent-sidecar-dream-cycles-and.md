+++
id = "gap-48fca4"
kind = "gap"
title = "The per-agent sidecar, dream cycles and serve's provider probe make paid model calls that the daily ceiling neither counts nor holds"
status = "done"
triage = "verified"
severity = "p3"
goal = "core"
size = "M"
subsystem = ["roko-agent-server", "roko-dreams", "roko-serve/routes"]
created = 2026-12-28
updated = 2026-12-29
last_verified = 2026-12-29
last_verified_rev = "d7b1b3500"
source = "spend-ceilings worker, refactor round 3 (2026-12-28), found while wiring audit SL-06"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/spend-limits.md#SL-06"
anchors = ["crates/roko-agent-server/src/state.rs::BackendMessageDispatcher", "crates/roko-dreams/src/runner.rs::consolidate_async", "crates/roko-serve/src/routes/providers.rs::test_provider"]
links = { depends_on = [], blocks = [], related = ["bug-219ca7"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn a_spent_day_refuses_a_sidecar_message' crates/roko-agent-server/src && cargo test -p roko-agent-server --lib a_spent_day_refuses_a_sidecar_message && grep -rqw 'fn a_spent_day_skips_a_dream_cycle' crates/roko-dreams/src && cargo test -p roko-dreams --lib a_spent_day_skips_a_dream_cycle"

[closed]
at = 2026-12-29
at_ts = "2026-12-28T23:29:17Z"
commit = "d7b1b3500"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "Sidecar: SidecarSpend (crates/roko-agent-server/src/spend.rs) wraps the attached dispatcher, asks roko_learn::spend_ceilings day before every /message, /stream and relay turn and refuses one the day admits no more of before the agent is called (402), and writes each turn cost row, role sidecar; roko agent serve attaches it. Dreams: DreamRunner::consolidate_async returns DreamSkipped before reading the batch on a spent day, and every review dispatcher (DreamSpend) asks the day per call and writes role dream rows. Probe: test_provider writes a role probe row; whether a spent day refuses it is q-8d9d27. a_spent_day_refuses_a_sidecar_message, a_sidecar_turn_writes_its_cost_row, a_spent_day_skips_a_dream_cycle and a_dream_review_call_writes_its_cost_row pass; rcargo test -p roko-learn, -p roko-dreams, -p roko-agent-server, -p roko-serve all pass; clippy and fmt clean."
+++

## Problem

Three paid paths outside the list Will gave for the daily ceiling (bug-219ca7) still neither count toward
`[budget] max_daily_usd` nor ask it before a model call:

- the per-agent sidecar (`roko agent serve`; `roko agent chat` over HTTP): `BackendMessageDispatcher` sends each
  `/message` and `/stream` turn straight to its `LlmBackend` and writes no cost row;
- dream cycles (`roko knowledge dream run`, serve's dream schedule, ACP's opt-in auto-dream): `DreamRunner`'s review
  agent calls a model and writes no cost row;
- serve's provider probe, `POST /api/providers/{id}/test`: one small live request, no cost row.

## Why it matters

A person who sets `max_daily_usd` expects the workspace's spend to stop at it. These calls are not counted, so
the other paths' admissions cannot see them either, and they run on a spent day.

## Where

`crates/roko-agent-server/src/state.rs` (`BackendMessageDispatcher::dispatch`, `dispatch_streaming`),
`crates/roko-dreams/src/runner.rs` (`DreamRunner::consolidate_async`, `build_dream_review_dispatcher_with_model_caller`),
`crates/roko-serve/src/routes/providers.rs` (`test_provider`).

## Current state

roko-learn's `spend_ceilings` (`DailyCeiling::for_workspace`, `admit_async`, `SpendGuard`) is the one helper the
other paths call; these three do not call it, and their spend reaches no `costs.jsonl` row.

## Plan

Write each call's cost row through `CostsLog` (roles `sidecar`, `dream`, `probe`), and ask the day's ceiling first:
the sidecar refuses the turn with the stop's reason; a dream cycle skips quietly, as distillation does; decide with
Will whether an operator's provider probe should run on a spent day.

## Done when

On a spent day a sidecar `/message` is refused before its backend is called and a dream cycle makes no model call;
their calls on an unspent day write cost rows.

## Notes

Found while wiring SL-06 (work/r3-spend-ceilings). `roko think` makes no model call; `roko bench demo`, `run_once`
and serve's one-shot prompts go through `dispatch_bench_prompt`, which now asks the day.
