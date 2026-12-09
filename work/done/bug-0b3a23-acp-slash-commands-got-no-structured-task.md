+++
id = "bug-0b3a23"
kind = "bug"
title = "ACP slash commands got no structured task progress: nothing printed the ROKO_PROGRESS lines roko-acp parses since the last AcpProgressSink caller went (725f21e05)"
status = "done"
triage = "verified"
severity = "p2"
goal = "visibility"
size = "M"
subsystem = ["roko-cli/graph_execution"]
created = 2026-12-09
updated = 2026-12-09
last_verified = 2026-12-09
last_verified_rev = "5282c2bb0"
source = "audit cli-runner RUN-01 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RC2 (runner)"
anchors = ["crates/roko-cli/src/graph_execution/acp_progress.rs::AcpProgress", "crates/roko-acp/src/bridge_events/slash_commands.rs::forward_slash_command_streams"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qw 'fn the_acp_bridge_reads_every_progress_line_as_a_task_card' crates/roko-cli/src/graph_execution/acp_progress.rs && grep -qw 'fn plan_run_prints_acp_progress_lines_when_asked' crates/roko-cli/tests/default_engine.rs && ! grep -rq 'with_acp_progress_sink' crates/ && cargo test -p roko-cli --lib graph_execution::acp_progress && cargo test -p roko-cli --test default_engine"

[closed]
at = 2026-12-09
at_ts = "2026-12-09T21:12:31Z"
commit = "5282c2bb0"
by = "commit trailer"
executor = "claude-agent"
forced = false
evidence = "5282c2bb0 on work/refactor-runner. graph_execution/acp_progress.rs: AcpProgress, an EventTap on the run StateHub spawned in run_graph_plan_observed when ROKO_ACP_PROGRESS is exactly 1, prints task_started, task_completed (completed/total from PlanSetLoaded) and task_failed as ROKO_PROGRESS lines; roko-acp forward_slash_command_streams is pub so the test runs the real parser; the env registry entry states the contract. Red first: plan_run_prints_acp_progress_lines_when_asked (one-task plan with the mock agent, records read off stdout) failed with the wiring line disabled (no task_started) and passes with it; the_acp_bridge_reads_every_progress_line_as_a_task_card passes; roko-cli --test default_engine 2 passed, roko-acp bridge_events 110, roko-core env_registry 29; clippy -p roko-cli -p roko-acp -p roko-core clean."
+++

## Problem

roko-acp runs an editor's slash command (`/plan run`, ...) as a `roko` subprocess with `ROKO_ACP_PROGRESS=1` and
parses `ROKO_PROGRESS: <json>` lines on its stdout into task cards (`task_started`, `task_completed`,
`task_failed`; slash_commands.rs `forward_slash_command_streams`). Nothing printed those lines: the only producer,
`runner::output_sink::AcpProgressSink`, lost its last caller (`with_acp_progress_sink`) with `725f21e05`
(2026-09-28), and `RunConfig.output_sink` was set to `NoopSink` and never read. ACP's own tests passed because
they fed the parser hand-written lines. The env registry described the variable as an "ACP progress reporting
sink URL" (`ValueType::String`) while the contract is the literal `1`.

## Why it matters

An editor running a plan through ACP showed no task started/completed/failed updates.

## Where

- `crates/roko-cli/src/graph_execution/acp_progress.rs::AcpProgress` (the producer: an `EventTap` on the run's
  StateHub)
- `crates/roko-cli/src/graph_execution/plan_runner.rs::run_graph_plan_observed` (spawns it for every Graph run
  when the variable is `1`)
- `crates/roko-acp/src/bridge_events/slash_commands.rs::forward_slash_command_streams` (the parser)
- `crates/roko-core/src/config/env_registry.rs` (`ROKO_ACP_PROGRESS`)

## Current state

Fixed on work/refactor-runner (lead's decision: option (a), wire it). `AcpProgress` maps `TaskStarted`,
`TaskCompleted` (classified with `classify_task_outcome`) and the run's `PlanSetLoaded` total to the three records.
A passed, accepted, already-satisfied or unverified task is completed and counted; a failed one is failed, and so is
a started task that was cut off or skipped, so its card closes; a task that ends without a start of its own gets
its `task_started` first; a blocked task, or one skipped before it started, gets no card. The lines go out only
under the exact value `1`, so `--json` stdout is unchanged otherwise.

## Plan

1. Producer in `graph_execution/acp_progress.rs`, wired next to the run's other hub taps.
2. Tests: the writer's output run through roko-acp's parser (`forward_slash_command_streams`, made `pub` for it);
   an integration test runs a one-task plan with the variable and reads the lines off stdout, and the default run
   prints none.
3. Correct the registry entry. (RUN-02 deletes the dead sinks.)

## Done when

The verify passes.

## Notes

- `agent_started` (which the parser also reads) is not produced: the lead asked for the three task records.
- Source: tmp/refactor-2026-12-09/audit/cli-runner.md, RUN-01.
