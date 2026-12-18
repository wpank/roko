+++
id = "bug-cb69cd"
kind = "bug"
title = "libtest::counts reads only a lower-case test result: line, so Forge's Test result: summaries never give a check its test counts, though test_counts says it reads them"
status = "done"
triage = "verified"
severity = "p3"
goal = "truth"
size = "S"
subsystem = ["roko-core/libtest"]
created = 2026-12-16
updated = 2026-12-17
last_verified = 2026-12-17
last_verified_rev = "5f7ca6123"
source = "refactor round 2, R2-14 layout, 2026-12-16 (while doing find-d0ac78)"
discovered_from = "find-d0ac78"
anchors = ["crates/roko-core/src/libtest.rs::counts", "crates/roko-gate/src/tool_output/test_counts.rs::parse_test_counts"]
links = { depends_on = [], blocks = [], related = ["find-d0ac78"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn forge_summaries_give_counts' crates/roko-core/src && cargo test -p roko-core --lib forge_summaries_give_counts"

[closed]
at = 2026-12-17
at_ts = "2026-12-17T10:58:21Z"
commit = "5f7ca6123"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-17T10:40:59Z"
forced = false
evidence = "roko_core::libtest::counts and failed_tests read summary lines through is_summary_line (any case); counts reads Forge skipped as ignored. forge_summaries_give_counts (red first) reads Test result: ok. 3 passed; 1 failed; 2 skipped as 3/1/2 and a Forge transcript as 2/1/0; rcargo test -p roko-core --lib libtest: 8 passed"
+++

## Problem

`roko_core::libtest::counts` (moved from roko-gate's `tool_output::libtest` by find-d0ac78) sums the lines that start
with `test result:` exactly, in lower case. Forge (Foundry) prints its summary as `Test result: ok. 3 passed; 0 failed;
0 skipped`, so `counts` reads no counts from a Forge run, although `roko_gate::tool_output::test_counts`'s doc lists
"Forge (Foundry): `Test result: ok. N passed; 0 failed;`" as read through it, and `libtest::failed` and
`libtest::is_summary_line` already read the same line in any case.

## Why it matters

A Forge check's verdict carries no test count, so the conductor's `test-failure-budget` and the run views see none for
it; and one module reads one summary by two rules.

## Where

`crates/roko-core/src/libtest.rs::counts` (and `failed_tests`, which also matches `SUMMARY` case-sensitively);
`crates/roko-gate/src/tool_output/test_counts.rs::parse_test_counts`.

## Plan

Read the summary line through `is_summary_line` in `counts` and `failed_tests`; Forge's `skipped` is its ignored count
(`summary_count(line, "skipped")`). Red first: a test that `counts` reads Forge's summary.

## Done when

The verify passes: `forge_summaries_give_counts` reads `Test result: ok. 3 passed; 1 failed; 2 skipped` as 3/1/2.
