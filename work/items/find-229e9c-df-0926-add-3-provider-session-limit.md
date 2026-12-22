+++
id = "find-229e9c"
kind = "finding"
title = "Provider session-limit refusals retried as ordinary task failures"
status = "open"
triage = "verified"
severity = "p3"
goal = "core"
subsystem = ["roko-agent/provider"]
created = 2026-09-26
updated = 2026-12-22
last_verified = 2026-12-22
last_verified_rev = "0fce7fe60"
source = "tmp/dogfood/2026-09-25-portal-programme-run.md#Addendum 3 — 2026-09-26: plan 02, and a hard stop"
discovered_from = "audit:tmp/dogfood/2026-09-25-portal-programme-run.md#Addendum 3 — 2026-09-26: plan 02, and a hard stop"
anchors = ["crates/roko-agent/src/provider/error_classify.rs::detect_provider_exhaustion", "crates/roko-cli/src/graph_task_dispatch/failover.rs::run_bridge_with_failover", "crates/roko-cli/src/graph_task_dispatch/failover.rs::no_usable_provider", "crates/roko-graph/src/cells/task_executor.rs::another_attempt_can_pass", "crates/roko-core/src/config/routing.rs::RoutingConfig"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -q 'fn exhausted_only_provider_waits_for_reset' crates/roko-cli/src/graph_task_dispatch.rs && cargo test -p roko-cli --lib exhausted_only_provider_waits_for_reset"
+++
Claude CLI 'session limit' exits (exit 1 in ~2s) were retried three times, then FailFast skipped dependents; refusal/limit errors should be classified and paused rather than consuming retries.

Imported without verification from:
- `tmp/dogfood/2026-09-25-portal-programme-run.md#Addendum 3 — 2026-09-26: plan 02, and a hard stop`

How to verify: Check error classification for session/rate-limit messages.

Partly fixed (checked 2026-09-28 against 3d0ee4d02): 725f21e05 classifies session and usage-limit refusals as provider exhaustion (roko-agent/src/provider/error_classify.rs:14-18, :62-66 detect_provider_exhaustion). On the Graph path, run_bridge_with_failover (graph_task_dispatch.rs:4223-4325) quarantines the provider until its reset via health_registry.record_exhaustion (:4292-4295) and fails over to the next candidate in the same attempt, so no retry is burned. What remains: when no other usable provider exists (or --model pins one), failover_model returns an error (:4324) and the attempt fails with what the doc calls a non-retryable error (:4220-4222). The run does not pause until the reset window, so FailFast still skips dependents.

Re-checked 2026-09-29: unchanged since 725f21e05; line refs moved (run_bridge_with_failover is now graph_task_dispatch.rs:4696-4798). Still open: when the only usable provider is exhausted, or --model pins it, the attempt fails immediately with the non-retryable provider_exhausted error. The run does not pause until the provider's reset time, so FailFast still skips dependents.

## Notes

- 2026-10-01 (wk-tiers): blocked, code unchanged. The premise holds at `ebdc0f5d5`: when every candidate is out of
  usage (or `--model` pins it), `run_bridge_with_failover` returns the non-retryable `provider_exhausted` error
  (`failover.rs::no_usable_provider`), and `TaskExecutorCell` surfaces it without a retry.
  - An in-attempt wait is not a fix. A Claude session limit resets hours later, and the attempt's stall watchdog
    cancels a silent attempt after `task_stall_secs` (300 s): the wait would burn a retry as a stall, and then fail
    the same way.
  - Pausing needs a product decision: how long a run may wait for a reset (session limits reset in hours, weekly
    ones in days), and whether the whole plan pauses or only the task.
  - Next step once decided: add `[routing] max_exhaustion_wait_secs` (default 0 = today's behaviour). On an
    all-exhausted refusal within that bound, return a typed "retry at <reset>" outcome. The plan runner then pauses
    the plan (as `roko plan pause` does), shows the reset in the TUI and resumes it, instead of holding an attempt
    open. The test `exhausted_only_provider_waits_for_reset` named in `[[verify]]` belongs with that change.

2026-10-15 decision (Will delegated it to the coordinator's recommendation, tmp/status-quo/2026-10-15/DECISIONS-2026-10-15.md, decision 9; he can veto it): The plan pauses, not the task, and waiting is opt-in. Add [routing] max_exhaustion_wait_secs with default 0, which keeps today's behaviour: stop with the non-retryable provider_exhausted error and burn no retries. When it is set and every candidate is exhausted, the dispatcher returns a typed 'retry at <reset>' outcome. The plan runner then pauses the plan as roko plan pause does, shows the reset time, and resumes at the reset only if the reset falls within the bound; otherwise it stops as today. No attempt is held open while waiting. The item stays open with its verify (exhausted_only_provider_waits_for_reset). Why: All-exhausted refusals already end as provider_exhausted without a retry (crates/roko-cli/src/graph_task_dispatch/failover.rs:884, no_usable_provider; run_bridge_with_failover at :288). The 2026-10-01 note shows an in-attempt wait is wrong: the 300 s stall watchdog would cancel it and burn a retry. A plan-level pause reuses the existing pause and resume path and keeps dependents from failing on the same exhausted provider. A default of 0 changes nothing for anyone who doesn't opt in, so the change is reversible and costs no spend. If vetoed: With a task-level pause instead, the task waits while the rest of the plan continues, and a held attempt must survive the stall watchdog. With 'not now', the item is parked and runs keep stopping at a session limit.

Checked 2026-10-27: 2026-10-26 sweep: Will's 2026-10-15 decision (max_exhaustion_wait_secs, plan-level pause) has not been implemented; no config field or test exists yet.

2026-12-22 sweep: unchanged at 0fce7fe60. 904173a2b made harness stops typed (HarnessStop::NoRung and RungAllowance), but an all-exhausted refusal is still a non-retryable Gateway error and still ends the task. c9a448844 deleted ProviderAdapter::classify_error but kept error_classify.rs::detect_provider_exhaustion (now at :512). The line anchor task_executor.rs:844 is stale; the retry decision is task_executor.rs::another_attempt_can_pass.
