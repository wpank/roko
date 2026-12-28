+++
id = "bug-58ec32"
kind = "bug"
title = "roko run's budget admission uses max_plan_usd as a daily cap and guesses a turn's cost at $15/MTok"
status = "done"
triage = "verified"
severity = "p2"
goal = "core"
size = "S"
subsystem = ["roko-cli/run"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "c7cf40b8a"
source = "audit spend-limits SL-01 (refactor round 3, 2026-12-22)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/spend-limits.md#SL-01"
anchors = ["crates/roko-cli/src/commands/run_cmd.rs", "crates/roko-learn/src/spend_ceilings.rs::warn_plan_cap_scope_once"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rn 'check_budget_admission' crates/ && grep -rqw 'fn a_plan_cap_relied_on_for_a_session_or_a_day_is_named_once' crates/roko-learn/src && cargo test -p roko-learn --lib a_plan_cap_relied_on_for_a_session_or_a_day_is_named_once"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T19:29:14Z"
commit = "c7cf40b8a"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "roko run check_budget_admission, its flat 15 USD per MTok guess, its call and its test are deleted (crates/roko-cli/src/run.rs); roko run warns once (warn_plan_cap_scope_once, PlanCapScope::Day) when max_plan_usd is set without max_daily_usd, and an ACP session lists the note in its warnings. Verify: grep finds no check_budget_admission; a_plan_cap_relied_on_for_a_session_or_a_day_is_named_once passes; roko-cli 4420 tests pass."
+++

## Problem

`roko run "<prompt>"` ran `check_budget_admission` before dispatch: it used `max_plan_usd` as a workspace daily cap
(today's priced spend from the live costs log, I/O errors "proceed", unpriced rows $0), ignored `max_daily_usd`, and
refused when a `$15/MTok` guess for an unrelated feature bucket exceeded `max_turn_usd`.

## Why it matters

With `max_plan_usd = 2` and $2 spent today by anything, `roko run "<prompt>"` refused while `roko run plans/<dir>`
ran; the turn guess refused cheap models and admitted expensive ones. The plan run behind `roko run` applies the
real plan, task, turn and daily ceilings anyway. Audit SL-01 (p2); Will's decision 2026-12-28: delete it, its
call and its tests; warn once where an old config relied on `max_plan_usd` as a daily cap.

## Where

`crates/roko-cli/src/run.rs` (deleted `check_budget_admission`), `crates/roko-cli/src/commands/run_cmd.rs` (its
call, now `warn_plan_cap_scope_once(.., PlanCapScope::Day)`), `crates/roko-compose/README.md`.

## Current state

Fixed on `work/r3-spend-ceilings`: the function, its call and its test are gone; `roko run` logs, once, that
`max_plan_usd` caps each plan run only when the config sets it without `max_daily_usd`.
`roko_compose::budget_predictor` has no caller left (find-249e03).

## Plan

Done as above.

## Done when

`rg check_budget_admission crates/` is empty; the old-config note's test passes; the `[[verify]]` passes.

## Notes

A user who relied on `max_plan_usd` as `roko run`'s daily cap should set `max_daily_usd`.
