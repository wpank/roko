+++
id = "find-4b1245"
kind = "finding"
title = "Spend counted across writers and hosts had no test: another process's cost rows, a chat turn's own row and a chat host's earlier runs toward max_daily_usd"
status = "done"
triage = "verified"
severity = "p2"
goal = "tooling"
size = "M"
subsystem = ["roko-serve/mcp"]
created = 2026-12-30
updated = 2026-12-31
last_verified = 2026-12-31
last_verified_rev = "21d84218d"
source = "audit test-quality TQ-10 (refactor round 4, 2026-12-30), part 4"
discovered_from = "audit:tmp/refactor-2026-12-09/r4/audit/test-quality.md#TQ-10"
anchors = ["crates/roko-learn/src/spend_ceilings.rs::two_processes_rows_count_once_toward_the_day", "crates/roko-cli/src/chat_inline/tests.rs::a_chat_turns_own_spend_counts_toward_the_day", "crates/roko-serve/src/routes/mcp.rs::a_chat_hosts_runs_spend_one_day_together"]
links = { depends_on = [], blocks = [], related = ["bug-219ca7", "bug-390c5c", "bug-2c7ce7"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn two_processes_rows_count_once_toward_the_day' crates/roko-learn/src && grep -rqw 'fn a_chat_turns_own_spend_counts_toward_the_day' crates/roko-cli/src && grep -rqw 'fn a_chat_hosts_runs_spend_one_day_together' crates/roko-serve/src && cargo test -p roko-learn --lib spend_ceilings::tests::two_processes_rows_count_once_toward_the_day && cargo test -p roko-cli --lib a_chat_turns_own_spend_counts_toward_the_day && cargo test -p roko-serve --lib a_chat_hosts_runs_spend_one_day_together"

[closed]
at = 2026-12-31
at_ts = "2026-12-31T00:02:40Z"
commit = "21d84218d"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "spend_ceilings.rs two_processes_rows_count_once_toward_the_day: the test binary re-run as a second process appends 300 rows through its own CostsLog while this process appends 300 and admits after each; every read sees its own rows and never less than before, the day ends at exactly 600000 micro-USD against a 0.50 USD ceiling, every line whole (a DayLog re-read mutation fails it: 90.30 USD, reverted). chat_inline/tests.rs a_chat_turns_own_spend_counts_toward_the_day: a 0.01 USD Claude CLI turn writes one chat row, the next turn and a new session are refused on budget.max_daily_usd. mcp.rs a_chat_hosts_runs_spend_one_day_together: two 0.60 USD prompt runs, the third run_prompt refused (1.2000 spent today). Suites: roko-learn 1125, roko-serve 1197 (no-fail-fast), roko-cli 4419 passed, 0 failed; clippy clean."
+++

## Problem

`[budget] max_daily_usd` is read from `.roko/learn/costs.jsonl` again before each admission
(`roko_learn::spend_ceilings::DailyCeiling`, an incremental `costs_log::DayLog`), so the code says three things
that had no test of their own:

- another process's spend counts: the existing `spend_another_process_records_during_the_run_counts`
  (graph_task_dispatch/budget.rs) appends the "other" row from the same process, so neither the cross-process
  append lock nor the incremental reader under a concurrent writer (a line read half-written) was exercised;
- a chat turn's own cost reaches the log, where the ceiling reads it (chat_session.rs `record_cli_turn`): every
  chat day-ceiling test seeded the log by hand, so a turn whose row did not land, or landed elsewhere, still
  passed;
- a chat host's runs over `/mcp` are capped "together by the day" (routes/mcp.rs `refuse_spent_day`): the one
  test seeds the log by hand and never shows a host's earlier run counting toward its next, nor a run starting
  under the ceiling.

## Why it matters

TQ-10 (round 4 test-quality audit): spend is where a second writer or a second host costs money; the round-3
fixes (bug-219ca7, bug-390c5c, bug-2c7ce7) were tested with hand-seeded logs.

## Where

- `crates/roko-learn/src/spend_ceilings.rs`: `two_processes_rows_count_once_toward_the_day`.
- `crates/roko-cli/src/chat_inline/tests.rs`: `a_chat_turns_own_spend_counts_toward_the_day`.
- `crates/roko-serve/src/routes/mcp.rs`: `a_chat_hosts_runs_spend_one_day_together` (and `HeldPlans::spending`,
  a test runtime whose prompt runs record their cost as a run does).

## Current state

The code does what it says: all three tests pass on main's code.

## Plan

- Two writers: the test re-runs itself as a second process that appends 300 $0.001 rows through its own
  `CostsLog` while this process appends 300 and admits after each; every read sees at least this process's own
  rows and never less than the one before, the day ends at exactly $0.60 against a $0.50 ceiling (this process
  alone spends $0.30), and every line of the log is one whole row.
- Chat: a $0.01 Claude CLI turn under `max_daily_usd = 0.01` writes one `role = chat` row; the next turn, and a
  new session's first, are refused on `budget.max_daily_usd` before the model runs.
- MCP host: each prompt run spends $0.60 of a $1.00 day; the first two start, the third `run_prompt` is refused
  with `$1.2000 spent today` and never starts.

## Done when

The three tests pass; the `[[verify]]` command passes.

## Notes

ACP's prompts (roko-acp) have the same shape as chat (a prompt's own row then the day) and are not covered here.
