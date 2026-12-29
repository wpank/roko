+++
id = "bug-8793bc"
kind = "bug"
title = "The default per-task ceiling, a new workspace's only spend bound, held only between attempts and counted a call on a model with no price as $0"
status = "done"
triage = "verified"
severity = "p1"
goal = "core"
size = "M"
subsystem = ["roko-cli/graph-task-dispatch"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "598045fd3"
source = "audit spend-limits SL-02 (refactor round 3, 2026-12-22)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/spend-limits.md#SL-02"
anchors = ["crates/roko-cli/src/dispatch/pricing.rs::fill_usage_cost_from_pricing", "crates/roko-cli/src/graph_task_dispatch/budget.rs::AttemptAllowance", "crates/roko-cli/src/graph_task_dispatch/budget.rs::TaskCeiling", "crates/roko-core/src/pricing_snapshot.rs::fallback_row"]
links = { depends_on = [], blocks = [], related = ["bug-c67afc", "bug-a56ba1", "gap-8548e3", "gap-e14344", "bug-4fabd0"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn an_unpriced_call_counts_at_the_fallback_rate' crates/roko-cli/ && cargo test -p roko-cli --lib an_unpriced_call_counts_at_the_fallback_rate"

[[verify]]
command = "grep -rqw 'fn a_looping_agent_stops_between_turns_at_its_task_ceiling' crates/roko-cli/ && cargo test -p roko-cli --lib a_looping_agent_stops_between_turns_at_its_task_ceiling"

[[verify]]
command = "grep -rqw 'fn a_claude_cli_attempt_gets_its_task_ceiling_as_its_spend_limit' crates/roko-cli/ && cargo test -p roko-cli --lib a_claude_cli_attempt_gets_its_task_ceiling_as_its_spend_limit"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T22:35:25Z"
commit = "598045fd3"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "598045fd3: a call on a model with no rate counts at the priciest price-snapshot model rates (PriceSnapshot::fallback_row: Fable; the built-in snapshot when the configured one cannot be read), and its cost row names that model in the new priced_as field, api_equiv_usd staying null. The task ceiling holds inside an attempt: AttemptAllowance carries a TaskCeiling, the tool loop refuses the next call once the task spend, or it plus one more call like the last, would pass it, and the attempt ends budget_exhausted. A Claude CLI attempt gets --max-budget-usd at the smallest of the task, plan and day remainders (5.000000 with the defaults, none with no cap). an_unpriced_call_counts_at_the_fallback_rate, cost_rows_count_a_model_with_no_price_at_the_fallback_rate, a_looping_agent_stops_between_turns_at_its_task_ceiling and a_claude_cli_attempt_gets_its_task_ceiling_as_its_spend_limit were red on 72adfe066 and pass; roko-cli all targets (lib 3661), roko-learn, roko-core, roko-agent, roko-acp and roko-neuro pass; clippy -D warnings and nightly fmt clean."
+++

## Problem

With the shipped defaults (`max_plan_usd = 0`, `max_daily_usd = 0`, `max_task_retry_usd = 5`) the only bound on a
plan's spend was "start no new attempt once this task booked $5", and it failed open twice (audit SL-02):

1. **Inside an attempt.** `admit_task_budget` ran once per attempt. No per-call allowance and no
   `--max-budget-usd` reached the tool loop or the Claude CLI without a plan ceiling (`AttemptAllowance` held only
   the plan's headroom, `None` without `max_plan_usd`), so one long attempt on an expensive rung could spend far
   past $5 before the next check.
2. **On unknown cost.** A call on a model with no rate (a new slug, a local or OpenAI-compatible model, a
   substitute the provider served) booked $0, so the $5 never tripped. The up-front refusal of an unpriced model
   (gap-8548e3) applies only under a plan or daily cap.

## Why it matters

The task ceiling is the one cap a new workspace has. Plan and daily caps fail closed on the same inputs; the
default cap failed open.

## Where

- `crates/roko-cli/src/dispatch/pricing.rs`: `fill_usage_cost_from_pricing`, `fallback_row`, `fallback_priced_as`,
  `call_is_priced`, `CallCost`.
- `crates/roko-core/src/pricing_snapshot.rs::PriceSnapshot::fallback_row`.
- `crates/roko-cli/src/graph_task_dispatch/budget.rs`: `AttemptAllowance`, `TaskCeiling`, `hold_calls`,
  `GraphDailyView::left_usd`.
- `crates/roko-cli/src/graph_task_dispatch.rs::admit_task_budget`, `graph_task_dispatch/try_run.rs::admit`.
- `crates/roko-learn/src/costs_db.rs::CostRecord::priced_as`.

## Current state

Fixed on `work/r3-spend-pricing`, on Will's 2026-12-28 decision:

- A call on a model roko has no rate for counts at the rates of the priciest model the price snapshot knows
  (`PriceSnapshot::fallback_row`: highest input plus output rate, Fable in both dated snapshots; the built-in
  snapshot's when the configured one cannot be read). Its cost row says so in a new field, `priced_as` (the model
  whose rates priced it), so views can say the cost is an estimate; `api_equiv_usd` stays `null`. A new field
  rather than a `cost_source` value: an older binary skips a row whose `cost_source` it cannot parse and would
  leave out what the call cost.
- The task's ceiling holds inside an attempt: the attempt's allowance carries the ceiling and what the task's
  earlier attempts spent (`TaskCeiling`), and the tool loop's next model call is refused once the task's spend,
  or that and one more call like the attempt's last, would pass it. The attempt ends budget-exhausted (a harness
  stop, not retried), as a plan-budget stop does.
- A Claude CLI attempt gets `--max-budget-usd` = the smallest of the task's, the plan's and the day's remainders:
  `5.000000` with the defaults, none when no cap is set (`max_task_retry_usd = 0` and nothing else).
- A plan or daily cap still refuses a model with no rate before its first call (gap-8548e3, unchanged).

`claude --help` (Claude Code 2.1.282, read-only) lists `--max-budget-usd <amount>` ("only works with --print",
which every roko Claude CLI run passes).

## Plan

Done as above. Tests, each red on 72adfe066 and green after:
`an_unpriced_call_counts_at_the_fallback_rate` (pricing.rs),
`cost_rows_count_a_model_with_no_price_at_the_fallback_rate` (attempt.rs),
`a_looping_agent_stops_between_turns_at_its_task_ceiling` and
`a_claude_cli_attempt_gets_its_task_ceiling_as_its_spend_limit` (budget.rs).

## Done when

The `[[verify]]` commands pass.

## Notes

- Supersedes gap-ad0d39's "unpriced rather than priced at Sonnet's rates" for spend counting only: an unknown
  model is now counted at the priciest rate, marked as an estimate, never at a cheaper model's; its
  API-equivalent cost stays unknown, as the snapshot files' header says.
- Decision 2110 (an unknown spend admits no further call under a cap) still holds for calls whose cost is
  unknown, which are now only calls that ran and reported no usage (bug-c67afc).
- ModelCallService's own cost table (chat API turns, ACP, distillation) does not use the fallback yet: filed
  separately.
