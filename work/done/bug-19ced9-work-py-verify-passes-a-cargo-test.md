+++
id = "bug-19ced9"
kind = "bug"
title = "work.py verify passes a cargo test step that runs no test, and 73 done items' verifies name tests that are gone"
status = "done"
triage = "verified"
severity = "p2"
goal = "tooling"
size = "M"
subsystem = ["tools/work"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "9cb8841da"
source = "tmp/refactor-2026-12-09/r4/audit/test-quality.md#TQ-01"
discovered_from = "round 4 test-quality audit (2026-12-30), finding TQ-01"
anchors = ["tools/work.py::run_verify", "tools/work.py::stale_cargo_steps", "tools/work.py::cmd_verify", "tools/work.py::cmd_close", "tools/test_work.py"]
lane = "tracker"
links = { depends_on = [], blocks = [], related = ["gap-de8fdc", "bug-0b7201"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qw 'def test_a_cargo_test_step_that_runs_no_test_fails_the_verify' tools/test_work.py && grep -qw 'def test_close_and_check_refuse_a_verify_whose_test_is_gone' tools/test_work.py && grep -qw 'def test_sync_refuses_a_verify_that_names_no_test' tools/test_work.py && python3 tools/test_work.py -k test_a_cargo_test_step_that_runs_no_test_fails_the_verify -k test_close_and_check_refuse_a_verify_whose_test_is_gone -k test_sync_refuses_a_verify_that_names_no_test -k test_each_cargo_test_step_counts_the_tests_its_own_output_reports"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T19:23:39Z"
commit = "9cb8841da"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "baf1ef6df, 1cffc4c1a and 9cb8841da. tools/work.py: a whole verify run puts a generated cargo shim first on PATH that marks each cargo invocation output, and a cargo test or nextest step whose test summaries report no test run fails it (--no-run and --doc exempt); a step that names a test, --test target or package the source no longer has fails verify without cargo, settles retire-verify, makes close refuse and sync report a conflict, and check reports a done item live verify, naming retire-verify. Then the 73 stale entries of 70 done items were retired by the commits that removed what they name (39 commits; 4 never worked and are retired by this item), and 27 got a [[verify]] that names where the behaviour is now. Red first: the new tests fail on c95f4bfc7 work.py. Through rcargo, run_verify on cargo test -p roko-core --lib with a filter that matches nothing returns 1 (a cargo test step ran no test) and on a real test 0; work.py verify bug-0b7201 prints RETIRED for verify 1 and PASS for verify 2. All 27 re-points were run: 45 lib tests over 7 crates, 3 bin, 1 runner_integration, 2 builtin_handlers, bug-c63cca ten, 0 failed; bug-0e081d probe left TMPDIR empty. check: 0 problems; unittest discover over tools: 161 OK. The verify passes."
+++

## Problem

`work.py verify` reads only a verify command's exit code, and libtest exits 0 when its filter matches no test. A
`cargo test` step whose test was renamed, deleted, moved to another target, put behind a feature or `#[ignore]`d
therefore passes without checking anything. Nothing else catches it: `close` and `sync` run only a verify's static part,
and the `grep -rqw 'fn <test>'` guard (work/README.md, "Verify commands") is a convention that `close` never checks.

At c95f4bfc7, 73 live `[[verify]]` entries of 70 done items name a test, test target or package that the source no
longer has. 26 of them have no static part or one that passes, so they pass with their cargo step checking nothing
(find-30598f's still runs one of its three filters). The other 47 fail at their guard, so the regression sweep
(`verify --closed-since`) cannot tell them from a regression. bug-0b7201 was closed on a filter that its own closing
commit (66d1b45e2) renamed.

## Why it matters

Goal `tooling`: a done item's verify is the record that its fix holds. A vacuous one keeps passing after the fix or
its test is gone, and the stale ones hide real regressions in the sweep. Round v8 hit the same failure (the memory note
`verify_filter_matches_nothing`). Found by the round 4 test-quality audit, finding TQ-01
(`tmp/refactor-2026-12-09/r4/audit/test-quality.md`).

## Where

- `tools/work.py`: `run_shell` (captures and discards the output), `cmd_verify`, `verify_fails_now` (what
  `retire-verify` asks), `cmd_close`, and `main`'s `check` branch.
- The 73 stale entries, which `python3 tools/work.py check` lists once the static check below exists.

## Current state

At c95f4bfc7, `run_shell` returns the exit code only, `close` checks only a verify's static part, and `check` reads no
done item's verify. The lint (`lint_verify`) checks open items' commands; its gaps are gap-de8fdc.

## Plan

1. Count at run time. A whole verify run puts a generated `cargo` shim first on PATH. It marks the start of each
   cargo invocation's output, and a `cargo test` or `cargo nextest run` step whose test summaries report no test run
   fails the verify. `--no-run` (a compile check) and `--doc` (doc tests) steps are exempt.
2. Check statically. A cargo test step that names a test, `--test` target or package the source no longer has fails
   `verify` without running cargo. It also settles `retire-verify` (so `--static-only` can retire it), makes `close`
   refuse and `sync` report a conflict (bug-0b7201 was closed by its commit trailer), and makes `check` report a done
   item's live verify, naming `retire-verify` as the fix.
3. Retire the stale entries with `--by <the commit that removed the test>`. Where the behaviour still exists under a
   renamed test, add a `[[verify]]` that names it (bug-0b7201 → `a_contract_allowlist_refuses_a_tool_it_does_not_name`).

## Done when

- `work.py verify` fails a cargo test step that ran no test, and a step that names a test that does not exist.
- `close` and `sync` refuse to close an item whose verify names a test that does not exist, and `check` reports a
  done item's.
- Every stale entry is retired or re-pointed, so `python3 tools/work.py check` passes.
- The `[[verify]]` command passes.

## Notes

- A step whose output is piped or redirected away cannot be counted at run time; the static check still catches a
  test that is gone.
- The static reading is lenient on purpose, because `check` and `close` refuse what it flags: a filter counts as
  matching when each of its `::` segments names part of a test or module of the package.
