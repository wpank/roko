+++
id = "bug-b8d3cf"
kind = "bug"
title = "An audit check's cost rows always say cost_source unknown, because CheckCall does not carry where its usage came from"
status = "done"
triage = "verified"
severity = "p3"
goal = "truth"
size = "S"
subsystem = ["roko-cli/audit"]
created = 2026-12-28
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "2f228650c"
source = "work/r3-spend-pricing worker, 2026-12-28 (bug-c67afc follow-up)"
discovered_from = "bug-c67afc"
anchors = ["crates/roko-cli/src/audit/worker.rs::CheckCall", "crates/roko-cli/src/graph_task_dispatch/helper_calls.rs::of_check"]
links = { depends_on = [], blocks = [], related = ["bug-c67afc", "gap-73c98e", "gap-dd9c2e"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn an_audit_check_call_says_where_its_usage_came_from' crates/roko-cli/src && cargo test -p roko-cli --lib an_audit_check_call_says_where_its_usage_came_from"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T15:52:51Z"
commit = "2f228650c"
executor = "claude-agent"
via = "manual"
size = "S"
claimed_at = "2026-12-30T13:36:18Z"
forced = false
evidence = "2f228650c: CheckCall::of builds an audit check call from its AgentResult: its usage source (cli_usage on a CLI backend, provider_usage otherwise, estimated, unknown when no usage was reported), a CLI agent own figure, and its turns. B1 SuiteAuthor::write returns the CheckCall (from the dispatch result and its provider kind); B3 Reviewer::cli_backend (from the model provider) lets Costing build each call from its result. SideCall::of_check counts it as from_result counts a helper call: cost_source as reported, call_is_priced with the call own reported and ran facts (a call that ran and reported no usage is unpriced), fallback_priced_as with the CLI figure, and the turns. Red first: an_audit_check_call_says_where_its_usage_came_from (the added verify) failed on the unchanged of_check with cost_source Unknown and priced true for a provider-reported call; green after, with cli_usage for a CLI backend and an unpriced unknown row for a call that answered with no usage. rcargo test -p roko-cli: lib 3644 passed (8 ignored), bin 424 passed, view integration files pass; clippy -D warnings clean."
+++

## Problem

An audit check's model calls write cost rows (role `audit`, `SideCall::of_check` in
`crates/roko-cli/src/graph_task_dispatch/helper_calls.rs`) with `cost_source = "unknown"` always: `CheckCall`
(`crates/roko-cli/src/audit/worker.rs`) carries the call's model, usage and success, not where its usage came
from. A row with tokens and a priced cost then says `cost_source unknown, priced true`, the contradiction
bug-c67afc removed from attempt and helper rows. It also means the no-usage rule (a call that ran and reported no
usage is unpriced) cannot be applied to check calls: `of_check` takes their usage as reported.

## Why it matters

Goal truth: readers of `costs.jsonl` that trust `cost_source` (P1, M1 read only reported usage) leave audit spend
out, and a check call that ran with no usage reported counts as a known $0.

## Where

- `crates/roko-cli/src/audit/worker.rs::CheckCall`
- its builders: `audit/b1.rs`, `audit/b3.rs` (`Costing`), `graph_task_dispatch/audit_select.rs`,
  `graph_task_dispatch/verify_depth.rs`
- `crates/roko-cli/src/graph_task_dispatch/helper_calls.rs::SideCall::of_check`

## Plan

1. Add the usage observation's source (or the `AgentResult`'s `usage_reported` / `call_ran` facts) to `CheckCall`
   where its builders have the result.
2. In `of_check`, map it to `CostSource` as `from_result` does, and price with `CallCost::of`.
3. Test: an audit check call's row says `provider_usage` and is priced; one that ran with no usage is unpriced.

## Done when

No audit cost row with tokens says `cost_source = "unknown"`.
