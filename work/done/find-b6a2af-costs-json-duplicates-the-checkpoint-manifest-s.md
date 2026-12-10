+++
id = "find-b6a2af"
kind = "finding"
title = "costs.json duplicates the checkpoint manifest's committed generation, yet a missing costs.json blocks a resume or throws committed progress away"
status = "done"
triage = "verified"
severity = "p2"
size = "M"
subsystem = ["roko-cli/graph_checkpoint"]
created = 2026-12-10
updated = 2026-12-10
last_verified = 2026-12-10
last_verified_rev = "104109cd7"
source = "tmp/refactor-2026-12-09/audit/cli-exec.md#EXEC-04"
anchors = ["crates/roko-cli/src/graph_checkpoint.rs::GraphCostLedgerCheckpoint", "crates/roko-cli/src/graph_checkpoint.rs::CommittedGeneration", "crates/roko-cli/src/graph_checkpoint.rs::prepare_graph_checkpoint_for_run"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn a_v5_checkpoint_resumes_without_its_cost_ledger' crates/roko-cli/src/ && grep -rqw 'fn a_v4_checkpoint_keeps_the_raised_ceiling_its_ledger_held' crates/roko-cli/src/ && cargo test -p roko-cli --lib graph_checkpoint"

[closed]
at = 2026-12-10
at_ts = "2026-12-10T00:02:01Z"
commit = "104109cd7"
by = "commit trailer"
executor = "claude-agent"
forced = false
evidence = "104109cd7: checkpoint schema v5, CommittedGeneration holds raised_ceiling_micro_usd, GraphCostLedgerCheckpoint commits through the commit point with no file, set_aside_uncommitted/rebind/write_cost_ledger_atomic deleted; v2/v3 read costs.json, v4 takes the ceiling from it when present. a_v5_checkpoint_resumes_without_its_cost_ledger and a_v4_checkpoint_keeps_the_raised_ceiling_its_ledger_held pass; rcargo test -p roko-cli --lib graph_checkpoint/plan_status_view/budget/diagnose 172 passed; graph_budget_resume and five other checkpoint integration tests pass"
+++

## Problem

Since checkpoint schema v4 every cost persist wrote `.roko/state/graph/<plan>/costs.json` and then committed the same
`spent_micro_usd`, `reserved_micro_usd` and `holds` into the manifest's committed generation
(`GraphCostLedgerCheckpoint::persist` -> `CheckpointCommits::commit_cost`). On load the file's values were thrown away
for the manifest's (`GraphCostLedgerCheckpoint::load`); its identity fields (plan_id, graph_fingerprint, run_id)
duplicated the manifest's. The only field the manifest lacked was the raised ceiling (`roko plan budget raise`,
backlog 2118). Yet a matched manifest whose `costs.json` was missing refused to resume ("references missing Activity
log or cost ledger ... use --fresh or --force-resume"), and `--force-resume` then set the checkpoint aside and started
fresh, throwing away committed progress the manifest fully describes. `set_aside_uncommitted` and `rebind` existed only
to keep the duplicate in step.

## Why it matters

Two stores of one number, with code to reconcile them and a failure mode (a lost or garbled ledger) that the commit
protocol (gap-dc1d16) already makes unnecessary; every crash-recovery argument had to consider both files. Audit
finding EXEC-04.

## Where

`crates/roko-cli/src/graph_checkpoint.rs`: `CommittedGeneration`, `GraphCostLedgerCheckpoint`, `CheckpointCommits`,
`prepare_graph_checkpoint_for_run`, `resume_checkpoint`, `create_fresh_checkpoint`, `read_manifest`,
`checkpoint_match`, `preview_graph_checkpoint`, `inspect_canonical_checkpoint`.

## Current state

See the closing commit.

## Plan

1. Add `raised_ceiling_micro_usd: Option<u64>` to `CommittedGeneration` (serde default, skipped when none) and commit
   it with every cost commit.
2. Schema v5: the manifest is the only cost store. New checkpoints write no `costs.json` and an empty `cost_ledger`.
3. Read old files: a v2/v3 manifest (no committed generation) still takes its cost from `costs.json`, which it requires;
   a v4 manifest takes spend, reservation and holds from its committed generation and the raised ceiling from its
   `costs.json` when that file is there and matches the checkpoint (else none). A missing `costs.json` no longer
   blocks a v4 or v5 resume.
4. Delete the ledger writes, `set_aside_uncommitted` and `rebind`.

## Done when

A v5 checkpoint whose `costs.json` is gone (or corrupt) resumes with its spend, holds and raised ceiling; a v4
checkpoint written by an older binary resumes with the raised ceiling its `costs.json` held; the existing resume and
crash-recovery tests pass.

## Notes

Readers of the new shape: spend, reservation, holds and the raised ceiling are under `committed` in `checkpoint.json`
(`committed.raised_ceiling_micro_usd`, absent when never raised). serve and the Hermes plugin never read `costs.json`.
A binary that only knows schema v4 refuses to resume a v5 checkpoint (fail closed: "schema version 5 is unsupported")
and needs `--fresh`; its status readers, which parse only `status`, `run_id`, `extensions` and `committed`, still read
it.
