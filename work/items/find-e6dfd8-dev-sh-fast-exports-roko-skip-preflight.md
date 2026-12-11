+++
id = "find-e6dfd8"
kind = "finding"
title = "dev.sh fast exports ROKO_SKIP_PREFLIGHT and ROKO_FAST_SETTLEMENT_HEADROOM_SECS, which nothing reads, and run_evidence.py probes the deleted /api/projections/catalog"
status = "open"
triage = "verified"
severity = "p3"
goal = "core"
size = "S"
subsystem = ["tooling"]
created = 2026-12-11
updated = 2026-12-11
last_verified = 2026-12-11
source = "refactor round 2026-12-09, worker RH3 (readers), 2026-12-11"
anchors = ["dev.sh", "scripts/run_evidence.py", "docs/v3/31-SELF-HOSTING.md"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -nE 'ROKO_SKIP_PREFLIGHT|ROKO_FAST_SETTLEMENT_HEADROOM_SECS' dev.sh scripts/run_evidence.py docs/v3/31-SELF-HOSTING.md && ! grep -n 'projections/catalog' scripts/run_evidence.py && bash -n dev.sh"
+++

## Problem

`./dev.sh fast` exports `ROKO_SKIP_PREFLIGHT=1` and `ROKO_FAST_SETTLEMENT_HEADROOM_SECS`, and lists them in its
help, but nothing in roko reads either (`grep -rn` over `crates/` finds no reader: `runner/preflight.rs` went in the
refactor round of 2026-12-09, and a Graph run always runs its provider preflight, `--skip-preflight` is rejected).
`scripts/run_evidence.py` allowlists both names in `SAFE_ENV_VALUE_NAMES` and still probes
`GET /api/projections/catalog`, a route deleted earlier. `docs/v3/31-SELF-HOSTING.md` says FAST skips the preflight
with `ROKO_SKIP_PREFLIGHT=1`.

## Why it matters

Variables and probes that do nothing read as controls that work; the docs promise a skip that does not happen.

## Where

`dev.sh` (`cmd_fast`: the help text and the exports), `scripts/run_evidence.py` (`DEFAULT_ENDPOINT_PATHS`,
`SAFE_ENV_VALUE_NAMES`), `docs/v3/31-SELF-HOSTING.md` (the FAST constraints table).

## Current state

Found by the refactor round 2026-12-09 lead; fixed with this item (worker RH3).

## Plan

Delete the two exports and their help lines, the two allowlist names and the deleted route from the collector, and
the docs row.

## Done when

The `[[verify]]` passes and `python3 scripts/test_run_evidence_graph.py` keeps its results.
