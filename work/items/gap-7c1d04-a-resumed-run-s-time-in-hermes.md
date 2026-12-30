+++
id = "gap-7c1d04"
kind = "gap"
title = "A resumed run's TIME in Hermes counts only its latest part: the plugin's run card reads none of the earlier parts' run time roko now reports (budget_carried.carried_ms, run_status carried_ms, last_run.carried_ms)"
status = "open"
triage = "verified"
severity = "p3"
goal = "hermes"
size = "S"
subsystem = ["nous/plugin"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
source = "work/r4-resume-time (round 4, 2026-12-30), closing bug-29f52f and gap-2cd0ec on roko's side"
anchors = ["crates/roko-serve/src/routes/runs.rs::run_summary", "crates/roko-core/src/dashboard_snapshot.rs"]
links = { depends_on = [], blocks = [], related = ["bug-29f52f", "gap-2cd0ec", "gap-1ac9eb"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "git -C ../hermes-plugin-roko grep -q 'carried_ms' main -- hermes_plugin_roko/rundata.py"
+++

## Problem

A resumed run's TIME in Hermes counts only its latest part. The design system's §4.8 counts the sum of every part's run
time (each ended part's `run_completed.duration_ms`, plus the running part's time since roko accepted it), and the
terminal and the web count it so since bug-29f52f and gap-2cd0ec (roko `work/r4-resume-time`, 2026-12-30).

roko now reports the earlier parts' run time, the way it reports their spend (`carried_usd`):

- `budget_carried.carried_ms` in the run's own event index (and on `/api/events`), said just before the resumed plan
  starts: what the run's earlier processes ran;
- `carried_ms` in the run summary, so in MCP `run_status`'s reply (added beside `carried_usd`; the reply's shape is
  otherwise unchanged): the most any plan of the run carried;
- `last_run.carried_ms` in `GET /api/plans/{id}`: the parts before the one `last_run.started_at` names;
- each invocation of the run's manifest (`GET /api/runs/{id}/bundle`): `started_at`, `ended_at`, `outcome`,
  `duration_ms` and `index_run_id`, the run id its events are indexed under.

The plugin's run card (`hermes_plugin_roko/rundata.py`) doesn't read any of them:

- While a resume runs, it counts from `last_run.started_at`, the resume's own acceptance.
- Once it ends, `own_ms` sums the `run_completed` spans of the one index it reads, the resume's.

So phase 6's three-part run (bug-29f52f) reads the third part's 25m 43s in Hermes, where the terminal and the web read
39m 34s.

## Why it matters

Goal hermes: TIME, SPENT and CHECKS mean the same on every surface (§4.8). SPENT already adds `carried_usd` in Hermes.

## Where

- `../hermes-plugin-roko/hermes_plugin_roko/rundata.py`: `EventFold` (it folds `budget_carried`), `own_ms`, the live
  clock from `accepted_at`.

## Plan

1. Fold `budget_carried.carried_ms` per plan, as the portal's `lib/runState/spend.ts` does (`carriedMs`).
2. TIME = carried + now − `accepted_at` while the run goes; carried + the run's own `run_completed.duration_ms` once it
   ends. Where an index holds several parts of one process's run (a plan run again within it), take the latest
   part's span, not the sum: `carried_ms` counts only earlier processes.
3. A plugin test with a resumed run's events: TIME is the sum.

## Done when

The `[[verify]]` passes, and a resumed run's TIME in Hermes matches `roko plan status` and the portal.
