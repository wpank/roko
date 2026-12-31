+++
id = "gap-a076c8"
kind = "gap"
title = "docs/v3/explorer/data-flow.md's Plan Execution (Phase 2) and Agent Dispatch scenarios, and its Data Flow Animator, describe a dispatch roko does not have: PlanRunner, AgentDispatcher, a 9-layer prompt, affect modulation and replanning"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["docs"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "f7965a45a"
source = "refactor round 4 worker r4-docs, closing gap-629634 and gap-831ca6, 2026-12-30"
discovered_from = "gap-629634"
anchors = ["docs/v3/explorer/data-flow.md:82", "docs/v3/explorer/data-flow.md:129", "docs/v3/.vitepress/components/DataFlowAnimator.vue:229"]
lane = "docs"
links = { depends_on = [], blocks = [], related = ["gap-629634", "gap-831ca6"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -qE 'PlanRunner|AgentDispatcher|9-layer|DispatchModulation|trigger replanning' docs/v3/explorer/data-flow.md docs/v3/.vitepress/components/DataFlowAnimator.vue"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T21:52:21Z"
commit = "f7965a45a"
forced = false
evidence = "Commit f7965a45a: docs/v3/explorer/data-flow.md Phase 2 now runs plan run -> GraphEngine/TaskExecutorCell -> GraphTaskDispatcher (agent, task checks, attempt record, learners, checkpoint, retry up to max_retries, then [meta] verify and delivery); Agent Dispatch follows try_run.rs phases (admission, checkout, attempt opened before the prompt, --model or model_hint else the model ladder with the cascade router pick logged beside it, affect only with [daimon] enabled, roko-cli prompt builder plus SystemPromptBuilder layers as its module doc lists them, ToolDispatcher policies, failover); the Knowledge Query note says entries join the task context domain notes; DataFlowAnimator.vue eight stages describe a try (Compose without a layer count, React: learners, retry, conductor advice or restart, nothing replans; Verify and Write no longer claim the 7-rung pipeline or the signal log). Verify passes (8 matching lines on the parent), check_mermaid.py passes; in chrome-headless-shell the page draws its 8 diagrams with no console error and the animator steps through 8 stages with the new text."
+++

## Problem

docs/v3/explorer/data-flow.md still describes a dispatch that roko does not have in two scenarios, and the Data Flow
Animator on the same page says the same:

- "1. Plan Execution", Phase 2 (line 82 on): participants `PlanRunner (roko-cli)` (no type has that name; the
  module is `graph_execution/plan_runner.rs`) and `AgentDispatcher (roko-agent)` (roko-agent has no such type; its
  dispatcher is `ToolDispatcher`). The diagram draws `GraphEngine` calling the router, the prompt builder and the
  agent, which roko-graph cannot do: it depends on roko-core alone, and roko-cli's `GraphTaskDispatcher` runs each
  try. Line 102: "Build 9-layer system prompt".
- "2. Agent Dispatch" (line 129 on): `Runner as PlanRunner`, "Maturity stages: 0-49 obs: Static ..." (plan tasks
  route by the model ladder, `[routing.ladder]`, on by default; the cascade router records a shadow pick), "3 timescales ... DispatchModulation (temperature, turn budget, exploration)" (affect is
  off by default, dec-e70592; when `[daimon] enabled` it shifts the routing tier, and `DispatchParams` has model,
  turn_limit, strategy and effort), and a "9-layer prompt" whose layer list (L5 Feedback, L7 Playbooks, L8
  Knowledge, L9 Affect) is not the builder's (`crates/roko-compose/src/system_prompt_builder.rs`, module doc).
- Line 271 (Knowledge Query): "Entries become Layer 8 of the 9-layer prompt".
- `docs/v3/.vitepress/components/DataFlowAnimator.vue`: the Compose stage says "The 9-layer SystemPromptBuilder"
  (line 229), and the React stage says "the conductor evaluates whether to trigger replanning" (line 257); the
  conductor's watchers advise or restart an attempt, and nothing replans.

## Why it matters

Goal tooling: the explorer is where readers learn how a task runs. gap-629634 redrew this page's Gate Validation
scenario and Phase 2's check step from the code; gap-831ca6 redrew the same flow on 35-ARCHITECTURE.md §6. The
other scenarios now contradict both.

## Where

`docs/v3/explorer/data-flow.md` (Phase 2's participants and its route and compose steps, scenario 2, line 271)
and `docs/v3/.vitepress/components/DataFlowAnimator.vue` (the stage descriptions). The code to draw from:
`crates/roko-cli/src/graph_task_dispatch/try_run.rs` (a try's phases), `ladder.rs`, `routing_context.rs`,
`crates/roko-compose/src/system_prompt_builder.rs`, `crates/roko-core/src/config/execution.rs` (`DaimonConfig`).

## Current state

35-ARCHITECTURE.md §6, as gap-831ca6 left it, already tells this flow from the code (route by the ladder, the
builder's layers, affect off by default, retry with feedback); the scenarios can follow it.

## Plan

1. Redraw Phase 2 and scenario 2 with the real participants: `TaskExecutorCell` (roko-graph), `GraphTaskDispatcher`
   (roko-cli), the model ladder with the cascade router's shadow pick, `SystemPromptBuilder`, the agent.
2. Drop the counts and the layer numbers; list the builder's layers as its module doc does.
3. Fix the animator's Compose and React stage descriptions.
4. Check the page in a browser (the diagrams draw, the animator steps) and run `check_mermaid.py`.

## Done when

The `[[verify]]` passes, `python3 tools/docs_integrity/check_mermaid.py` passes, and the scenarios match the code.
