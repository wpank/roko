+++
id = "bug-b4eef4"
kind = "bug"
title = "roko_core::libtest reads no counts from current Forge, which prints its summary as Suite result: (Test result: was Forge before 2024)"
status = "done"
triage = "verified"
severity = "p3"
goal = "truth"
size = "S"
subsystem = ["roko-core/libtest"]
created = 2026-12-17
updated = 2026-12-17
last_verified = 2026-12-17
last_verified_rev = "511c44ca3"
source = "worker R2-17 (refactor round 2, 2026-12-17), a real forge 1.4.4 run while fixing bug-cb69cd"
discovered_from = "bug-cb69cd"
anchors = ["crates/roko-core/src/libtest.rs::is_summary_line", "crates/roko-core/src/libtest.rs::failed", "crates/roko-std/src/tool/builtin/run_tests.rs::forge_counts"]
links = { depends_on = [], blocks = [], related = ["bug-cb69cd", "bug-f831b3"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn current_forge_suite_summaries_give_counts' crates/roko-core/src && cargo test -p roko-core --lib current_forge_suite_summaries_give_counts"

[closed]
at = 2026-12-17
at_ts = "2026-12-17T16:28:38Z"
commit = "511c44ca3"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-17T15:42:57Z"
forced = false
evidence = "511c44ca3: roko_core::libtest reads Forge 1.x per-suite Suite result lines as summaries (is_summary_line takes both prefixes; failed also reads FAILED_SUITE_SUMMARY); the conductor gets a forge-suite-failure pattern with that needle; roko-std run_tests forge_counts deleted (libtest::counts reads the same lines, the forge test asserts they agree). Red first: current_forge_suite_summaries_give_counts on the forge 1.4.4 transcript failed (counts None), passes after. Checks: roko-core lib tests incl. libtest (9) and full suite 2100 pass; roko-conductor diagnosis 34, roko-std run_tests 16 pass."
+++

## Problem

Forge 1.x prints its per-suite summary as `Suite result:`, not the `Test result:` it printed before 2024, and
`roko_core::libtest` reads neither it as a summary nor its counts: `is_summary_line`, `counts`, `failed` and
`FAILED_SUMMARY` know only `test result:` (any case, since bug-cb69cd). A real run of forge 1.4.4
(`forge test --offline`, one suite, one failing test) prints:

```
Ran 3 tests for test/Counter.t.sol:CounterTest
[FAIL: assertion failed] test_Decrement() (gas: 2549)
[PASS] test_Increment() (gas: 22553)
[PASS] test_SetNumber() (gas: 22400)
Suite result: FAILED. 2 passed; 1 failed; 0 skipped; finished in 3.65ms (2.87ms CPU time)

Ran 1 test suite in 9.80ms (3.65ms CPU time): 2 tests passed, 1 failed, 0 skipped (3 total tests)
```

`libtest::counts` reads `None` from it and `libtest::failed` reads `false`. Only roko-std's `run_tests` reads it,
with a private `forge_counts` (bug-f831b3).

## Why it matters

A check that runs current Forge gets no test counts (roko-gate's `parse_test_counts` falls to `libtest::counts`),
so the conductor's `test-failure-budget` and the run views see none; the conductor's `rust-test-failure` pattern
and `failed` do not see the suite fail; and two readers of one summary live in two crates.

## Where

- `crates/roko-core/src/libtest.rs`: `is_summary_line`, `counts`, `failed`, `FAILED_SUMMARY`.
- `crates/roko-conductor/src/diagnosis.rs`: the `rust-test-failure` pattern (needle `FAILED_SUMMARY`).
- `crates/roko-std/src/tool/builtin/run_tests.rs`: `forge_counts`.
- `crates/roko-learn/src/failure_text.rs`: `is_summary_line` (calls libtest's).

## Plan

Read Forge's `Suite result:` as a summary line in `is_summary_line` (both forms, any case); have `failed` read a
summary line whose verdict is `FAILED` in either form, and give the conductor's pattern the second needle so it still
follows `failed`; delete roko-std's `forge_counts` once `libtest::counts` reads the same. Test with the transcript
above.

## Done when

The verify passes: `current_forge_suite_summaries_give_counts` reads the transcript above as 2/1/0 and as failed.
