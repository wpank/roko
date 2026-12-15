+++
id = "find-06bbc6"
kind = "finding"
title = "Seven conductor watchers (review-loop, disk-pressure, retrieval-precision, spec-drift, time-overrun, context-window-pressure, stuck-pattern) read signals nothing on the Graph path produces, so they can never fire"
status = "done"
triage = "verified"
severity = "p2"
goal = "truth"
size = "M"
subsystem = ["roko-conductor/watchers"]
created = 2026-12-10
updated = 2026-12-15
last_verified = 2026-12-15
last_verified_rev = "612e0eaf0"
source = "audit engine ENG-10 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RD4 (engine)"
anchors = ["crates/roko-conductor/src/conductor.rs::configured_watchers_with_resources", "crates/roko-conductor/src/watchers/mod.rs", "crates/roko-conductor/src/pattern_detector.rs"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rqwE 'ReviewLoopWatcher|DiskPressureWatcher|RetrievalPrecisionWatcher|SpecDriftWatcher|TimeOverrunWatcher|ContextWindowPressureWatcher|StuckPatternWatcher' crates/roko-conductor/src && cargo test -p roko-conductor --lib conductor::tests::watcher_count"

[closed]
at = 2026-12-15
at_ts = "2026-12-15T14:05:15Z"
commit = "612e0eaf0"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "M"
claimed_at = "2026-12-15T12:25:46Z"
forced = false
evidence = "612e0eaf0 on work/r2-engine: the seven watchers no Graph run can feed (review-loop, disk-pressure, retrieval-precision, spec-drift, time-overrun, context-window-pressure, stuck-pattern) are deleted with their tests, re-exports, configured entries, from_config_with_resources and their names in the cognitive signals, routing bias, bandit mapping and pattern detector (resource family and the two patterns that named them gone); iteration-loop reads a task's failed verify runs (GateVerdict) at warning, listed before the specific watchers so the worst-severity policy's last-of-equals rule keeps their advice (iteration_loop_does_not_mask_a_repeated_compile_error; roko-cli's conductor_watchers_receive_graph_gate_verdicts green). The removed keys still parse, are marked inert in roko-core's schema docs and reported by plan run and roko config doctor (removed_watcher_keys_are_reported_inert); the TUI panel lists the six. The verify passes: none of the seven types is in roko-conductor/src and conductor::tests::watcher_count passes. Found and filed: find-a2f66a (cost-overrun and worktree-count cannot fire either)."
+++

## Problem

`Conductor::from_config` installs 13 watchers, but on the Graph path the conductor ring is fed only by roko-cli's
`graph_task_event_to_signal`, `graph_text_turn_signal`, `gate_verdict_signal` and `compile_diagnostic_signal`
(`graph_task_dispatch/supervision.rs`) and disk_admission's `worktree_count` metric. Seven watchers read signals no
producer emits, so they can never fire, whatever their `[conductor.watchers.*]` thresholds say:

| Watcher | Reads | Producer |
| --- | --- | --- |
| `review-loop` | `PlanPhase` `{"event":"ReviewRejected"}` | none: a Graph run has no review phase |
| `disk-pressure` | `disk_free_mb` metric | none: graph_execution/disk_admission.rs owns disk pressure |
| `retrieval-precision` | `retrieval_precision` metric | none |
| `spec-drift` | `spec_drift` metric | none |
| `time-overrun` | custom kind `conductor.agent_output` | none since Runner-v2's mappers went |
| `context-window-pressure` | `TokenUsage` with `tokens_total`/`tokens_used` tags | none |
| `stuck-pattern` | `AgentMessage`/`AgentOutput` | none; the stall watchdog (graph_task_dispatch/watchdog.rs) covers "stuck" |

`iteration-loop` was the eighth; it now reads the Graph path's `GateVerdict` signals (engine audit ENG-10, done on
work/refactor-engine).

## Why it matters

The thresholds look live (roko.toml, `from_config`), the README says 13 watchers, and the dashboard's conductor panel
lists all of them, but nothing can trip seven. Engine audit ENG-10 (`tmp/refactor-2026-12-09/audit/engine.md`).

## Where

- `crates/roko-conductor/src/conductor.rs` (`default_watchers`, `configured_watchers_with_resources`,
  `from_config_with_resources`, and the name matches in `derive_cognitive_signals` and the routing-bias logic)
- `crates/roko-conductor/src/watchers/` (the seven modules), `crates/roko-conductor/src/lib.rs` (re-exports)
- `crates/roko-conductor/src/pattern_detector.rs` (family map; the `progress_stall` and resource compound patterns
  name `stuck-pattern`, `time-overrun` and `context-window-pressure`)
- `crates/roko-core/src/config/schema.rs` (`ConductorWatchersConfig` fields `review_loop`, `spec_drift`,
  `time_overrun`, `stuck_pattern`, `context_window_pressure`; `ConductorConfig`'s `context_window_*` and
  `context_pressure_lookback`)
- `crates/roko-cli/src/tui/widgets/conductor_panel.rs` (the watcher list it shows)

## Current state

Unfed since Runner-v2's event loop was deleted (6b5da8616, 2026-09-06); its mappers (`runner_event_to_signal`,
`agent_event_to_signal`, `feedback_event_to_signal`, `ConductorRingSink`) were deleted on work/refactor-engine.

## Plan

For each watcher, wire a producer or delete it; the audit recommends deleting all seven:

1. Delete the seven watcher modules, their re-exports and their entries in `default_watchers` and
   `configured_watchers*`; drop `from_config_with_resources` (only disk-pressure needed `ResourcesConfig`).
2. Remove their names from `derive_cognitive_signals`, the routing-bias match and `pattern_detector`'s family map;
   decide whether the resource and progress compound patterns still mean something with the watchers that remain
   (cost-overrun alone; ghost-turn and iteration-loop), and delete the ones that cannot fire.
3. Keep the `[conductor.watchers.*]` keys parsing (old roko.toml files set them): mark them inert in roko-core's
   schema docs and have `roko config doctor` report them as inert, as it does `write_eval_artifacts`.
4. Drop the seven names from the TUI conductor panel.

If any of them should stay, the producers the audit suggests: `GraphTaskEvent::Usage` to a `TokenUsage` signal with
the two tags (context-window-pressure), `AttemptStarted`/`AttemptTerminal` to `conductor.agent_output`
(time-overrun).

## Done when

The verify passes: none of the seven watcher types is defined in roko-conductor, and roko-conductor's tests pass.

## Notes

The conductor's timed supervision (gap-ebd656) is held by Will: this item only removes watchers that cannot fire.
Touches roko-core config and the TUI, which other workers owned during the 2026-12-09 round.

Checked 2026-12-10 (RD4 engine, same round): `iteration-loop` is unfed too, an eighth. It counts `PlanPhase` signals
whose body says `{"event":"GateFailed"}`, which only Runner-v2 produced. Rewiring it to count a plan's failed
`GateVerdict`s (the audit's suggestion) was tried on work/refactor-engine and reverted: the Graph path evaluates a
task's verify runs as one advisory decision (worst severity wins, `graph_task_dispatch/supervision.rs`), so
iteration-loop's critical verdict after three failed runs masked the more specific `compile-fail-repeat` and
`test-failure-budget` advice that `supervision::tests::conductor_watchers_receive_graph_gate_verdicts` pins (it got
"iteration-loop: repeated gate failures" instead of "compile-fail-repeat: E0308 mismatched types"). Wire it only
with a severity or policy that keeps the specific advice, or delete it with the other seven; the task's retry budget
and model ladder already bound repeated failures.
