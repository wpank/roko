+++
id = "gap-ba49ce"
kind = "gap"
title = "A CI test failure that passes on the next run leaves no record: nothing kept which test failed in which run once GitHub dropped the logs, so bug-118d35's first failure (run 44574043691) went unrecognised for a month"
status = "done"
triage = "verified"
severity = "p2"
goal = "tooling"
size = "M"
subsystem = ["tools/ci"]
created = 2026-12-22
updated = 2026-12-23
last_verified = 2026-12-23
last_verified_rev = "4f09bc6e8"
source = "audit flaky-tests FLK-03 (refactor round 3, 2026-12-22)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/flaky-tests.md#FLK-03"
anchors = ["tools/ci_failures.py::flake_candidates", "tools/ci_failures.py::parse_log", "work/ci-failures.jsonl", "CONTRIBUTING.md", "work/README.md"]
links = { depends_on = [], blocks = [], related = ["bug-118d35", "bug-b589fe"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test -s work/ci-failures.jsonl && grep -q '\"run_id\": 44574043691, \"attempt\": 2' work/ci-failures.jsonl && grep -q 'plan_runner.rs:11670' work/ci-failures.jsonl && grep -q 'tools/ci_failures.py' CONTRIBUTING.md && grep -q 'tools/ci_failures.py' work/README.md && python3 -m unittest tools.test_ci_failures.TestParseLog tools.test_ci_failures.TestClassify tools.test_ci_failures.TestLedgerFile && python3 tools/ci_failures.py --offline --since 2026-11-19 | grep -q 'run 44574043691 attempt 2'"

[closed]
at = 2026-12-23
at_ts = "2026-12-23T00:37:13Z"
commit = "4f09bc6e8"
executor = "claude-agent"
forced = true
evidence = "9d7e45481 and 4f09bc6e8: tools/ci_failures.py records every failing test of the test workflows (libtest with its panic location and message, doctest, unittest, pytest, vitest and the portal check harness) in the append-only work/ci-failures.jsonl through read-only gh calls, classifies a job cancelled at its time limit from its check-run annotation and a log GitHub dropped (HTTP 410) as expired, and reports flake candidates (failed, then passed in a later run of the same job with the file it failed in the same blob) with the items that track them. Seeded from all the history GitHub lists: 498 run attempts, 543 failed or cancelled jobs, 493 test failures; its 2026-09-22 to 12-22 totals match the FLK-03 audit table (CI 32 failed, 3 cancelled, 6 green; coverage 29/9). The rule is in CONTRIBUTING.md (CI) and work/README.md (rule 8), and bug-118d35 cites run 44574043691 as its first occurrence. Checks: the verify passes when run in full (exit 0; 1.2 s of CPU: the ledger and docs greps, the test file's in-process classes, and ci_failures.py --offline --since 2026-11-19 listing run 44574043691 attempt 2 at plan_runner.rs:11670); tools/test_ci_failures.py passes (35 tests); work.py check and check_markdown_links pass. Forced only because close runs the static part under a 60-second limit and this machine's load (180 to 490 for hours, other workers' builds) starved it to about 2 minutes of wall time in four tries; re-run the verify after merging."
+++

## Problem

A CI test failure that passes on the next run leaves no record. GitHub keeps job logs for about 90 days, and
nothing in the repository wrote down which test failed in which run. bug-118d35 first failed CI on 2026-11-19: run
44574043691, attempt 2 (job 135775203214) failed
`graph_execution::plan_runner::tests::a_failed_plan_check_goes_back_to_the_task_whose_file_it_names` at
plan_runner.rs:11670 with `left: ["passed", "already_satisfied"]`. The next runs passed with no fix. Nobody
recognised the failure until PR #91 went red on 2026-12-18 (run 50281447883), when it was diagnosed from nothing.
bug-b589fe, closed on 11-19, covered the same test's other failures (line 11662) and does not cite this one.

## Why it matters

Flakes recur, and each one is diagnosed again from nothing. A failing CI run that turns green on its own hides a
real race (bug-118d35, bug-b589fe, bug-7a89a9). Without a record, the evidence is gone after 90 days. The round-3
flakiness audit found the history by hand with four `gh` commands per run.

## Where

- `tools/ci_failures.py` (new): lists the test workflows' runs through `gh api` (read-only, the only network it
  uses), reads each failed or cancelled job's annotations and log, extracts the failing tests (libtest, doctest,
  unittest, pytest, vitest, and the portal check harness), and appends them to `work/ci-failures.jsonl`. It
  then reports the failures and the flake candidates.
- `work/ci-failures.jsonl` (new): the append-only ledger.
- `CONTRIBUTING.md` ("CI") and `work/README.md` (rule 8 and the layout): the rule.
- `work/done/bug-118d35-…`: a dated note citing its first occurrence.

## Current state

Done on branch `work/r3-ci-failures` (2026-12-22). The ledger is seeded from every run GitHub still lists (from
2026-08-03). Logs from before about 2026-09-23 are gone (HTTP 410), so those jobs are recorded with `logs =
"expired"` and the class their annotations give.

## Plan

1. The tool, with `--offline` (report from the ledger), `--dry-run`, `--since`, and `--log-dir` (keep raw logs).
   A job cancelled at its time limit is classified from its check-run annotation ("exceeded the maximum execution
   time"), which outlives the log. The last "running for over 60 seconds" line is not read as a hang.
2. The flake rule. A test that failed and then passed in a later run of the same job (a green job, or its own
   pass line in a later failed job), with the file it failed in unchanged (same blob), is a candidate. The report
   names the open items that mention the test and the items that cite the run.
3. Tests against real log excerpts and a fake `gh`, with no network.
4. The rule in CONTRIBUTING.md and work/README.md.
5. Seed and commit the ledger.

## Done when

`python3 tools/ci_failures.py --offline --since 2026-11-19` lists run 44574043691 attempt 2 with
plan_runner.rs:11670. `tools/test_ci_failures.py` passes. CONTRIBUTING.md and work/README.md state the rule. The
`[[verify]]` checks all three. It runs the test file's in-process classes (log parsing, classification, the ledger
file), because `close`, `sync` and the commit hook run a verify's static part under a 60-second limit. The end-to-end
classes, which start a fake `gh` many times, run with the rest of `tools/test_*.py` in CI's Repository checks.

## Notes

- The ledger sits in `work/`, beside the items that cite it, and not in `work/telemetry/`. That folder records how
  the backlog gets done and is kept from the agents that do the work; this ledger is for them.
- On a merge conflict in the ledger, keep both sides' lines: the reader drops duplicate records.
- "No change to it" is a proxy: a fix made only in the code under test leaves the test's file unchanged. A
  candidate is a lead to read, and the report shows how many other files differ between the two commits.
