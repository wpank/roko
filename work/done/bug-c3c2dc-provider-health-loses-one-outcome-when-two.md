+++
id = "bug-c3c2dc"
kind = "bug"
title = "Provider health loses one outcome when two processes record the same provider at once: record_provider_outcome_at loads outside the lock and the save keeps the newer record, not the sum"
status = "done"
triage = "verified"
severity = "p3"
size = "S"
subsystem = ["roko-learn/provider_health"]
created = 2026-12-10
updated = 2026-12-16
last_verified = 2026-12-16
last_verified_rev = "b967b68b4"
source = "tmp/refactor-2026-12-09/audit/learn.md#LEARN-17"
anchors = ["crates/roko-learn/src/model_call_feedback.rs::record_provider_outcome_at", "crates/roko-learn/src/provider_health.rs::ProviderHealthRegistry::save"]
links = { depends_on = [], blocks = [], related = ["bug-cfe0be"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn two_processes_recording_one_provider_lose_no_outcome' crates/roko-learn/src && cargo test -p roko-learn --lib two_processes_recording_one_provider_lose_no_outcome"

[closed]
at = 2026-12-16
at_ts = "2026-12-16T17:52:51Z"
commit = "b967b68b4"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-16T15:15:48Z"
forced = false
evidence = "b967b68b4: a ProviderHealthRegistry keeps the outcomes it recorded since its last save and a save applies them in order to the records on file inside the locked JSON transaction (ProviderHealth::apply: every outcome counts; a late one moves no circuit a newer outcome set, keeping bug-cfe0be). record_provider_outcome_at records in one transaction (record_outcome_in_file). Red first on 7af3bd6a6: two_processes_recording_one_provider_lose_no_outcome counted 6 of 7 requests and concurrent_recorders_count_every_outcome 15 of 40. After: both pass, roko-learn lib 1254 passed, all 226 workspace test binaries 15479 passed with one failure that main has too (runner_integration agent_contract_check_pre_execution_rejects_unknown_tool). File format unchanged."
+++

## Problem

`model_call_feedback::record_provider_outcome_at` loads `provider-health.json` outside the lock (`load_or_new`),
records one outcome in memory and saves through `ProviderHealthRegistry::save` → `save_snapshot`, a locked
transaction whose `merge_snapshot` keeps, per provider, the record whose latest outcome is newer. Two processes that
load `total_requests = 5` for provider X and each record one failure both save 6; the file ends at 6, not 7, and
`consecutive_failures` loses an increment the same way. bug-cfe0be fixed cross-provider clobbering, not same-provider
increments.

## Why it matters

The circuit breaker can trip one failure late when roko serve's model-call surface and a plan run hit the same failing
provider at once, and two `.roko/learn` stores solve one problem with two merge policies (the cascade router merges
deltas against the baseline it loaded, `cascade_router.rs` around 2840-2873). Audit finding LEARN-17
(`tmp/refactor-2026-12-09/audit/learn.md`).

## Where

`crates/roko-learn/src/model_call_feedback.rs::record_provider_outcome_at`,
`crates/roko-learn/src/provider_health.rs::ProviderHealthRegistry::save` (`save_snapshot`, `merge_snapshot`).

## Current state

Unchanged as of 2026-12-10 (de3698b09). Not reached in the refactor round's RE1 pass.

## Plan

1. Red first: two registries load the same file, each records one failure for X, both save; expect
   `total_requests` +2 and `consecutive_failures` +2 (`two_processes_recording_one_provider_lose_no_outcome`).
2. Do the record inside the transaction: `roko_fs::with_locked_json_transaction(&path, |snapshot| apply the outcome
   to snapshot.providers[provider])` instead of load, record, save.
3. Long-lived registries (serve) keep `save`, but merge deltas against the counts they loaded, as the cascade router
   does.

## Done when

`[[verify]]` passes. The file format does not change.

## Notes

Provider health is written by agent exec (`learning_helpers::record_persisted_provider_outcome`), chat and Graph
dispatch.

2026-12-16 (R2-8, refactor round 2): fixed. A registry no longer saves its records: it keeps the outcomes it recorded
since its last save, and a save applies them, in order, to the records on file inside the file's locked transaction
(`ProviderHealth::apply`). An outcome always counts; it moves the streak and the circuit only when the file holds no
later outcome of the other kind, so an outcome saved late never undoes a newer trip (bug-cfe0be's guarantee). A
process without a registry records one outcome in one transaction (`record_outcome_in_file`, which
`record_provider_outcome_at` now calls). Red first on 7af3bd6a6: `two_processes_recording_one_provider_lose_no_outcome`
counted 6 of 7 requests, and `concurrent_recorders_count_every_outcome` (8 threads, 40 failures) 15 of 40. The file
format is unchanged. A registry that recorded nothing now writes nothing, which also removes most of bug-6f70e8.
