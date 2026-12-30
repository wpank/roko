+++
id = "bug-b8d3cf"
kind = "bug"
title = "An audit check's cost rows always say cost_source unknown, because CheckCall does not carry where its usage came from"
status = "open"
triage = "verified"
severity = "p3"
goal = "truth"
size = "S"
subsystem = ["roko-cli/audit"]
created = 2026-12-28
updated = 2026-12-30
last_verified = 2026-12-28
source = "work/r3-spend-pricing worker, 2026-12-28 (bug-c67afc follow-up)"
discovered_from = "bug-c67afc"
anchors = ["crates/roko-cli/src/audit/worker.rs::CheckCall", "crates/roko-cli/src/graph_task_dispatch/helper_calls.rs::of_check"]
links = { depends_on = [], blocks = [], related = ["bug-c67afc", "gap-73c98e", "gap-dd9c2e"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn an_audit_check_call_says_where_its_usage_came_from' crates/roko-cli/src && cargo test -p roko-cli --lib an_audit_check_call_says_where_its_usage_came_from"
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
