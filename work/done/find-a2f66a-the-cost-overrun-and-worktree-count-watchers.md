+++
id = "find-a2f66a"
kind = "finding"
title = "The cost-overrun and worktree-count watchers cannot fire on a Graph run either: no Usage event reaches the conductor ring, and the worktree_count metric carries no attempt tag, so no tick evaluates it"
status = "done"
triage = "verified"
severity = "p3"
goal = "truth"
size = "S"
subsystem = ["roko-conductor/watchers"]
created = 2026-12-15
updated = 2026-12-16
last_verified = 2026-12-16
last_verified_rev = "70f6313e4"
source = "agent:refactor-2026-12-09 round 2 R2-4 (engine), while doing find-06bbc6"
discovered_from = "find-06bbc6"
anchors = ["crates/roko-conductor/src/watchers/cost_overrun.rs::CostOverrunWatcher", "crates/roko-conductor/src/watchers/worktree_count.rs::WorktreeCountWatcher", "crates/roko-cli/src/graph_task_dispatch/supervision.rs::GraphConductor", "crates/roko-cli/src/graph_execution/disk_admission.rs::DiskAdmission"]
links = { depends_on = [], blocks = [], related = ["find-06bbc6"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn every_conductor_watcher_can_fire_on_a_graph_run' crates/roko-cli/src && cargo test -p roko-cli --lib every_conductor_watcher_can_fire_on_a_graph_run"

[closed]
at = 2026-12-16
at_ts = "2026-12-16T19:39:07Z"
commit = "70f6313e4"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-16T18:24:29Z"
forced = false
evidence = "option 1: cost-overrun and worktree-count watchers deleted with their re-exports, Cooldown and prefer_cheaper producers and tests; their config keys parse and are reported inert; Usage maps to no conductor signal and disk admission pushes no metric; every_conductor_watcher_can_fire_on_a_graph_run (runner/conductor_adapter.rs) passes; the unconsumed routing bias filed as find-12ffb6"
+++

## Problem

Two of the six conductor watchers that find-06bbc6 kept read signals that never reach an evaluation on a Graph run:

- `cost-overrun` reads `plan_cost` and `plan_budget` metrics. roko-cli's `graph_task_event_to_signal`
  (`crates/roko-cli/src/runner/conductor_adapter.rs`) maps a `GraphTaskEvent::Usage` with a cost to `plan_cost`,
  but nothing pushes a `Usage` event: `AttemptFeed` (`graph_task_dispatch/supervision.rs`) pushes only
  `AttemptStarted` and, from the live output, `Text` and `ToolCall`. Nothing produces `plan_budget` at all.
- `worktree-count` reads the `worktree_count` metric, which disk admission pushes on each admission
  (`graph_execution/disk_admission.rs::DiskAdmission::publish`) without an attempt tag. `GraphConductor::tick`
  evaluates only the signals tagged with a running attempt's key (`ATTEMPT_TAG`), and `advise` only a task's
  settled verify runs plus those, so the metric is never in an evaluated stream; it only takes ring slots until it
  is dropped as the oldest.

So, of the conductor's watchers, only `ghost-turn`, `iteration-loop`, `test-failure-budget` and
`compile-fail-repeat` can fire on a Graph run.

## Why it matters

The engine audit (ENG-10) and find-06bbc6 counted both as fed; the conductor's README and the TUI's conductor panel
list them as live supervision. Even fed, both map a `warning` to `Restart`, which cancels the attempt the signal was
evaluated with: a restart lowers neither the plan's spend nor the number of live worktrees. The plan budget is
already enforced before each model call (`graph_task_dispatch/budget.rs`), and disk admission already serialises
attempts under disk pressure.

## Where

- `crates/roko-conductor/src/watchers/cost_overrun.rs`, `crates/roko-conductor/src/watchers/worktree_count.rs`
- `crates/roko-cli/src/graph_task_dispatch/supervision.rs` (`GraphConductor::tick`, `advise`, `AttemptFeed`)
- `crates/roko-cli/src/graph_execution/disk_admission.rs` (`DiskAdmission::publish`, `with_ring`)
- `crates/roko-cli/src/runner/conductor_adapter.rs` (`graph_task_event_to_signal`'s `Usage` arm)
- `crates/roko-core/src/config/schema.rs` (`WatcherThresholds::cost_overrun`, `::worktree_count`)

## Current state

Found while doing find-06bbc6 (refactor round 2026-12-09, round 2, R2-4). Left as they are there because a fix
changes graph_execution (another worker's area that round) and needs a choice.

## Plan

Either:

1. Delete both watchers, as find-06bbc6 deleted seven: their config keys stay parseable and are reported inert by
   `graph_engine_inert_settings` (`graph_task_dispatch/inert_settings.rs`); disk admission stops pushing the
   metric and drops its ring; the `Usage` arm of `graph_task_event_to_signal` goes; the TUI panel's
   `WATCHER_NAMES` shrinks. Or:
2. Wire them with a reaction that fits: run-level signals evaluated once per tick (not per attempt), a severity
   that does not restart attempts, and a producer of `plan_cost`/`plan_budget` from the plan's budget hold.

Option 1 removes code and loses nothing a run acts on today.

## Done when

The verify passes: a test feeds each of the conductor's watchers the signals its Graph producer makes and sees it
fire, so a watcher that cannot fire on a Graph run is either wired or gone.

## Notes

The conductor's timed supervision (gap-ebd656) is held by Will; neither option needs it.
