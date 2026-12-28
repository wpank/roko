+++
id = "bug-50c19a"
kind = "bug"
title = "Episode distillation runs detached, after the command ends, under no spend ceiling"
status = "done"
triage = "verified"
severity = "p3"
goal = "core"
size = "S"
subsystem = ["roko-neuro/episode_completion"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "c7cf40b8a"
source = "audit spend-limits SL-11 (refactor round 3, 2026-12-22)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/spend-limits.md#SL-11"
anchors = ["crates/roko-neuro/src/episode_completion.rs::distill_episode"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn a_spent_day_skips_distillation_quietly' crates/roko-neuro/src && cargo test -p roko-neuro --lib a_spent_day_skips_distillation_quietly"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T19:29:22Z"
commit = "c7cf40b8a"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "distill_episode asks DailyCeiling::for_workspace before its model call and returns Ok quietly, with a debug log, once the day is spent; its cost row goes through CostsLog. a_spent_day_skips_distillation_quietly was red on 6cc95ee07 (one distiller call) and passes; roko-neuro 258 lib tests pass."
+++

## Problem

Episode distillation runs detached (`spawn_episode_distillation`), after the command ends, on the default model,
and no ceiling counted or stopped it.

## Why it matters

Every captured episode under `distill_ungated` (and every gated one) starts a paid call nobody waits for. Audit
SL-11 (p3); Will's decision 2026-12-28: it goes under the daily ceiling and skips quietly.

## Where

`crates/roko-neuro/src/episode_completion.rs::distill_episode`, the one function every distillation (CLI captures,
ACP, roko serve) goes through before its model call.

## Current state

Fixed on `work/r3-spend-ceilings`: once the day's spend reaches `max_daily_usd`, or is unknown, the distillation is
skipped with a debug line and no error; its cost row goes through the one appender (bug-cc81ce). Red on 6cc95ee07:
the test's distiller ran on a spent day (1 call, expected 0).

## Plan

Done as above.

## Done when

A spent day makes no distillation call; under the ceiling it distils as before; the `[[verify]]` passes.

## Notes

Distilling on the helper model and awaiting the handle in short-lived commands (the audit's other proposals) were
not part of Will's decision.
