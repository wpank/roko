+++
id = "gap-629634"
kind = "gap"
title = "docs/v3/explorer/data-flow.md's Gate Validation scenario draws GateFailureReplan, which roko does not have: a failed check retries the task with its feedback, and nothing replans"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["docs"]
created = 2026-12-28
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "dd0dd514a"
source = "refactor round 3 worker r3-docs-followups, closing gap-093a02, 2026-12-28"
discovered_from = "gap-093a02"
anchors = ["docs/v3/explorer/data-flow.md:186"]
lane = "docs"
links = { depends_on = [], blocks = [], related = ["gap-093a02"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -qE 'GateFailureReplan|failure-to-replan|Revised plan' docs/v3/explorer/data-flow.md"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T14:43:52Z"
commit = "dd0dd514a"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-30T13:41:14Z"
forced = false
evidence = "Commit dd0dd514a: docs/v3/explorer/data-flow.md Gate Validation scenario is redrawn from the code. TaskExecutorCell (roko-graph) asks GraphTaskDispatcher (roko-cli) for one try; the prompt carries the feedback the last try left (retry_feedback.rs), on the model ladder rung; the pre-verify screen, then the task verify steps and the workspace [[gates.rungs]] as ShellGates, fail-fast, with one auto-fix and re-run, pack rungs of other kinds after (verification.rs); the per-rung pass-rate EMA sets retry budgets and decides no verdict (retry_budget.rs); a pass clears the feedback and lands on the plan branch, a failure leaves feedback and the engine retries, the ladder climbing after two agent-blamed failures (ladder.rs). No GateFailureReplan, no replan, and the 7-rung ladder named as the rich-topology and audit path it is. Phase 2 check step and failure branch say the same. Verify: fails on HEAD (GateFailureReplan, failure-to-replan, Revised plan), passes here; check_mermaid.py parses the page; in headless Chromium the page draws all its diagrams with no console error. The rest of Phase 2 and the Agent Dispatch scenario is gap-a076c8."
+++

## Problem

docs/v3/explorer/data-flow.md's "3. Gate Validation" scenario (line 186 on) says it shows "the failure-to-replan
feedback loop", and its sequence diagram has a participant `GateFailureReplan<br/>(roko-cli)` that builds "a
revision with compile errors" and returns a "Revised plan". No crate has a `GateFailureReplan`, and a Graph run
never replans: `crates/roko-cli/src/graph_task_dispatch/feedback.rs` records a try as "initial" or "retry"
("Graph runs retry and never replan"), and a failed check's output reaches the next try's prompt as retry
feedback (`graph_task_dispatch/retry_feedback.rs`, `GateFeedback` in `dispatch/prompt_builder.rs`).

## Why it matters

Goal tooling: the explorer's walk-through of how a check failure is handled describes a mechanism that is gone.
explorer/index.md's row for this scenario was reworded by gap-093a02 to say only "what happens when a check fails".

## Where

`docs/v3/explorer/data-flow.md`, the Gate Validation section and its sequence diagram (participants and the two
`Replan` exchanges). The code: `crates/roko-cli/src/graph_task_dispatch/` (`verification.rs`, `retry_feedback.rs`,
`ladder.rs`).

## Current state

Found while closing gap-093a02. Not checked: whether the diagram's rung list (Rung 0 Compile, 1 Lint, 2 Test,
3 Symbol, 4-6 Advanced) and its `PlanRunner` participant still match roko-gate's README and the Graph run's
verification.

## Plan

Redraw the scenario from the code: the task's authored verify steps and then the workspace's `[[gates.rungs]]`
(`graph_task_dispatch/verification.rs`), adaptive thresholds, and on a failure a retry whose prompt carries the
check's feedback, up the model ladder when the retries at a rung run out (`ladder.rs`). Re-check the rung names
against `crates/roko-gate/README.md`.

## Done when

The `[[verify]]` passes and the diagram still parses (`python3 tools/docs_integrity/check_mermaid.py`).
