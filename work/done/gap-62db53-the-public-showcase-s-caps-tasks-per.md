+++
id = "gap-62db53"
kind = "gap"
title = "The public showcase's caps (tasks per run, run time, runs per session per day, and the dollar and concurrency caps) are configured but nothing reads them, because the showcase has no run path yet (9357, held)"
status = "done"
triage = "verified"
severity = "p2"
goal = "core"
size = "M"
subsystem = ["roko-serve/showcase"]
created = 2026-12-16
updated = 2026-12-16
last_verified = 2026-12-16
last_verified_rev = "3d0e0c31a"
source = "refactor round 2 (R2-7 serve): Will's decision of 2026-12-15 on CORE-16"
discovered_from = "agent:refactor-2026-12-09 CORE-16"
anchors = ["crates/roko-core/src/config/showcase.rs::ShowcaseCapsConfig", "crates/roko-serve/src/routes/showcase/mod.rs::routes"]
links = { depends_on = [], blocks = [], related = ["gap-05c4c0"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qw 'fn showcase_mode_refuses_live_runs_while_nothing_holds_the_caps' crates/roko-serve/src/lib.rs && grep -q 'Task 9357.s live run route enforces all seven' work/items/gap-05c4c0-pk93-showcase-and-deploy-m1-homeostat-view.md && cargo test -p roko-serve --lib showcase_mode_refuses_live_runs_while_nothing_holds_the_caps"

[closed]
at = 2026-12-16
at_ts = "2026-12-16T21:01:04Z"
commit = "3d0e0c31a"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "M"
claimed_at = "2026-12-16T18:24:39Z"
forced = false
evidence = "3d0e0c31a: option 3 (the lead, on Will decision of 2026-12-15): validate_showcase_mode refuses live_enabled = true naming the seven caps and task 9357 (LIVE_SLICES_REFUSAL), and gap-05c4c0 Done-when requires 9357 to enforce each cap and lift the refusal; showcase_mode_refuses_live_runs_while_nothing_holds_the_caps was red and passes; rcargo test -p roko-serve --lib showcase 27 pass"
+++

## Problem

Will decided on 2026-12-15 that the public showcase's caps on tasks per run (`[showcase.caps] max_tasks_per_run`), run
time (`max_run_wall_secs`) and runs per session per day (`runs_per_session_per_day`) are to be enforced in the
showcase's run path (finding CORE-16, `tmp/refactor-2026-12-09/audit/core.md`). Checked at local main 7af3bd6a6
(refactor round 2, R2-7) there is no such run path to enforce them in:

- No code reads any of the seven `[showcase.caps]` keys except `ShowcaseConfig::problems()`
  (`crates/roko-core/src/config/showcase.rs`), which only checks that the dollar caps nest and that
  `max_concurrent_runs` is at least 1. The dollar caps (`per_run_usd`, `daily_usd`, `total_usd`) and the concurrency
  cap hold no more than the three above: CORE-16's "the sibling caps have readers" counted that check.
- `crates/roko-serve/src/routes/showcase/mod.rs` mounts the read views and two admin posts. `POST /api/showcase/runs`
  and the other live actions are in the session allowlist (`showcase/scope.rs`, `LIVE_POSTS`) but have no handler.
  Backlog task 9357 (inside held gap-05c4c0) builds that route, with the ledger (9352) that reserves a run's
  dollars before it starts.
- The deploy config (`docker/showcase.roko.toml`) sets `live_enabled = false` ("F1 is replay only"). In showcase
  mode a run starts only through the admin key on the normal run routes; a passphrase session reaches none of them.

So "enforce the configured caps in the run path" needs either the run path itself (held 9357) or the caps applied to
the admin's runs on the normal routes, which is not what per-session caps mean.

## Why it matters

The showcase is the passphrase-gated public deployment. An operator reading `[showcase.caps]` believes a visitor can
start at most 4 runs a day of at most 10 tasks and 30 minutes, and spend at most the dollar caps; nothing holds any of
it. Today that is safe only because no visitor can start a run at all.

## Where

`crates/roko-core/src/config/showcase.rs` (`ShowcaseCapsConfig`), `crates/roko-serve/src/routes/showcase/`,
`crates/roko-serve/src/showcase/scope.rs`, `crates/roko-serve/src/lib.rs::validate_showcase_mode`, backlog task
`tmp/backlog/2026-10-02-complete-and-wire/9357-la1-capped-run-and-cpu-only-audit-draw.md`.

## Plan

Decide with Will (the R2-7 report proposed the third):

1. Build the live run route now (9357, held), and enforce all seven caps in it: refuse a run past
   `runs_per_session_per_day` or with more than `max_tasks_per_run` tasks, stop it at `max_run_wall_secs`, reserve its
   dollars within the caps.
2. Apply `max_tasks_per_run`, `max_run_wall_secs` and `runs_per_session_per_day` to runs started on the normal routes
   while showcase mode is on.
3. Build nothing yet: add enforcing all seven caps to 9357's Done-when, and make `validate_showcase_mode` refuse
   `live_enabled = true` while no live route exists, so a config cannot claim caps that nothing holds.

## Done when

The chosen option is in place with a test for each cap (a run refused or stopped at the cap with a clear reason), or,
for option 3, 9357's Done-when names the seven caps and serve refuses to start with `live_enabled = true` (a
`validate_showcase_mode` test).
