+++
id = "gap-e35f2b"
kind = "gap"
title = "Most .roko/ stores have no retention, and the retention there is runs only under roko serve: one retention table in roko-fs, applied by serve's tick and roko cache prune, covering per-run directories and the unbounded learn logs"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "M"
subsystem = ["roko-fs/target_cleanup"]
created = 2026-12-30
updated = 2026-12-31
last_verified = 2026-12-31
last_verified_rev = "372acfbd8"
source = "tmp/refactor-2026-12-09/r4/audit/performance.md#PERF-12"
discovered_from = "audit:r4/performance.md PERF-12"
anchors = ["crates/roko-serve/src/retention.rs::default_retention_policies", "crates/roko-fs/src/target_cleanup.rs::cleanup_workspace_caches"]
links = { depends_on = [], blocks = [], related = ["bug-a40f30", "bug-77381a", "find-6a5b62", "gap-bd3445"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test -f crates/roko-fs/src/retention.rs && ! test -e crates/roko-serve/src/retention.rs"

[closed]
at = 2026-12-31
at_ts = "2026-12-30T23:39:18Z"
commit = "372acfbd8"
executor = "claude-agent"
forced = false
evidence = "372acfbd8: roko_fs::retention (crates/roko-fs/src/retention.rs) is the one retention table and roko-serve/src/retention.rs is gone (the verify passes). roko serve cold-archival tick and GET /api/retention apply and report it under the new [retention] config (run_history_days 30, run_history_keep 128); roko cache status and prune list it, and prune --apply applies it unless a serve (roko.lock) or a plan run (roko.runner.lock) holds the workspace. Each log keeps its archives for its readers window: learn/costs.jsonl 35 days, since roko status sums 31 (red first: costs_archives_keep_the_month_roko_status_sums, where roko cache prune --apply deleted a 20-day-old cost archive at its 14-day evidence age; green now); every other log the longer of the ages serve and prune applied before; no new early rotation. Finished runs event histories (events-by-run/, runtime-events-by-run/) go as one after the window, never a run whose manifest is open or does not read, nor one a checkpoint or a set-aside checkpoint names (a_finished_runs_history_goes_and_a_running_or_resumable_ones_stays, a_resumed_runs_history_goes_or_stays_whole, an_unreadable_checkpoint_or_manifest_keeps_the_histories, run_history_retention_follows_no_link). The orphans roko doctor has listed since 2026-10-02 go (ORPHAN_FILES; the .old copies are listed only). What is kept reads the same: retention_keeps_the_archives_of_the_month_roko_status_sums (daily_cost of 31 days equal before and after), a_rotated_episode_log_still_reads_every_episode. On a scratch workspace the built roko met 16 of 16 keep/go expectations with roko cache prune --apply, and a detached serve with interval_secs 1 applied the same table while GET /api/retention reported the configured window. Filed, not done here: runs/<run>/ records and set-aside checkpoints (dec-7a709a, every learning reader reads all runs), knowledge-confirmations rotation (gap-cb14f0), serve.log and tui.log (gap-5acc73), runtime-events.jsonl (gap-7c2d78). .git/worktrees (git worktree metadata) and state/regression-checkout (one reused checkout) are not stores retention owns."
+++

## Problem

Most of `.roko/` has no retention, and the retention there is runs only under `roko serve`:

- `roko serve`'s cold-archival tick applies `crates/roko-serve/src/retention.rs`'s table (four JSONL logs, the
  `task-outputs/` directory, `state/*.bak.*`); a workspace used only from the CLI never runs it.
- `roko cache prune` (`crates/roko-fs/src/target_cleanup.rs`) deletes rotated JSONL archives older than 14 days,
  build caches and evidence bundles, but only when someone runs it.
- Nothing bounds, in the audit's workspace: `neuro/knowledge-confirmations.jsonl` (5.6 MB, 14,309 lines, read
  whole by the c-factor snapshot), `learn/section-outcomes.jsonl` (1.1 MB), `learn/costs.jsonl`,
  `learn/run-metrics.jsonl`, `learn/retrieval-outcomes.jsonl` (their appenders rotate them at 100 MB, but the
  archives stay until `roko cache prune`), `events-by-run/` (one index per run, every event copied),
  `.roko/runs/<run>/`, `state/graph/<plan>/`, the legacy `state/run-ledger.jsonl` (6.4 MB, no writer;
  find-6a5b62), `state/regression-checkout` (113 MB) and `.git/worktrees` (254 MB for 252 worktrees).
- Two text logs outside the daily ones grow for good: `.roko/logs/serve.log`, which every detached serve appends
  its output to (`crates/roko-cli/src/serve_lifecycle.rs`), and the dashboard's `.roko/logs/tui.log`
  (`RokoLayout::tui_log`).

## Why it matters

Disk grows with every run in every project (Hermes starts serve per project), and the readers that scan these
stores whole (PERF-06, PERF-07, PERF-09) slow down with it. Audit finding PERF-12
(`tmp/refactor-2026-12-09/r4/audit/performance.md`, p3, architecture).

## Current state

Round 4 wave 2 (work/r4-retention) fixed the small, clearly right parts:

- bug-a40f30: serve's retention rotates its JSONL logs through `roko_fs::log_rotation`'s locked rotation and
  deletes their archive generations past the policy's age, the newest kept, by the rule `roko cache prune` uses
  (`roko_fs::log_rotation::expired_generations`, shared).
- bug-77381a: the daily text logs (`roko.log.<date>`, `serve-tui.log.<date>`, `chain-watcher.log.<date>`) keep
  their newest 14 files in every process, CLI or serve; `roko doctor` lists the `.old` leftovers of serve's
  earlier `.old` renames as orphans.

A view that wrote on every run, `roko status --cfactor` appending to `learn/c-factor.jsonl`, is r4-cli-status's
(round 4 wave 2).

## Plan

1. One retention table in roko-fs (`roko_fs::retention`, moved from roko-serve), each entry a store and its
   rule: JSONL logs rotate at a size and their archives expire by age (the newest kept); per-run directories of
   terminal runs (`runs/<run>/`, `events-by-run/<digest>.jsonl`, `runtime-events-by-run/`) expire by age, the
   newest K kept, never a running or resumable run (the checkpoint says which); legacy files with no writer are
   deleted after `roko doctor` has listed them for a release (find-6a5b62).
2. Apply it from serve's tick and from `roko cache prune`, and report it in `roko cache status` and
   `GET /api/retention`; a CLI-only workspace then has one command that bounds it, and serve does it unasked.
3. Add the uncovered stores, each with the window its readers need: `costs.jsonl` archives at least the 31 days
   `roko status` sums; `knowledge-confirmations.jsonl` rotated, with the c-factor reading a window rather than
   the whole file; the per-run directories after the portal's and `roko diagnose`'s history window (gap-bd3445
   lists dashboard runs).

## Done when

The `[[verify]]` passes: the table lives in roko-fs and serve's copy is gone.

## Notes

Never delete a run that is running or resumable. Deleting per-run directories removes history the portal and
`roko diagnose` show: keep a configurable window.
