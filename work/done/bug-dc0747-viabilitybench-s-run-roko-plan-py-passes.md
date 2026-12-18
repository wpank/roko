+++
id = "bug-dc0747"
kind = "bug"
title = "viabilitybench's run_roko_plan.py passes --max-parallel to roko plan run, which has no such flag (it is --max-parallel-plans or [meta] max_parallel), so every plan-arm run is a usage error"
status = "done"
triage = "verified"
severity = "p2"
goal = "core"
size = "S"
subsystem = ["benchmarks/viabilitybench"]
created = 2026-12-16
updated = 2026-12-16
last_verified = 2026-12-16
last_verified_rev = "1aeb78ba5"
source = "worker R2-5 (refactor round 2, 2026-12-16), found removing --no-tui from the driver for find-8fd6c5"
anchors = ["benchmarks/viabilitybench/driver/run_roko_plan.py"]
links = { depends_on = [], blocks = [], related = ["find-8fd6c5"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -q '\"--max-parallel\", str' benchmarks/viabilitybench/driver/run_roko_plan.py"

[closed]
at = 2026-12-16
at_ts = "2026-12-16T18:36:27Z"
commit = "1aeb78ba5"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-16T18:24:09Z"
forced = false
evidence = "1aeb78ba5: run_roko_plan.py passes --max-tasks (the per-plan concurrency cap) instead of the nonexistent --max-parallel; test_plan_run_passes_only_switches_real_roko_has checks every plan-run switch against real roko plan run --help (red with [--max-parallel], green after); test_run_roko_plan.py 4 passed"
+++

## Problem

`benchmarks/viabilitybench/driver/run_roko_plan.py` runs `roko plan run <plan> --max-parallel <n>` (line ~175).
`roko plan run` has no `--max-parallel`: clap rejects it ("unexpected argument"), and clap does not infer long
options, so every plan-arm run of the driver ends in a usage error before roko runs anything.

## Why it matters

The ViabilityBench plan arm cannot produce a result; its runs would count as infra errors.

## Where

`benchmarks/viabilitybench/driver/run_roko_plan.py` (the `run_roko._roko([... "plan", "run", ...])` call) and
its test in `test_run_roko.py`.

## Current state

Found while removing `--no-tui` from the same argv for find-8fd6c5 (work/r2-cli). The plan's own concurrency is
`[meta] max_parallel` in its tasks.toml; `--max-parallel-plans` runs several plans of a plan set at once, and
`--max-tasks` caps tasks per plan.

## Plan

Pass what the driver means: write `max_parallel` into the emitted plan's `[meta]`, or pass `--max-tasks <n>`.
Add a driver test that runs the argv through `roko plan run --help`-checked flags, or a parse check.

## Done when

The verify passes and one plan-arm run starts.

## Notes

The driver may be run against pinned roko builds; `--max-tasks` exists in every Graph-era build.
