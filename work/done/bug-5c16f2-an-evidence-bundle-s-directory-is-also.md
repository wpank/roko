+++
id = "bug-5c16f2"
kind = "bug"
title = "An evidence bundle's directory is also the run's own record directory, so a FAST run's provenance manifest is never written and its run records land in the bundle"
status = "done"
triage = "verified"
severity = "p2"
goal = "tooling"
size = "S"
subsystem = ["scripts/run_evidence"]
created = 2026-12-15
updated = 2026-12-16
last_verified = 2026-12-16
last_verified_rev = "7ac2c08ed"
source = "refactor round 2 (R2-N1 docs) while writing docs/v3 pages for gap-de6f67"
discovered_from = "gap-de6f67"
anchors = ["scripts/run_evidence.py", "crates/roko-cli/src/graph_execution/run_manifest.rs"]
links = { depends_on = [], blocks = [], related = ["bug-cf7c5b", "gap-de6f67"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -q 'def test_fast_run_keeps_its_provenance_manifest' scripts/test_run_evidence_graph.py && ROKO_BIN=target/debug/roko python3 -m unittest -k test_fast_run_keeps_its_provenance_manifest scripts/test_run_evidence_graph.py"

[closed]
at = 2026-12-16
at_ts = "2026-12-16T17:02:55Z"
commit = "7ac2c08ed"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-16T15:16:17Z"
forced = false
evidence = "Bundles live in .roko/evidence (7ac2c08ed): RokoLayout::evidence_dir, the collector and dev.sh default to it, roko-serve find_bundle_dir and roko-fs evidence scan look there, so a FAST run keeps its roko.run_manifest/1 and attempts in .roko/runs/<run id> and the bundle holds only the collector files. Red first: test_fast_run_keeps_its_provenance_manifest (dev.sh fast on the fake agent) read the collector manifest (2, None) in the run dir and now passes; the roko-fs and roko-serve tests failed and pass. scripts/test_run_evidence_graph.py passes 14 tests against a fresh roko-cli build; roko cache status on a fixture counts the bundle, not the run records."
+++

## Problem

`scripts/run_evidence.py` names a bundle `<bundle-root>/<UTC time>-<label>-<8 hex>` (default bundle root
`.roko/runs`), exports that name as `ROKO_EVIDENCE_RUN_ID`, and writes its own `manifest.json` (integer
`schema_version`, no `kind`) into the directory before the command starts. A Graph plan run takes
`ROKO_EVIDENCE_RUN_ID` as its run id (`graph_execution/event_log.rs`, `graph_run_id`), and keeps its per-run records
in `.roko/runs/<run-id>/` (`attempts.jsonl`, `decisions.jsonl`, `exposures.jsonl`, `predictions.jsonl`,
`census.json`, `manifest.json`). So with the default bundle root the bundle directory and the run's record directory
are the same directory:

- `RunManifestRecorder::open` (`crates/roko-cli/src/graph_execution/run_manifest.rs`) loads `manifest.json` as a
  `RunProvenanceManifest`, whose `schema_version` is a string and `kind` is required; the collector's file does not
  parse, so roko logs `run manifest unreadable; not recording this invocation` and the run's provenance manifest is
  never written for a FAST or `run-evidence` run;
- the run's record files are written into the bundle, which the collector neither expects nor validates.

Found by reading the code (static); no run was made.

## Why it matters

Every `./dev.sh fast` run loses its run provenance (harness, config hash, prices, invocations), which the learning
and replay tools read, and the bundle mixes two writers' files.

## Where

`scripts/run_evidence.py` (bundle naming, `--bundle-root` default), `crates/roko-cli/src/graph_execution/run_manifest.rs`
(`open`), `crates/roko-learn/src/telemetry/manifest.rs` (`load`), `crates/roko-cli/src/graph_execution/event_log.rs`.

## Plan

Give the two writers different directories: a default bundle root outside `.roko/runs` (for example
`.roko/evidence`), or a run id for the run that differs from the bundle's name (keep the evidence id in a field the
collector matches on). Update `dev.sh`, `roko cache` (which scans `.roko/runs/*` for evidence), the serve run routes
that look for bundles under `.roko/runs/<id>`, and docs/v3/depth/31-self-hosting/08-evidence-bundles.md.

## Done when

A FAST run on a fixture plan leaves a parseable `RunProvenanceManifest` for the run and a bundle that holds only the
collector's files; `scripts/test_run_evidence_graph.py` checks both.
