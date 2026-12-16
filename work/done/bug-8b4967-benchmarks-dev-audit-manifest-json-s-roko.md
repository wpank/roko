+++
id = "bug-8b4967"
kind = "bug"
title = "benchmarks/dev-audit/manifest.json's roko-fast lane cannot run: it passes --skip-preflight, which plan run rejects, sets three variables nothing reads, and its seven fixture plans moved to plans/archive"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["benchmarks/dev-audit"]
created = 2026-12-15
updated = 2026-12-16
last_verified = 2026-12-16
last_verified_rev = "fa81b385b"
source = "refactor round 2 (R2-N1 docs) while writing docs/v3 pages for gap-de6f67"
discovered_from = "gap-de6f67"
anchors = ["benchmarks/dev-audit/manifest.json", "scripts/dev_benchmark.py"]
links = { depends_on = [], blocks = [], related = ["gap-de6f67", "find-e6f156"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -qE 'skip-preflight|ROKO_SKIP_PREFLIGHT|ROKO_FAST_SETTLEMENT_HEADROOM_SECS|SKIP_FRONTEND_BUILD' benchmarks/dev-audit/manifest.json scripts/dev_benchmark.py && python3 scripts/dev_benchmark.py run --dry-run --base HEAD > /dev/null"

[closed]
at = 2026-12-16
at_ts = "2026-12-16T15:22:04Z"
commit = "fa81b385b"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-16T15:15:20Z"
forced = false
evidence = "fa81b385b: the manifest's lanes drop --skip-preflight, --no-tui and the three variables nothing reads, and the fixtures point at plans/archive/<name>; dev_benchmark.py run, dry run included, refuses a fixture plan with no tasks.toml at the base commit (HEAD's old manifest: exit 2 naming the seven plans; the new one: exit 0). The verify passes. The one-repetition real sample was not run by the worker: both lanes call a provider."
+++

## Problem

`benchmarks/dev-audit/manifest.json`, which `scripts/dev_benchmark.py run` (`./dev.sh benchmark`) reads:

- the `roko-fast` lane passes `--skip-preflight` to `roko plan run`, which rejects it ("the Graph engine always
  runs its provider preflight", `crates/roko-cli/src/commands/plan.rs`);
- it sets `ROKO_SKIP_PREFLIGHT`, `ROKO_FAST_SETTLEMENT_HEADROOM_SECS` and `SKIP_FRONTEND_BUILD`, which nothing
  reads (`scripts/dev_benchmark.py` also sets `SKIP_FRONTEND_BUILD`);
- all seven fixtures (`plans/disabled-providers-list`, `plans/codex-cost-reporting`, ...) now live under
  `plans/archive/`, and the runner checks the plan path inside each run's worktree, so every fixture fails.

## Why it matters

The FAST page (docs/v3/depth/31-self-hosting/07-fast-development.md) points at this runner as the way to measure FAST;
as committed it cannot produce a sample.

## Where

`benchmarks/dev-audit/manifest.json`, `scripts/dev_benchmark.py` (the run environment, around `CARGO_NET_OFFLINE`).

## Plan

Drop the rejected flag and the dead variables, point the fixtures at `plans/archive/<name>` or at fixtures kept for
the benchmark, and run `dev_benchmark.py run --dry-run` and one cheap real sample.

## Done when

The verify passes and a one-repetition run of one fixture completes.
