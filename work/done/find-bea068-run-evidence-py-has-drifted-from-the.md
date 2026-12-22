+++
id = "find-bea068"
kind = "finding"
title = "run_evidence.py has drifted from the Graph run: it reads spend only from costs.json, slices two Runner-v2 ledgers nothing writes, probes a route that does not exist, and redacts every token count"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["scripts/run_evidence"]
created = 2026-12-15
updated = 2026-12-16
last_verified = 2026-12-16
last_verified_rev = "ea6226352"
source = "refactor round 2 (R2-N1 docs) while writing docs/v3 pages for gap-de6f67"
discovered_from = "gap-de6f67"
anchors = ["scripts/run_evidence.py"]
links = { depends_on = [], blocks = [], related = ["bug-cf7c5b", "gap-de6f67"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -qE 'run-ledger[.]jsonl|/api/providers/health' scripts/run_evidence.py"

[closed]
at = 2026-12-16
at_ts = "2026-12-16T16:07:59Z"
commit = "ea6226352"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-16T15:16:17Z"
forced = false
evidence = "scripts/run_evidence.py reads what a Graph run writes (ea6226352): the default append log is .roko/events.jsonl alone, retries and prompt tokens come from dashboard.retry_feedback and dashboard.prompt_assembled, the Runner-v2 event branches and phase totals are gone, the lifecycle names are run.started and run.completed, the default probe is /api/providers, token counts survive redaction, and SKIP_FRONTEND_BUILD and ROKO_AGENT_SHARED_TARGET left the env allowlist; schema v5 spend was already read by bug-cf7c5b. Red first: two new CollectorUnits tests fail on the old collector and pass now; the verify grep finds nothing."
+++

## Problem

Found while writing docs/v3/depth/31-self-hosting/08-evidence-bundles.md (static reading of `scripts/run_evidence.py`):

1. A plan's spend is read only from `costs.json` (`graph/index.json`'s `cost_usd_ledger`), but checkpoint schema v5
   writes no `costs.json` (spend is in `checkpoint.json`'s committed generation), so every current bundle reports
   `cost_usd_ledger: null` and `costs: {"copied": false, "reason": "absent"}`;
   `scripts/test_run_evidence_graph.py` still reads `plan["costs"]["artifact"]`.
2. `DEFAULT_APPEND_LOGS` slices `.roko/state/run-ledger.jsonl` and `.roko/run-ledger.jsonl`, which nothing writes
   since Runner-v2 went (`roko doctor` lists the first among files no code writes); the metrics still normalize
   Runner-v2 event names no run emits; the comment above them says `.roko/events.jsonl` is written only with
   `--log-file`, but every Graph run writes it (bug-230de6).
3. `DEFAULT_SAFE_GET_PATHS` includes `/api/providers/health`, which is not a route (`/api/providers` and
   `/api/providers/{id}/health` are), so `--require-endpoints-pass` fails unless `--no-default-endpoints` is given.
4. `SECRET_NAME_RE` matches `token` anywhere, so whitelisted ledger fields such as `input_tokens` and
   `output_tokens` always come out `<redacted>` in `graph/ledgers/efficiency.jsonl`.
5. The environment allowlist records `SKIP_FRONTEND_BUILD`, `ROKO_AGENT_SHARED_TARGET` and
   `ROKO_TASK_VERIFY_ONLY`, which have no effect on a Graph run.

## Why it matters

FAST's evidence is what a reviewer reads to judge a run; a null spend, a refused default probe and redacted token
counts make the bundle say less than the run knows.

## Where

`scripts/run_evidence.py` (`GRAPH_LEDGER_LOGS`, `DEFAULT_APPEND_LOGS`, `DEFAULT_SAFE_GET_PATHS`, `SECRET_NAME_RE`,
the Graph state collector), `scripts/test_run_evidence_graph.py`.

## Plan

Read spend from `checkpoint.json` (`committed.spent_micro_usd`) and keep `costs.json` for v4 and older; drop the
Runner-v2 ledgers and event names; fix the seed path; match token-count fields by exact secret-like names; trim the
allowlist. Coordinate with bug-cf7c5b, which changes the same script.

## Done when

The verify passes, and a bundle of a v5 run reports its spend.
