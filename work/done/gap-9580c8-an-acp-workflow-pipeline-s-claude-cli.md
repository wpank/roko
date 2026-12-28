+++
id = "gap-9580c8"
kind = "gap"
title = "An ACP workflow pipeline's Claude CLI phases report no spend, so their cost reaches neither the session cap nor costs.jsonl"
status = "done"
triage = "verified"
severity = "p3"
goal = "core"
size = "S"
subsystem = ["roko-acp/runner"]
created = 2026-12-28
updated = 2026-12-29
last_verified = 2026-12-29
last_verified_rev = "28ede9ab5"
source = "spend-ceilings worker, refactor round 3 (2026-12-28), found while wiring audit SL-08"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/spend-limits.md#SL-08"
anchors = ["crates/roko-acp/src/runner.rs::run_workflow_pipeline", "crates/roko-acp/src/runner.rs::run_claude_cli_via_agent"]
links = { depends_on = [], blocks = [], related = ["bug-6e4288", "bug-219ca7"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn a_pipeline_prompt_counts_its_phases_spend' crates/roko-acp/src && cargo test -p roko-acp --lib a_pipeline_prompt_counts_its_phases_spend"

[closed]
at = 2026-12-29
at_ts = "2026-12-28T23:29:32Z"
commit = "28ede9ab5"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "run_claude_cli_via_agent returns what each phase CLI reported using, passed or failed; run_agent_phase counts it on the prompt spend guard through the shared prompt_turn_budget pricing and in the WorkflowRun totals (crates/roko-acp/src/runner.rs, workflow.rs); the pipeline Complete carries the summed usage and record_prompt_learning takes a pipeline prompt cost from its guard (bridge_events/prompt.rs); /express and /full write their pipeline cost row (slash_commands.rs). Phases run the session model Claude CLI command when its provider names one (pipeline_claude_command). a_pipeline_prompt_counts_its_phases_spend passes: session spend and the priced acp cost row equal 0.06 per stand-in call, with the phases tokens; rcargo test -p roko-acp: all pass."
+++

## Problem

An ACP prompt that runs as a workflow pipeline (`run_workflow_pipeline`, its phases `run_agent_phase` ->
`run_claude_cli_via_agent`) ends with `CognitiveEvent::Complete { usage: None }`, so the prompt's efficiency event
prices $0: the session's `accumulated_cost_usd` and the prompt's `costs.jsonl` row (role `acp`) count nothing for
it, whatever its Claude CLI phases spent. The slash commands `/express` and `/full` run the same pipelines and record
nothing at all.

## Why it matters

`[budget] max_session_usd` and `max_daily_usd` cannot count what they never see: a pipeline prompt is checked
against both before each step (bug-6e4288, bug-219ca7), but its own spend never moves either. The CLI's result
event carries `total_cost_usd` for each phase.

## Where

`crates/roko-acp/src/runner.rs` (`run_workflow_pipeline`, `run_agent_phase`, `run_claude_cli_via_agent`), the
`Complete { usage: None }` sends; `crates/roko-acp/src/bridge_events/prompt.rs::record_prompt_learning`.

## Current state

Each step asks the prompt's `SpendGuard` (`PipelineConfig::spend`) and halts on `PipelineEvent::BudgetExceeded`;
the phases' cost is dropped.

## Plan

Carry each phase's `AgentResult.usage` (the CLI's reported cost) out of `run_claude_cli_via_agent`, record it on the
guard (`SpendGuard::record_call`), and report the sum as the pipeline's `Complete` usage, so the prompt's efficiency
event, the session and the cost row count it; give `/express` and `/full` the same accounting.

## Done when

A pipeline prompt whose fake Claude CLI reports $0.06 per phase raises the session's spend by the phases' total and
writes that total to `costs.jsonl`.

## Notes

Found while wiring SL-08 (work/r3-spend-ceilings).
