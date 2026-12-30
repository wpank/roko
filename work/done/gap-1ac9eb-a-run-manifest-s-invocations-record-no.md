+++
id = "gap-1ac9eb"
kind = "gap"
title = "A run manifest's invocations record no end, outcome or event index: phase 5.1's first invocation failed at 17:20Z, yet the manifest says only 'succeeded' at 20:51Z, and the resume's events sit under serve run 4728d22e, which the manifest doesn't name"
status = "done"
triage = "verified"
severity = "p3"
goal = "truth"
size = "S"
subsystem = ["roko-cli/graph_execution"]
created = 2026-10-27
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "502060c9b"
source = "round-v7 run-analyst (tmp/hermes-roko-v7/findings/run-analyst.md, §11 and the telemetry gaps T13-T16), the lead's ask"
discovered_from = "agent:run-analyst (round v7)"
anchors = ["crates/roko-learn/src/telemetry/records.rs::RunInvocation", "crates/roko-cli/src/graph_execution/run_manifest.rs::RunManifests"]
links = { depends_on = [], blocks = [], related = ["gap-ece700", "bug-b7f6a8"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn each_invocation_records_its_end_and_outcome' crates/roko-cli/src && cargo test -p roko-cli --lib each_invocation_records_its_end_and_outcome"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T15:38:08Z"
commit = "502060c9b"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-30T13:39:51Z"
forced = false
evidence = "RunInvocation records index_run_id, ended_at, outcome and duration_ms, and started_at is when the process accepted the run (roko-learn telemetry/records.rs). RunPart (roko-cli graph_execution/run_manifest.rs) records each part with the index its events go to and ends it with the duration_ms its run_completed says; a plan run again within one process ends its part there. A dead part ends at the run last sign of life (record_interruption), on resume and in serve settle, whose run_completed row goes to that part own index. each_invocation_records_its_end_and_outcome passes (phase 5.1 shape: inv 1 failed under the run id, inv 2 succeeded under its own index; each part duration_ms equals its index run_completed duration_ms); a_part_records_its_end_and_a_rerun_splits_it, a_dead_resume_ends_in_its_own_index_with_its_own_run_time and the roko-learn manifest tests pass. Old manifests read with the new fields None. Spend per invocation (optional step 3) not recorded."
+++

## Problem

A run manifest's `invocations` records when each process started, its harness and its config. It doesn't record
when the invocation ended, how, or where its events went.

**Undertow's phase 5.1** (run 814a7340):
- Invocation 1 (74c3594bc) failed at 17:20:47Z, when T2 was exhausted on a stale range.
- Invocation 2 resumed it on 2ca53cb61 and succeeded at 20:51:29Z.
- The manifest's only end is `closed: succeeded, 20:51:29Z`. Invocation 1's failure survives only as the
  `run_completed` event in its own event index.
- Invocation 2 ran as serve run 4728d22e, whose events are indexed under that id (`events-by-run/<sha256(4728d22e…)>`),
  and the manifest doesn't name it. The run-analyst found it by searching the indexes; phase 4.1's resume
  (6059db44 under 92b8071f) was the same.

## Why it matters

- Per-invocation time, outcome and spend are what a resume's analysis needs: what failed, what the resume carried,
  and how long each took.
- Today they come from the event indexes and the operator's notes.
- Goal: truth.

## Where

- `crates/roko-learn/src/telemetry/records.rs::RunInvocation`, the record.
- `crates/roko-cli/src/graph_execution/run_manifest.rs::RunManifests`, which writes it.

## Plan

1. Add `ended_at` and `outcome` to `RunInvocation`, set when the invocation's process finishes. Use the same
   outcome words as `closed.status`.
2. Add `index_run_id` when the invocation's events are indexed under another run id, such as a serve run.
3. Optionally add `spent_usd` for the invocation alone, beside the carried amount bug-b7f6a8 already records.
4. Test: `each_invocation_records_its_end_and_outcome`.

## Done when

The `[[verify]]` passes, and a resumed run's manifest says when and how each invocation ended and where its events
are.

2026-12-30 (work/r4-resume-time): `RunInvocation` records `index_run_id` (the run id its events are indexed under),
`ended_at`, `outcome` (in `closed.status`'s words: the plan's own end when its close recorded one, else the process's)
and `duration_ms` (the `run_completed.duration_ms` its process published), and its `started_at` is when the process
accepted the run, the instant that duration counts from. A resume that finds the earlier process gone, and serve's
settle, record that part's end at the run's last sign of life (`record_interruption`); serve's `run_completed` row for
it goes to that part's own index, with its own run time. A plan run again within one process ends its part there, so
no stretch counts twice. Spend per invocation (plan step 3, optional) is not recorded. Old manifests read with the new
fields `None`. Test: `each_invocation_records_its_end_and_outcome` (phase 5.1's shape: inv 1 failed, inv 2 under its
own index succeeded; each part's `duration_ms` is its index's `run_completed.duration_ms`).
