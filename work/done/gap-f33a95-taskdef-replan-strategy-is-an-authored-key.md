+++
id = "gap-f33a95"
kind = "gap"
title = "TaskDef.replan_strategy is an authored key nothing reads, typed by a dead ReplanStrategy enum"
status = "done"
triage = "verified"
severity = "p3"
size = "S"
subsystem = ["roko-cli/task_parser"]
created = 2026-12-09
updated = 2026-12-09
last_verified = 2026-12-09
last_verified_rev = "935761a73"
source = "tmp/refactor-2026-12-09/audit/cli-plan.md#PLAN-13"
discovered_from = "audit:tmp/refactor-2026-12-09/audit/cli-plan.md"
anchors = ["crates/roko-cli/src/task_parser.rs::TaskDef", "crates/roko-cli/src/orchestrator/replan.rs::ReplanStrategy"]
links = { depends_on = [], blocks = [], related = ["gap-de1e18"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rqwE 'replan_strategy:|ReplanStrategy' crates/roko-cli/src crates/roko-cli/tests && grep -rqw 'fn replan_strategy_parses_and_is_a_plan_043_warning' crates/roko-cli/src && cargo test -p roko-cli --lib replan_strategy_parses_and_is_a_plan_043_warning"

[closed]
at = 2026-12-09
at_ts = "2026-12-09T18:50:19Z"
commit = "d5538fe44"
by = "commit trailer"
executor = "claude-agent"
forced = false
evidence = "Dropped TaskDef/TaskDefSerde replan_strategy, its TASK_KEYS entry and 23 None literals; deleted ReplanStrategy and ReplanResult from orchestrator/replan.rs (the ledger's request types stay). The key still parses and plan validate warns once (PLAN_043): replan_strategy_parses_and_is_a_plan_043_warning. Checked: fmt --check clean; clippy -p roko-cli -p roko-execution --no-deps -D warnings clean; cargo test -p roko-execution 161 passed; cargo test -p roko-cli --no-fail-fast 0 failed (lib 3957 passed, all 72 integration test binaries and the doctests pass)."
+++

## Problem

`TaskDef.replan_strategy` is an authored tasks.toml key that nothing reads: every production constructor sets it to
`None` and `rg '\.replan_strategy\b'` finds only the serde copy and a test. It is typed by
`orchestrator::replan::ReplanStrategy`, one of two unrelated enums of that name (roko-execution's
`replan_controller::ReplanStrategy` is the other). Most of `orchestrator/replan.rs` (`ReplanStrategy`,
`ReplanResult`) has no user.

## Why it matters

An author who writes `replan_strategy = "decompose"` gets a valid plan and no behaviour, and `plan validate` does not
say so.

## Where

`crates/roko-cli/src/task_parser.rs` (`TaskDef`, `TaskDefSerde`, `TASK_KEYS`), `crates/roko-cli/src/orchestrator/replan.rs`,
and every `TaskDef` literal (`replan_strategy: None`).

## Plan

Drop the field and the `TASK_KEYS` entry: the key still parses (the task table does not deny unknown fields), and
`plan validate` warns once that plan run ignores it (PLAN_043). Delete `ReplanStrategy` and `ReplanResult`; keep the
plan-revision request types, which `runner::persist::ReplanLedgerSnapshot` records (that ledger is RUN-09's to delete).

## Done when

The `[[verify]]` passes: no `replan_strategy` field or `ReplanStrategy` in roko-cli, and the PLAN_043 test passes.

## Notes

Found by the 2026-12-09 refactor audit (tmp/refactor-2026-12-09/audit/cli-plan.md, PLAN-13). The audit's "delete
`FailureDisposition`, `PlanRevisionEvidence`" does not hold while `PlanRevisionRequest` lives: they are its fields.
gap-de1e18 (wire roko-execution's `ReplanController`) is unaffected.
