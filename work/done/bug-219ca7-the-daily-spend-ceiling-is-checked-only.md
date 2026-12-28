+++
id = "bug-219ca7"
kind = "bug"
title = "The daily spend ceiling is checked only at Graph dispatch, read once a day per process, and counts an unreadable costs log as $0"
status = "done"
triage = "verified"
severity = "p2"
goal = "core"
size = "M"
subsystem = ["roko-learn/spend_ceilings"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "c7cf40b8a"
source = "audit spend-limits SL-06 (refactor round 3, 2026-12-22)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/spend-limits.md#SL-06"
anchors = ["crates/roko-learn/src/spend_ceilings.rs::DailyCeiling::admit", "crates/roko-cli/src/graph_task_dispatch/budget.rs::GraphTaskDispatcher::admit_daily_budget"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn a_spent_day_refuses_a_chat_turn' crates/roko-cli/src && grep -rqw 'fn a_spent_day_refuses_an_acp_prompt' crates/roko-acp/tests && grep -rqw 'fn a_spent_day_refuses_research_before_any_call' crates/roko-cli/src && grep -rqw 'fn an_unreadable_costs_log_refuses_under_a_daily_ceiling' crates/roko-cli/src && cargo test -p roko-cli --lib -- a_spent_day_refuses_a_chat_turn an_unreadable_costs_log_refuses_under_a_daily_ceiling spend_another_process_records_during_the_run_counts a_day_spent_during_an_attempt_refuses_its_next_model_call && cargo test -p roko-acp --test spend_ceilings a_spent_day_refuses_an_acp_prompt && cargo test -p roko-cli --bin roko a_spent_day_refuses_research_before_any_call"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T19:29:12Z"
commit = "c7cf40b8a"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "roko_learn::spend_ceilings (DailyCeiling over the incremental costs_log DayLog, SpendGuard, SpendLeft) reads the day again before each model call of plan runs (dispatch and AttemptAllowance), chat, ACP, research, plan generation, the vision loop, serve subscription dispatch and MCP tools, and run_once; distillation skips quietly; an unreadable log refuses (SpendStop::DayUnreadable); 0 stays off. Red on 6cc95ee07 for chat, ACP, research and three Graph cases; green: roko-cli 4420 tests, roko-acp and roko-agent 2511, roko-learn 1239, roko-serve 959 lib, all pass; the verify passes through rcargo. Three unlisted paths are filed as gap-48fca4."
+++

## Problem

`[budget] max_daily_usd` was enforced only at Graph dispatch, from a baseline of `.roko/learn/costs.jsonl` read
once per UTC day per process (`GraphDailyBudget::daily_baseline`), so a row another process wrote during a run was
never seen, and a model call inside an attempt was never checked. An unreadable log counted as $0 ("cannot read
today's spend for budget.max_daily_usd; counting none"). Chat, ACP, research and Perplexity, plan generation, the
vision loop, roko serve's subscription dispatch and `run_once`, and distillation never checked it at all.

Red on 6cc95ee07 with only the tests added: chat and ACP turns ran on a spent day; research returned `Ok(1)`
instead of refusing; the Graph dispatch admitted a call with a directory where the costs log should be, missed a
row appended after the run started ($0.25 of $0.20), and an attempt's next call was admitted at $0.22 of $0.20.

## Why it matters

A person who sets `max_daily_usd = 10` expects a daily ceiling on everything roko spends. Audit SL-06 (p2) of the
round-3 spend-limits audit; Will's decision 2026-12-28: one daily ceiling everywhere, re-read before every model
call, distillation skips quietly, an unreadable log refuses, 0 stays off.

## Where

`crates/roko-learn/src/spend_ceilings.rs` (`DailyCeiling`, `SpendGuard`, `SpendStop`), over
`crates/roko-learn/src/costs_log.rs` (`DayLog`, the incremental reader). Callers: Graph
(`graph_task_dispatch/budget.rs`: `GraphDailyView`, `admit_daily_budget`, `AttemptAllowance::refuse_call`), chat
(`chat_session.rs`: `ChatSpend`), ACP (`session.rs::spend_guard`, `bridge_events/prompt.rs`, `dispatch.rs`
`PromptSpend`, `runner.rs`), research (`commands/research.rs::admit_research_call`), plan generation and research's
agent (`agent_exec.rs::run_agent_capture`, `PricedLimit`), the vision loop (`vision_loop/orchestrator.rs`), serve
(`dispatch.rs::run_anomaly_preflight`, `routes/mcp.rs::refuse_spent_day`, `serve_runtime.rs::dispatch_bench_prompt`),
distillation (`roko-neuro/src/episode_completion.rs::distill_episode`).

## Current state

Fixed on `work/r3-spend-ceilings`. `DailyCeiling::admit(unlogged)` reads the log's rows appended since its last read
(today's rotated archives again after a rotation), adds the caller's spend the log does not hold yet, and refuses on
a spent day, an unpriced call or an unreadable log (`SpendStop::DayUnreadable`); 0 reads nothing.
`DailyCeiling::for_workspace` shares one reader per process and log. Graph adds the process's settled-but-unlogged
spend (`GraphTaskSpendLedger::unlogged`, from the rows its own writers report landing) and the calls of attempts in
flight (`GraphPlanBudgetLedger::in_flight`), and checks at dispatch and before each model call of an attempt. Chat
CLI turns and ACP prompts now write cost rows (role `chat`, `acp`), and `run_once`'s calls do too
(`bench_feedback_sink` takes cost records), so their spend counts toward the day.

## Plan

Done as above.

## Done when

The day's ceiling refuses a chat turn, an ACP prompt, research, a Graph dispatch and an attempt's next model call
once the log holds the day's cap, sees another process's row at the next check, and refuses under an unreadable
log; the `[[verify]]` passes.

## Notes

The `--max-budget-usd` a chat CLI turn should get (SL-04) and unpriced fallback prices (SL-02) are a later
worker's. ACP workflow pipelines report no spend (`Complete { usage: None }`); their steps are checked against the
day, but their cost reaches neither the session nor the log (gap-9580c8). Three paid paths outside Will's list,
the per-agent sidecar, dream cycles and serve's provider probe, write no cost rows and ask no ceiling yet
(gap-48fca4).
