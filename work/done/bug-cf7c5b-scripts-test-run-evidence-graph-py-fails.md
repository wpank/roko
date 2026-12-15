+++
id = "bug-cf7c5b"
kind = "bug"
title = "scripts/test_run_evidence_graph.py fails 2 of 9 against a fresh roko: the collector calls a passing run's bundle invalid (exit 125) in a workspace with an old run's events, and the helper model's retry diagnosis reaches events.jsonl"
status = "done"
triage = "verified"
severity = "p2"
size = "S"
subsystem = ["roko-cli/evidence"]
created = 2026-12-09
updated = 2026-12-15
last_verified = 2026-12-15
last_verified_rev = "6a903d02f"
source = "refactor round 2026-12-09, worker NB1 (found while adding the Python tools CI job)"
discovered_from = "audit:tmp/refactor-2026-12-09/audit/repo.md#REPO-13"
anchors = ["scripts/test_run_evidence_graph.py", "scripts/run_evidence.py", "crates/roko-cli/src/graph_task_dispatch/retry_feedback.rs"]
links = { depends_on = [], blocks = [], related = ["gap-48a705"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "cargo build -p roko-cli && ROKO_BIN=target/debug/roko python3 -m unittest scripts/test_run_evidence_graph.py"

[closed]
at = 2026-12-15
at_ts = "2026-12-15T14:02:58Z"
commit = "6a903d02f"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-15T12:26:07Z"
forced = false
evidence = "The suite passes, 11 tests, against a roko built from the branch (rcargo build -p roko-cli, then the verify python part as written under env -i with a scratch HOME and TMPDIR). At main it failed 3 of 9, not 2: (1) resumed and fresh bundles were invalid because validate_events_jsonl counted the run ids in the run trend buckets (efficiency_trend_updated, gap-de0e96); the collector counts each line under its own run (line_run_ids), 1fd79a6bc. (2) A v5 checkpoint has no costs.json (find-b6a2af); the collector reads the spend from the committed generation (graph_plan_spend) and the test checks that, 1fd79a6bc. (3) The helper model retry diagnosis reached the --log-file; logged_event digests retry_feedback diagnosis and errors and the knowledge_written lesson, 6a903d02f. The verify passed a relative ROKO_BIN that the tests resolved inside each workspace; the suite makes it absolute, 002d898bf. Red first: the suite on main, two new collector units against main collector, and the new event_log unit test without the fix."
+++

## Problem

`scripts/test_run_evidence_graph.py` fails 2 of its 9 tests against a roko built from main
(f042f6fac plus the layer-check move, which touches no run code), run on 2026-12-09 with
`ROKO_BIN=target/debug/roko python3 -m unittest scripts/test_run_evidence_graph.py` under `env -i`
with a scratch HOME (about 25 s, no provider: the claude_cli provider is
`plans/portal-programme/_harness/fake-claude`):

1. `test_bundles_hold_only_their_own_run`: in a workspace seeded with an old run's
   `.roko/state/status.json` and two `.roko/events.jsonl` lines, the collector (`scripts/run_evidence.py`)
   exits 125 after the first run of plan `one` (`[evidence] terminal=evidence_invalid exit=125
   valid=False`), although the run itself passed ("task 1 passed · 1 try"). The test expects 0 for all
   three runs (first, resumed, `--fresh`).
2. `test_gate_timeout_timing_and_kind_agree_and_the_ledger_is_checked`: `assert_derived_only` finds the
   model's text ("Wrote the requested artifacts.") in the bundle's `events.jsonl`, in the
   `dashboard.retry_feedback` event's `diagnosis` field. The fake model answers every call with that text,
   so this is the helper model's diagnosis that `graph_task_dispatch/retry_feedback.rs` attaches for the
   next attempt; the test's rule is that the event log carries no model output (sizes and hashes only, as
   `agent_output` and `gate_result` do).

## Why it matters

The suite is the end-to-end check that a Graph run's evidence bundle validates and leaks no model
output. No CI job runs it (it needs a prebuilt roko; gap-48a705 added a job for the cheap tool suites
and left this one out), so it went red unnoticed.

## Where

- `scripts/test_run_evidence_graph.py` (the two tests), `scripts/run_evidence.py` (the collector and its
  validation).
- `crates/roko-cli/src/graph_task_dispatch/retry_feedback.rs` and the code that emits
  `retry_feedback` dashboard events (the `diagnosis` field).

## Current state

Not investigated beyond the failure output. The collector's `summary.json` for case 1 names the invalid
part; the test deletes its workspace, so rerun the single test with its workspace kept to read it.

## Plan

1. Rerun each failing test alone, keep the workspace, read `summary.json` / `events-validation.json`.
2. Decide per case whether the code or the test is wrong: for case 2, whether a helper model's diagnosis
   may appear in `events.jsonl` (then the test needs a different rule) or must be reduced to a size and
   hash like `agent_output` (then the emitter changes).
3. Once green, run the suite in a CI job that already builds roko (for example after the canaries, with
   `ROKO_BIN` pointing at the built binary).

## Done when

The suite passes against a fresh roko build, and the verify command passes.

## Notes

Found by worker NB1 (refactor round 2026-12-09) while adding the Python tools job; not fixed there.
