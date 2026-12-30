#!/usr/bin/env python3
"""Tests for tools/ci_failures.py, with no network.

The logs are short excerpts of real job logs from the runs FLK-03 (tmp/refactor-2026-12-09/r3/audit/flaky-tests.md)
studied, kept as GitHub serves them: a byte-order mark, a runner timestamp on every line and cargo's colours (`^[`
stands for ESC). The vitest excerpt is vitest 5.0.2 (the portal's locked version) run with GITHUB_ACTIONS=true, with its
root moved to CI's checkout path, since no portal test has failed on CI while GitHub still kept the log. `gh` is a fake
that serves fixture JSON and logs and records each call, and a throwaway git repository stands in for the checkout.
"""
from __future__ import annotations

import contextlib
import io
import json
import os
import shutil
import subprocess
import sys
import tempfile
import textwrap
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import ci_failures as cf  # noqa: E402


def log(text: str) -> str:
    """A job log as GitHub serves it: a byte-order mark first, and `^[` for ESC."""
    return "\ufeff" + textwrap.dedent(text).lstrip("\n").replace("^[", "\x1b")


# Run 44574043691 attempt 2, job 135775203214 (2026-11-19, Test + Clippy): the failure FLK-03 is about.
LIB_FAIL = log("""
    2026-11-19T18:14:15.7407978Z ##[group]Run cargo test --workspace
    2026-11-19T18:49:32.6089663Z ^[[1m^[[92m     Running^[[0m unittests src/lib.rs (target/debug/deps/roko_cli-008c41855ddeceb2)
    2026-11-19T18:49:44.9928964Z test graph_execution::plan_runner::tests::a_failed_task_blocks_only_its_dependants ... ok
    2026-11-19T18:49:45.3986885Z test graph_execution::plan_runner::tests::a_failed_plan_check_goes_back_to_the_task_whose_file_it_names ... FAILED
    2026-11-19T18:49:45.7877223Z test graph_execution::plan_runner::tests::a_graph_run_writes_status_json ... ok
    2026-11-19T18:50:48.4088355Z test graph_execution::plan_runner::tests::a_plan_started_during_a_failing_check_does_not_build_on_its_merge has been running for over 60 seconds
    2026-11-19T18:51:58.3650338Z test graph_execution::plan_runner::tests::a_plan_started_during_a_failing_check_does_not_build_on_its_merge ... ok
    2026-11-19T18:51:58.3650905Z
    2026-11-19T18:51:58.3650986Z failures:
    2026-11-19T18:51:58.3651080Z
    2026-11-19T18:51:58.3651364Z ---- graph_execution::plan_runner::tests::a_failed_plan_check_goes_back_to_the_task_whose_file_it_names stdout ----
    2026-11-19T18:51:58.3652207Z
    2026-11-19T18:51:58.3652882Z thread 'graph_execution::plan_runner::tests::a_failed_plan_check_goes_back_to_the_task_whose_file_it_names' (22101) panicked at crates/roko-cli/src/graph_execution/plan_runner.rs:11670:13:
    2026-11-19T18:51:58.3653939Z assertion `left == right` failed: worktree: T1 ran once, and once more for the hand-back
    2026-11-19T18:51:58.3654452Z   left: ["passed", "already_satisfied"]
    2026-11-19T18:51:58.3654792Z  right: ["passed", "passed"]
    2026-11-19T18:51:58.3654976Z
    2026-11-19T18:51:58.3654979Z
    2026-11-19T18:51:58.3655047Z failures:
    2026-11-19T18:51:58.3655365Z     graph_execution::plan_runner::tests::a_failed_plan_check_goes_back_to_the_task_whose_file_it_names
    2026-11-19T18:51:58.3655643Z
    2026-11-19T18:51:58.3655864Z test result: FAILED. 4164 passed; 1 failed; 8 ignored; 0 measured; 0 filtered out; finished in 145.75s
    2026-11-19T18:51:58.3656141Z
    2026-11-19T18:51:58.5162020Z ^[[1m^[[91merror^[[0m: test failed, to rerun pass `-p roko-cli --lib`
    2026-11-19T18:51:58.8917150Z ##[error]Process completed with exit code 101.
""")

# Run 44589959537, job 135792964757 (2026-11-19 18:38, Test + Clippy, a later commit): the test above passes, and an
# integration test binary fails.
LATER = log("""
    2026-11-19T19:14:43.8344540Z ^[[1m^[[92m     Running^[[0m unittests src/lib.rs (target/debug/deps/roko_cli-008c41855ddeceb2)
    2026-11-19T19:14:52.5832085Z test graph_execution::plan_runner::tests::a_failed_plan_check_goes_back_to_the_task_whose_file_it_names ... ok
    2026-11-19T19:20:49.6927206Z ^[[1m^[[92m     Running^[[0m tests/rungs.rs (target/debug/deps/rungs-0df1252056f2ac87)
    2026-11-19T19:20:49.7012368Z
    2026-11-19T19:20:49.7012670Z running 12 tests
    2026-11-19T19:20:49.7087258Z test fact_check_rung_passes_and_fails_with_mock_oracles ... ok
    2026-11-19T19:20:49.9611963Z test clippy_rung_passes_and_rejects_lint_noise ... FAILED
    2026-11-19T19:20:49.9633177Z test symbol_rung_passes_and_reports_missing_symbols ... ok
    2026-11-19T19:20:52.4232704Z
    2026-11-19T19:20:52.4232781Z failures:
    2026-11-19T19:20:52.4232915Z
    2026-11-19T19:20:52.4233062Z ---- clippy_rung_passes_and_rejects_lint_noise stdout ----
    2026-11-19T19:20:52.4233285Z
    2026-11-19T19:20:52.4233572Z thread 'clippy_rung_passes_and_rejects_lint_noise' (69704) panicked at crates/roko-gate/tests/rungs.rs:352:5:
    2026-11-19T19:20:52.4234512Z assertion failed: fail.reason.contains("unused") || fail.reason.contains("warning")
    2026-11-19T19:20:52.4234908Z note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace
    2026-11-19T19:20:52.4235815Z
    2026-11-19T19:20:52.4235827Z
    2026-11-19T19:20:52.4235975Z failures:
    2026-11-19T19:20:52.4236207Z     clippy_rung_passes_and_rejects_lint_noise
    2026-11-19T19:20:52.4236352Z
    2026-11-19T19:20:52.4236515Z test result: FAILED. 11 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.72s
    2026-11-19T19:20:52.4236720Z
    2026-11-19T19:20:52.4253407Z ^[[1m^[[91merror^[[0m: test failed, to rerun pass `-p roko-gate --test rungs`
    2026-11-19T19:20:52.5993543Z ##[error]Process completed with exit code 101.
""")

# Run 50281447883, job 155088503982 (2026-12-18, bug-118d35) with --no-fail-fast: the failing targets are listed at the
# end. (Its per-binary `to rerun pass` line is left out here, so that the list alone names the target.)
NO_FAIL_FAST = log("""
    2026-12-18T11:50:16.8864321Z ^[[1m^[[92m     Running^[[0m unittests src/lib.rs (target/debug/deps/roko_cli-487a44bcefddfa78)
    2026-12-18T11:50:27.5253436Z test graph_execution::plan_runner::tests::a_failure_across_two_tasks_goes_back_as_one_try_at_both_files ... FAILED
    2026-12-18T11:52:40.4332869Z failures:
    2026-12-18T11:52:40.4333000Z
    2026-12-18T11:52:40.4334414Z ---- graph_execution::plan_runner::tests::a_failure_across_two_tasks_goes_back_as_one_try_at_both_files stdout ----
    2026-12-18T11:52:40.4337877Z thread 'graph_execution::plan_runner::tests::a_failure_across_two_tasks_goes_back_as_one_try_at_both_files' (34533) panicked at crates/roko-cli/src/graph_execution/plan_runner.rs:10422:13:
    2026-12-18T11:52:40.4338000Z assertion `left == right` failed
    2026-12-18T11:52:40.4341000Z
    2026-12-18T11:52:40.4341360Z failures:
    2026-12-18T11:52:40.4342101Z     graph_execution::plan_runner::tests::a_failure_across_two_tasks_goes_back_as_one_try_at_both_files
    2026-12-18T11:57:34.8818224Z ^[[1m^[[91merror^[[0m: 1 target failed:
    2026-12-18T11:57:34.8818938Z     `-p roko-cli --lib`
""")

# Run 36888519015's coverage job 110457911739 (2026-10-01): a failing test whose captured output holds a child
# process's whole libtest run, `FAILED` line, `failures:` list and panic included. Only the outer test failed.
NESTED = log("""
    2026-10-01T16:21:56.6720390Z ^[[1m^[[92m     Running^[[0m unittests src/lib.rs (target/llvm-cov-target/debug/deps/roko_cli-42e6f7d929f78d02)
    2026-10-01T16:22:00.4869392Z test graph_execution::plan_runner::tests::interrupted_plan_run_child ... ok
    2026-10-01T16:22:09.6388186Z test graph_execution::plan_runner::tests::an_interrupted_attempt_settles_the_usage_it_streamed ... FAILED
    2026-10-01T16:22:32.2147204Z test graph_task_dispatch::attempt_workspace::tests::a_rejected_attempt_fails_with_the_reviewers_note ... FAILED
    2026-10-01T16:30:00.0000000Z
    2026-10-01T16:30:00.0000001Z failures:
    2026-10-01T16:30:00.0000002Z
    2026-10-01T16:30:00.0000003Z ---- graph_execution::plan_runner::tests::an_interrupted_attempt_settles_the_usage_it_streamed stdout ----
    2026-10-01T16:30:00.0000004Z
    2026-10-01T16:30:00.0000005Z thread 'graph_execution::plan_runner::tests::an_interrupted_attempt_settles_the_usage_it_streamed' (18925) panicked at crates/roko-cli/src/graph_execution/plan_runner.rs:4368:9:
    2026-10-01T16:30:00.0000006Z
    2026-10-01T16:30:00.0000007Z running 1 test
    2026-10-01T16:30:00.0000008Z test graph_execution::plan_runner::tests::interrupted_plan_run_child ... FAILED
    2026-10-01T16:30:00.0000009Z
    2026-10-01T16:30:00.0000010Z failures:
    2026-10-01T16:30:00.0000011Z
    2026-10-01T16:30:00.0000012Z failures:
    2026-10-01T16:30:00.0000013Z     graph_execution::plan_runner::tests::interrupted_plan_run_child
    2026-10-01T16:30:00.0000014Z
    2026-10-01T16:30:00.0000015Z test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 3309 filtered out; finished in 10.47s
    2026-10-01T16:30:00.0000016Z
    2026-10-01T16:30:00.0000017Z thread 'graph_execution::plan_runner::tests::interrupted_plan_run_child' (18930) panicked at crates/roko-cli/src/graph_execution/plan_runner.rs:4423:9:
    2026-10-01T16:30:00.0000018Z the provider started
    2026-10-01T16:30:00.0000019Z
    2026-10-01T16:30:00.0000020Z ---- graph_task_dispatch::attempt_workspace::tests::a_rejected_attempt_fails_with_the_reviewers_note stdout ----
    2026-10-01T16:30:00.0000021Z
    2026-10-01T16:30:00.0000022Z thread 'graph_task_dispatch::attempt_workspace::tests::a_rejected_attempt_fails_with_the_reviewers_note' (18940) panicked at crates/roko-cli/src/graph_task_dispatch/attempt_workspace.rs:505:9:
    2026-10-01T16:30:00.0000023Z no review hold at /tmp/.tmp7kU0aV/.roko/state/review-holds/stream-plan/T-STREAM.json
    2026-10-01T16:30:00.0000024Z
    2026-10-01T16:30:00.0000025Z failures:
    2026-10-01T16:30:00.0000026Z     graph_execution::plan_runner::tests::an_interrupted_attempt_settles_the_usage_it_streamed
    2026-10-01T16:30:00.0000027Z     graph_task_dispatch::attempt_workspace::tests::a_rejected_attempt_fails_with_the_reviewers_note
    2026-10-01T16:30:00.0000028Z
    2026-10-01T16:30:00.0000029Z test result: FAILED. 3188 passed; 2 failed; 5 ignored; 0 measured; 0 filtered out; finished in 312.97s
""")

# Run 49312017890, job 151731826822 (2026-12-14, Repository checks): bug-acfa17's paperlint flake, a subTest failure.
PY_FAIL = log("""
    2026-12-14T14:41:48.8647746Z ##[group]Run python -m unittest discover -s tools -p 'test_*.py'
    2026-12-14T14:41:48.8648400Z ^[[36;1mpython -m unittest discover -s tools -p 'test_*.py'^[[0m
    2026-12-14T14:41:48.8712463Z ##[endgroup]
    2026-12-14T14:41:59.5392718Z .................................F...................................................................................
    2026-12-14T14:41:59.5393347Z ======================================================================
    2026-12-14T14:41:59.5393926Z FAIL: test_commit_spans (test_paperlint.TestCommandLine.test_commit_spans) [off HEAD]
    2026-12-14T14:41:59.5394501Z ----------------------------------------------------------------------
    2026-12-14T14:41:59.5394898Z Traceback (most recent call last):
    2026-12-14T14:41:59.5401257Z   File "/home/runner/work/roko/roko/tools/test_paperlint.py", line 669, in test_commit_spans
    2026-12-14T14:41:59.5401924Z     self.assertEqual(out.count("[identifier] commit"), want, out)
    2026-12-14T14:41:59.5402373Z AssertionError: 0 != 1 : paperlint: 1 file clean
    2026-12-14T14:41:59.5402617Z
    2026-12-14T14:41:59.5402624Z
    2026-12-14T14:41:59.5402804Z ----------------------------------------------------------------------
    2026-12-14T14:41:59.5403162Z Ran 117 tests in 10.391s
    2026-12-14T14:41:59.5403316Z
    2026-12-14T14:41:59.5403454Z FAILED (failures=1)
    2026-12-14T14:41:59.5403750Z gap-cccccc: closed (commit bd65db2 (make c work))
""")

# Job 112313389219 (2026-10-06, Portal browser check): the plans/*/_harness/lib.sh check lines, trimmed.
PORTAL_CHECK = log("""
    2026-10-06T14:25:03.0877014Z ##[group]Run bash plans/portal-programme/09-acceptance/portal-check.sh
    2026-10-06T14:25:04.8570083Z PASS GET /api/plans returns [] with credential
    2026-10-06T14:25:22.8428161Z PASS browser generate
    2026-10-06T14:25:22.8429571Z FAIL browser running: page.waitForFunction: Timeout 15000ms exceeded.
    2026-10-06T14:25:22.8500218Z FAIL hello/hello-bin prints hello world
    2026-10-06T14:25:57.7930233Z FAIL parallel: browser parallel-done: page.waitForFunction: Timeout 30000ms exceeded.
    2026-10-06T14:25:57.8173695Z FAIL out/par-a.txt exists
    2026-10-06T14:25:59.8221661Z PASS server stops on Ctrl-C (parallel)
    2026-10-06T14:25:59.8538672Z PORTAL-CHECK: FAIL (6 of 24 checks failed; workspace kept at /tmp/roko-live-mkiZse)
    2026-10-06T14:25:59.8700000Z ##[error]Process completed with exit code 1.
""")

# Run 44545422280, job 135634555013 (2026-11-19, Test + Clippy): cancelled at its then 60-minute limit. One test had
# already failed; the last "running for over 60 seconds" line names what happened to be running.
CANCELLED = log("""
    2026-11-19T15:33:36.0949715Z test tool_loop::context_factory::tests::a_bash_call_runs_past_sixty_seconds_when_asked has been running for over 60 seconds
    2026-11-19T15:33:51.4637606Z ^[[1m^[[92m     Running^[[0m unittests src/lib.rs (target/debug/deps/roko_cli-008c41855ddeceb2)
    2026-11-19T15:33:57.9347457Z test graph_execution::plan_runner::tests::a_failed_plan_check_goes_back_to_the_task_whose_file_it_names ... FAILED
    2026-11-19T15:35:01.7121350Z test graph_execution::plan_runner::tests::a_plan_started_during_a_failing_check_does_not_build_on_its_merge has been running for over 60 seconds
    2026-11-19T15:35:51.4092742Z ##[error]The operation was canceled.
""")
TIME_LIMIT_ANNOTATIONS = [
    {"annotation_level": "failure", "message": "The job has exceeded the maximum execution time of 1h0m0s"},
    {"annotation_level": "warning", "message": "Node.js 20 is deprecated."},
    {"annotation_level": "failure", "message": "The operation was canceled."},
]
TIME_LIMIT_STEPS = [{"name": "Run cargo test --workspace", "conclusion": "cancelled"}]

# Job 109412544730 (2026-09-29, Lean CLI + Alloy opt-in): a compile error, no test ran.
BUILD = log("""
    2026-09-29T12:46:45.0530136Z ##[group]Run cargo check -p roko-cli
    2026-09-29T12:52:19.4222779Z     ^[[1m^[[94m= ^[[0m^[[1mhelp^[[0m: to override `-D warnings` add `#[allow(unused_variables)]`
    2026-09-29T12:52:23.9474007Z ^[[1m^[[91merror^[[0m: could not compile `roko-cli` (lib) due to 1 previous error
    2026-09-29T12:52:24.0000000Z ##[error]Process completed with exit code 101.
""")

# vitest 5.0.2's default reporter (see the module docstring): a file that failed to load, then a failed test.
VITEST = log("""
    2026-12-20T10:00:01.0000000Z ^[[1m^[[30m^[[46m RUN ^[[49m^[[39m^[[22m ^[[36mv5.0.2 ^[[39m^[[90m/home/runner/work/roko/roko/apps/portal^[[39m
    2026-12-20T10:00:02.0000000Z  ^[[32m✓^[[39m src/ok.test.ts ^[[2m(^[[22m^[[2m1 test^[[22m^[[2m)^[[22m^[[32m 4^[[2mms^[[22m^[[39m
    2026-12-20T10:00:02.0000001Z  ^[[31m❯^[[39m src/clock.test.ts ^[[2m(^[[22m^[[2m2 tests^[[22m^[[2m | ^[[22m^[[31m1 failed^[[39m^[[2m)^[[22m^[[32m 7^[[2mms^[[22m^[[39m
    2026-12-20T10:00:02.0000002Z    ^[[31m❯^[[39m Transcript ^[[2m(2)^[[22m
    2026-12-20T10:00:02.0000003Z ^[[31m     ^[[31m×^[[31m shows how long the agent has worked^[[39m^[[32m 5^[[2mms^[[22m^[[39m
    2026-12-20T10:00:02.0000004Z      ^[[32m✓^[[39m passes^[[32m 1^[[2mms^[[22m^[[39m
    2026-12-20T10:00:02.0000005Z  ^[[31m❯^[[39m src/broken.test.ts ^[[2m(^[[22m^[[2m0 test^[[22m^[[2m)^[[22m
    2026-12-20T10:00:02.0000006Z
    2026-12-20T10:00:02.0000007Z ^[[31m⎯⎯⎯⎯⎯⎯^[[39m^[[1m^[[41m Failed Suites 1 ^[[49m^[[22m^[[31m⎯⎯⎯⎯⎯⎯⎯^[[39m
    2026-12-20T10:00:02.0000008Z
    2026-12-20T10:00:02.0000009Z ^[[41m^[[1m FAIL ^[[22m^[[49m src/broken.test.ts^[[2m [ src/broken.test.ts ]^[[22m
    2026-12-20T10:00:02.0000010Z ^[[31m^[[1mError^[[22m: Cannot find module './nowhere' imported from /home/runner/work/roko/roko/apps/portal/src/broken.test.ts^[[39m
    2026-12-20T10:00:02.0000011Z ^[[36m ^[[2m❯^[[22m src/broken.test.ts:^[[2m2:1^[[22m^[[39m
    2026-12-20T10:00:02.0000012Z     ^[[90m  2|^[[39m import { thisDoesNotExist } from './nowhere';
    2026-12-20T10:00:02.0000013Z
    2026-12-20T10:00:02.0000014Z ^[[31m⎯⎯⎯⎯⎯⎯^[[39m^[[1m^[[41m Failed Tests 1 ^[[49m^[[22m^[[31m⎯⎯⎯⎯⎯⎯⎯^[[39m
    2026-12-20T10:00:02.0000015Z
    2026-12-20T10:00:02.0000016Z ^[[41m^[[1m FAIL ^[[22m^[[49m src/clock.test.ts^[[2m > ^[[22mTranscript^[[2m > ^[[22mshows how long the agent has worked
    2026-12-20T10:00:02.0000017Z ^[[31m^[[1mAssertionError^[[22m: expected 'agent working · 2m 15s' to be 'agent working · 2m 14s' // Object.is equality^[[39m
    2026-12-20T10:00:02.0000018Z
    2026-12-20T10:00:02.0000019Z Expected: ^[[32m"agent working · 2m 1^[[7m4^[[27ms"^[[39m
    2026-12-20T10:00:02.0000020Z ^[[36m ^[[2m❯^[[22m src/clock.test.ts:^[[2m5:38^[[22m^[[39m
    2026-12-20T10:00:02.0000021Z     ^[[90m  5|^[[39m     expect('agent working · 2m 15s').toBe('agent working · 2m 14s');
""")

PLAN_TEST = "graph_execution::plan_runner::tests::a_failed_plan_check_goes_back_to_the_task_whose_file_it_names"
RUNG_TEST = "clippy_rung_passes_and_rejects_lint_noise"
PY_TEST = "test_paperlint.TestCommandLine.test_commit_spans"


class TestParseLog(unittest.TestCase):
    def test_libtest_failure_with_its_panic_location_message_and_target(self):
        facts = cf.parse_log(LIB_FAIL)
        self.assertEqual(len(facts.failures), 1)
        f = facts.failures[0]
        self.assertEqual((f.framework, f.binary, f.test), ("libtest", "roko_cli src/lib.rs", PLAN_TEST))
        self.assertEqual(f.target, "-p roko-cli --lib")
        self.assertEqual(f.location, "crates/roko-cli/src/graph_execution/plan_runner.rs:11670")
        self.assertIn('left: ["passed", "already_satisfied"]', f.message)
        self.assertTrue(f.message.startswith("assertion `left == right` failed: worktree: T1 ran once"))
        slow = "graph_execution::plan_runner::tests::a_plan_started_during_a_failing_check_does_not_build_on_its_merge"
        self.assertIn(("roko_cli src/lib.rs", slow), facts.passed)  # it ran over 60 seconds, then passed
        self.assertEqual(facts.errors, [])

    def test_integration_test_binary_and_its_rerun_target(self):
        facts = cf.parse_log(LATER)
        [f] = facts.failures
        self.assertEqual((f.binary, f.test, f.target),
                         ("rungs tests/rungs.rs", RUNG_TEST, "-p roko-gate --test rungs"))
        self.assertEqual(f.location, "crates/roko-gate/tests/rungs.rs:352")
        self.assertEqual(f.message,
                         'assertion failed: fail.reason.contains("unused") || fail.reason.contains("warning")')
        self.assertIn(("roko_cli src/lib.rs", PLAN_TEST), facts.passed)
        self.assertIn(("rungs tests/rungs.rs", "symbol_rung_passes_and_reports_missing_symbols"), facts.passed)

    def test_no_fail_fast_target_list(self):
        [f] = cf.parse_log(NO_FAIL_FAST).failures
        self.assertEqual(f.target, "-p roko-cli --lib")
        self.assertEqual(f.location, "crates/roko-cli/src/graph_execution/plan_runner.rs:10422")

    def test_a_childs_output_inside_a_failure_section_is_not_the_jobs(self):
        facts = cf.parse_log(NESTED)
        self.assertEqual([f.test for f in facts.failures], [
            "graph_execution::plan_runner::tests::an_interrupted_attempt_settles_the_usage_it_streamed",
            "graph_task_dispatch::attempt_workspace::tests::a_rejected_attempt_fails_with_the_reviewers_note"])
        first, second = facts.failures
        self.assertEqual(first.location, "crates/roko-cli/src/graph_execution/plan_runner.rs:4368")
        self.assertEqual(second.location, "crates/roko-cli/src/graph_task_dispatch/attempt_workspace.rs:505")
        self.assertEqual(first.binary, "roko_cli src/lib.rs")

    def test_python_unittest_subtest_failure(self):
        [f] = cf.parse_log(PY_FAIL).failures
        self.assertEqual((f.framework, f.test, f.subtest), ("unittest", PY_TEST, "[off HEAD]"))
        self.assertEqual(f.location, "tools/test_paperlint.py:669")
        self.assertEqual(f.message, "FAIL: AssertionError: 0 != 1 : paperlint: 1 file clean")

    def test_pytest_summary_line(self):
        text = log("""
            2026-12-01T10:00:00.0000000Z FAILED benchmarks/viabilitybench/ci/test_ci.py::test_broken_verifier_turns_red - AssertionError: assert 0 == 1
        """)
        [f] = cf.parse_log(text).failures
        self.assertEqual((f.framework, f.test),
                         ("pytest", "benchmarks/viabilitybench/ci/test_ci.py::test_broken_verifier_turns_red"))
        self.assertEqual(f.location, "benchmarks/viabilitybench/ci/test_ci.py")
        self.assertEqual(f.message, "AssertionError: assert 0 == 1")

    def test_vitest_file_and_test_failures(self):
        facts = cf.parse_log(VITEST)
        self.assertEqual([(f.framework, f.binary, f.test, f.location) for f in facts.failures], [
            ("vitest", "vitest apps/portal", "src/broken.test.ts", "apps/portal/src/broken.test.ts:2"),
            ("vitest", "vitest apps/portal", "src/clock.test.ts > Transcript > shows how long the agent has worked",
             "apps/portal/src/clock.test.ts:5"),
        ])
        self.assertTrue(facts.failures[1].message.startswith("AssertionError: expected 'agent working · 2m 15s'"))
        self.assertEqual(facts.passed_files, {("vitest apps/portal", "src/ok.test.ts")})

    def test_harness_checks(self):
        facts = cf.parse_log(PORTAL_CHECK)
        script = "plans/portal-programme/09-acceptance/portal-check.sh"
        self.assertEqual([(f.test, f.message) for f in facts.failures], [
            ("browser running", "page.waitForFunction: Timeout 15000ms exceeded."),
            ("hello/hello-bin prints hello world", None),
            ("parallel: browser parallel-done", "page.waitForFunction: Timeout 30000ms exceeded."),
            ("out/par-a.txt exists", None),
        ])
        self.assertEqual({(f.framework, f.binary, f.location) for f in facts.failures}, {("check", script, script)})
        self.assertIn((script, "browser generate"), facts.passed)

    def test_pass_and_fail_lines_without_the_harness_summary_are_not_checks(self):
        text = log("""
            2026-10-06T14:25:22.8500218Z FAIL hello/hello-bin prints hello world
        """)
        self.assertEqual(cf.parse_log(text).failures, [])

    def test_doctest_failure_is_located_at_its_line(self):
        text = log("""
            2026-12-01T10:00:00.0000000Z ^[[1m^[[92m   Doc-tests^[[0m roko_core
            2026-12-01T10:00:01.0000000Z test crates/roko-core/src/signal.rs - signal::Signal (line 42) ... FAILED
            2026-12-01T10:00:02.0000000Z ^[[1m^[[91merror^[[0m: test failed, to rerun pass `-p roko-core --doc`
        """)
        [f] = cf.parse_log(text).failures
        self.assertEqual((f.framework, f.binary, f.target), ("doctest", "roko_core doc", "-p roko-core --doc"))
        self.assertEqual(f.location, "crates/roko-core/src/signal.rs:42")


class TestClassify(unittest.TestCase):
    def test_time_limit_cancellation_records_the_failure_before_it_and_no_running_test(self):
        facts = cf.parse_log(CANCELLED)
        self.assertEqual([f.test for f in facts.failures], [PLAN_TEST])  # "running for over 60 seconds" is no failure
        job = {"conclusion": "cancelled", "steps": TIME_LIMIT_STEPS}
        self.assertEqual(cf.classify(job, TIME_LIMIT_ANNOTATIONS, facts),
                         {"class": "tests", "step": "Run cargo test --workspace", "time_limit": "1h0m0s",
                          "error": None})

    def test_time_limit_without_a_failed_test_is_a_timeout(self):
        text = log("""
            2026-11-19T15:35:01.7121350Z test graph_execution::plan_runner::tests::a_plan_started_during_a_failing_check_does_not_build_on_its_merge has been running for over 60 seconds
            2026-11-19T15:35:51.4092742Z ##[error]The operation was canceled.
        """)
        job = {"conclusion": "cancelled", "steps": TIME_LIMIT_STEPS}
        got = cf.classify(job, TIME_LIMIT_ANNOTATIONS, cf.parse_log(text))
        self.assertEqual((got["class"], got["time_limit"]), ("timeout", "1h0m0s"))

    def test_time_limit_is_read_from_the_annotations_when_the_log_is_gone(self):
        got = cf.classify({"conclusion": "cancelled", "steps": []}, TIME_LIMIT_ANNOTATIONS, None)
        self.assertEqual((got["class"], got["time_limit"]), ("timeout", "1h0m0s"))

    def test_cancelled_before_the_limit(self):
        got = cf.classify({"conclusion": "cancelled"}, [{"annotation_level": "failure",
                                                          "message": "The operation was canceled."}], None)
        self.assertEqual(got["class"], "cancelled")

    def test_gone_log_and_an_informative_annotation(self):
        ann = [{"annotation_level": "failure", "message": "The version '3.12' with architecture 'x64' was not found "
                                                          "for Ubuntu 26.04."}]
        got = cf.classify({"conclusion": "failure", "steps": [{"name": "Run actions/setup-python@v5",
                                                               "conclusion": "failure"}]}, ann, None)
        self.assertEqual((got["class"], got["step"]), ("unknown", "Run actions/setup-python@v5"))
        self.assertTrue(got["error"].startswith("The version '3.12'"))

    def test_compile_error(self):
        got = cf.classify({"conclusion": "failure"}, [], cf.parse_log(BUILD))
        self.assertEqual(got["class"], "build")
        self.assertEqual(got["error"], "error: could not compile `roko-cli` (lib) due to 1 previous error")


class TestLedgerFile(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.path = Path(self.tmp.name) / "ledger.jsonl"

    def tearDown(self):
        self.tmp.cleanup()

    def test_both_sides_of_a_merge_conflict_read_as_one_set_of_records(self):
        job_gone = {"schema": cf.SCHEMA, "kind": "job", "job_id": 7, "logs": "expired", "failures": 0}
        job_read = {"schema": cf.SCHEMA, "kind": "job", "job_id": 7, "logs": "ok", "failures": 1}
        fail = {"schema": cf.SCHEMA, "kind": "failure", "job_id": 7, "binary": "b", "test": "t"}
        run = {"schema": cf.SCHEMA, "kind": "run", "run_id": 1, "attempt": 1}
        lines = ["<<<<<<< HEAD", json.dumps(run), json.dumps(job_gone), "=======", json.dumps(run),
                 json.dumps(job_read), json.dumps(fail), ">>>>>>> theirs", ""]
        self.path.write_text("\n".join(lines))
        err = io.StringIO()
        with contextlib.redirect_stderr(err):
            records = cf.read_ledger(self.path)
        self.assertEqual(sorted(r["kind"] for r in records), ["failure", "job", "run"])
        self.assertEqual(next(r for r in records if r["kind"] == "job")["logs"], "ok")
        self.assertEqual(err.getvalue().count("not a JSON record"), 3)

    def test_append_after_a_torn_last_line_starts_a_new_line(self):
        self.path.write_text('{"kind": "run", "run_id": 1, "attempt": 1}\n{"kind": "ru')
        cf.append_ledger(self.path, [{"kind": "run", "run_id": 2, "attempt": 1}])
        with contextlib.redirect_stderr(io.StringIO()):
            self.assertEqual(sorted(r["run_id"] for r in cf.read_ledger(self.path)), [1, 2])


GIT_ENV = {k: v for k, v in os.environ.items() if k not in cf.GIT_LOCATION_VARS} | {
    "GIT_CONFIG_GLOBAL": os.devnull, "GIT_CONFIG_NOSYSTEM": "1", "GIT_TERMINAL_PROMPT": "0",
    "GIT_AUTHOR_NAME": "ci-failures test", "GIT_AUTHOR_EMAIL": "ci-failures@roko.invalid",
    "GIT_COMMITTER_NAME": "ci-failures test", "GIT_COMMITTER_EMAIL": "ci-failures@roko.invalid"}

FAKE_GH = r'''#!{python} -S
"""A stand-in for `gh api`: serves {world} and appends each endpoint it is asked for to {calls}. (-S: no site
import, which halves the interpreter's start-up; the tests call it often.)"""
import json, sys, urllib.parse
world = json.load(open({world!r}))
path = [a for a in sys.argv[1:] if a not in ("api", "--paginate")][0]
with open({calls!r}, "a") as fh:
    fh.write(path + "\n")
route, _, query = path.partition("?")
parts = route.split("/")


def fail(status):
    sys.stderr.write(f"gh: Server Error (HTTP {{status}})\n")
    sys.exit(1)


if parts[3:5] == ["actions", "runs"] and len(parts) == 5:
    since = urllib.parse.parse_qs(query)["created"][0].lstrip(">=")
    runs = [r for r in world["runs"] if r["created_at"][:10] >= since]
    half = len(runs) // 2  # two pages, printed one after the other as --paginate does
    print(json.dumps({{"total_count": len(runs), "workflow_runs": runs[:half]}}))
    print(json.dumps({{"total_count": len(runs), "workflow_runs": runs[half:]}}))
elif parts[3:5] == ["actions", "runs"] and parts[6] == "jobs":
    if parts[5] in world.get("broken", []):
        fail(502)
    print(json.dumps({{"total_count": 0, "jobs": world["jobs"].get(parts[5], [])}}))
elif parts[3] == "check-runs":
    print(json.dumps(world["annotations"].get(parts[4], [])))
elif parts[3:5] == ["actions", "jobs"]:
    text = world["logs"].get(parts[5])
    if text is None:
        fail(410)
    sys.stdout.write(text)
elif parts[3] == "contents":
    sha = urllib.parse.parse_qs(query)["ref"][0]
    blob = world.get("contents", {{}}).get(sha + ":" + urllib.parse.unquote("/".join(parts[4:])))
    if blob is None:
        fail(404)
    print(json.dumps({{"type": "file", "sha": blob}}))
else:
    fail(404)
'''

ITEM = """+++
id = "{id}"
kind = "bug"
title = "{title}"
status = "{status}"
{closed}+++

{body}
"""


def run(rid, sha, created, *, attempt=1, workflow="CI", path=".github/workflows/ci.yml", status="completed",
        conclusion="failure"):
    return {"id": rid, "name": workflow, "path": path, "head_sha": sha, "head_branch": "release/2026-11-18",
            "event": "pull_request", "status": status, "conclusion": conclusion, "created_at": created,
            "run_attempt": attempt}


def job(jid, name, conclusion, *, attempt=1, step="Run cargo test --workspace"):
    steps = [{"name": "Set up job", "conclusion": "success"}, {"name": step, "conclusion": conclusion}]
    return {"id": jid, "name": name, "status": "completed", "conclusion": conclusion, "run_attempt": attempt,
            "steps": steps}


class CheckoutTest(unittest.TestCase):
    """A throwaway checkout with three commits, work items, and a fake gh serving a world of CI runs:

    A  the failing commit
    B  README changed; plan_runner.rs and rungs.rs as at A
    C  plan_runner.rs and rungs.rs changed

    R0  2026-11-18  CI at A: Test + Clippy green, Layer Check cancelled at its limit with its log gone
    R1  2026-11-19  CI at A, attempt 1: Test + Clippy fails the rungs test, Repository checks fails the paperlint test;
                    attempt 2: Test + Clippy fails the plan_runner test, Repository checks is green
    R2  2026-11-19  CI at B: Test + Clippy fails the rungs test again, and passes the plan_runner test
    R3  2026-11-20  CI at C: all green
    R4  2026-11-20  coverage at B: green (another job, so it is no pass for CI's tests)
    """

    @classmethod
    def setUpClass(cls):
        # The commits are the same for every test, so they are made once and copied.
        cls.template_dir = tempfile.TemporaryDirectory()
        cls.template = Path(cls.template_dir.name) / "checkout"
        cls.template.mkdir()
        git = cls.git_in(cls.template)
        git("init", "-q")
        plan_runner = cls.template / "crates/roko-cli/src/graph_execution/plan_runner.rs"
        rungs = cls.template / "crates/roko-gate/tests/rungs.rs"
        for p, text in ((plan_runner, "fn a() {}\n"), (rungs, "fn r() {}\n"), (cls.template / "README.md", "1\n"),
                        (cls.template / "tools/test_paperlint.py", "x = 1\n")):
            p.parent.mkdir(parents=True, exist_ok=True)
            p.write_text(text)

        def commit(message):
            git("add", "-A")
            git("commit", "-q", "-m", message)
            return git("rev-parse", "HEAD")

        cls.A = commit("A")
        (cls.template / "README.md").write_text("2\n")
        cls.B = commit("B")
        plan_runner.write_text("fn a() { changed() }\n")
        rungs.write_text("fn r() { changed() }\n")
        cls.C = commit("C")

    @classmethod
    def tearDownClass(cls):
        cls.template_dir.cleanup()

    @staticmethod
    def git_in(repo: Path):
        def git(*args) -> str:
            return subprocess.run(["git", "-C", str(repo), *args], check=True, capture_output=True, text=True,
                                  env=GIT_ENV).stdout.strip()
        return git

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        root = Path(self.tmp.name)
        self.repo = root / "checkout"
        shutil.copytree(self.template, self.repo, symlinks=True)
        self.git = self.git_in(self.repo)
        self.item("done", "bug-7d13f0", "A provider CLI that exits early",
                  "Seen in run 44574043691 attempt 1: `immune_boundary::tests::canonical_provider_factory_installs_"
                  "boundary_automatically` failed.", closed=True)
        self.item("done", "bug-b589fe", "A plan check's hand-back try",
                  f"`{PLAN_TEST.rsplit('::', 1)[1]}` failed at plan_runner.rs:11662.", closed=True)
        self.ledger = root / "ledger.jsonl"
        self.calls = root / "gh.calls"
        self.world_file = root / "world.json"
        self.world = {
            "runs": [
                run(40, self.A, "2026-11-18T10:00:00Z", conclusion="failure"),
                run(44574043691, self.A, "2026-11-19T17:09:13Z", attempt=2),
                run(44589959537, self.B, "2026-11-19T18:38:30Z"),
                run(44600000003, self.C, "2026-11-20T09:00:00Z", conclusion="success"),
                run(44600000004, self.B, "2026-11-20T09:05:00Z", workflow="coverage",
                    path=".github/workflows/coverage.yml", conclusion="success"),
                run(44600000005, self.B, "2026-11-20T09:06:00Z", workflow="Docs Lint",
                    path=".github/workflows/docs-lint.yml"),
            ],
            "jobs": {
                "40": [job(401, "Test + Clippy", "success"),
                       job(402, "Layer Check", "cancelled", step="Run layer check")],
                "44574043691": [job(101, "Test + Clippy", "failure"), job(102, "Repository checks", "failure"),
                                job(103, "Formatting", "success"),
                                job(201, "Test + Clippy", "failure", attempt=2),
                                job(202, "Repository checks", "success", attempt=2),
                                job(203, "Formatting", "success", attempt=2)],
                "44589959537": [job(301, "Test + Clippy", "failure"), job(302, "Formatting", "success")],
                "44600000003": [job(501, "Test + Clippy", "success"), job(502, "Repository checks", "success")],
                "44600000004": [job(601, "coverage", "success")],
            },
            "annotations": {"402": [{"annotation_level": "failure",
                                     "message": "The job has exceeded the maximum execution time of 10m0s"}]},
            "logs": {"101": LATER, "102": PY_FAIL, "201": LIB_FAIL, "301": LATER},
        }
        # Job 101 is attempt 1 at A, whose only failure in LATER's text is the rungs test; LATER also shows the
        # plan_runner test passing, which at that point had not failed yet.
        self.save_world()
        self.fake_gh = root / "gh"
        self.fake_gh.write_text(FAKE_GH.format(python=sys.executable, world=str(self.world_file),
                                               calls=str(self.calls)))
        self.fake_gh.chmod(0o755)

    def tearDown(self):
        self.tmp.cleanup()

    def item(self, folder, iid, title, body, *, closed=False):
        status = "done" if closed else "open"
        block = '[closed]\nat = 2026-11-19\nevidence = "fixed"\n' if closed else ""
        d = self.repo / "work" / folder
        d.mkdir(parents=True, exist_ok=True)
        (d / f"{iid}-item.md").write_text(ITEM.format(id=iid, title=title, status=status, closed=block, body=body))

    def save_world(self):
        self.world_file.write_text(json.dumps(self.world))

    def main(self, *args, today="2026-11-25") -> tuple[int, str, str]:
        out, err = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            rc = cf.main(["--repo-dir", str(self.repo), "--ledger", str(self.ledger), "--gh", str(self.fake_gh),
                          "--today", today, "--jobs", "6", *args])
        return rc, out.getvalue(), err.getvalue()

    def records(self, kind=None) -> list[dict]:
        rows = [json.loads(line) for line in self.ledger.read_text().splitlines()]
        return [r for r in rows if kind is None or r["kind"] == kind]

    def calls_made(self) -> list[str]:
        return self.calls.read_text().splitlines() if self.calls.exists() else []


class TestUpdate(CheckoutTest):
    def test_first_update_records_every_run_attempt_failed_job_and_failing_test(self):
        rc, _, err = self.main("--since", "2026-11-01")
        self.assertEqual(rc, 0, err)
        runs = [(r["run_id"], r["attempt"]) for r in self.records("run")]
        self.assertEqual(runs, [(40, 1), (44574043691, 1), (44574043691, 2), (44589959537, 1), (44600000003, 1),
                                (44600000004, 1)])  # date order; Docs Lint is not a test workflow
        jobs = {r["job_id"]: r for r in self.records("job")}
        self.assertEqual(sorted(jobs), [101, 102, 201, 301, 402])
        self.assertEqual((jobs[402]["class"], jobs[402]["logs"], jobs[402]["time_limit"]),
                         ("timeout", "expired", "10m0s"))
        self.assertEqual(jobs[201]["step"], "Run cargo test --workspace")
        # 201 ran after 101: the rungs test was then pending, and 201's log does not show it at all.
        self.assertNotIn("passed", jobs[201])
        # 301 shows the plan_runner test passing after its failure in 201.
        self.assertEqual(jobs[301]["passed"], [["roko_cli src/lib.rs", PLAN_TEST]])
        failures = [(r["job_id"], r["test"]) for r in self.records("failure")]
        self.assertEqual(failures, [(101, RUNG_TEST), (102, PY_TEST), (201, PLAN_TEST), (301, RUNG_TEST)])
        f201 = next(r for r in self.records("failure") if r["job_id"] == 201)
        self.assertEqual({k: f201[k] for k in ("run_id", "attempt", "sha", "date", "workflow", "location")},
                         {"run_id": 44574043691, "attempt": 2, "sha": self.A, "date": "2026-11-19T17:09:13Z",
                          "workflow": "CI", "location": "crates/roko-cli/src/graph_execution/plan_runner.rs:11670"})
        # A run's own record comes after its jobs' records.
        kinds = [(r["kind"], r["run_id"]) for r in self.records() if r["run_id"] == 44589959537]
        self.assertEqual(kinds[-1], ("run", 44589959537))
        # The latest attempt keeps GitHub's conclusion (R0's jobs alone would say "cancelled"); an earlier attempt,
        # which the run listing does not describe, takes its worst job's.
        conclusion = {(r["run_id"], r["attempt"]): r["conclusion"] for r in self.records("run")}
        self.assertEqual(conclusion[(40, 1)], "failure")
        self.assertEqual(conclusion[(44574043691, 1)], "failure")
        self.assertEqual(self.records("run")[0]["jobs"], {"Test + Clippy": "success", "Layer Check": "cancelled"})
        self.assertIn("added 6 run attempt(s), 5 failed job(s), 4 test failure(s)", err)

    def test_a_second_update_adds_nothing_and_fetches_no_job_or_log(self):
        self.main("--since", "2026-11-01")
        before = self.ledger.read_bytes()
        self.calls.unlink()
        rc, _, err = self.main("--since", "2026-11-01")
        self.assertEqual(rc, 0)
        self.assertEqual(self.ledger.read_bytes(), before)
        self.assertTrue(all("/actions/runs?" in c for c in self.calls_made()), self.calls_made())
        self.assertIn("added 0 run attempt(s), 0 failed job(s), 0 test failure(s)", err)

    def test_a_new_run_is_appended_and_the_old_lines_are_left_alone(self):
        self.main("--since", "2026-11-01")
        before = self.ledger.read_bytes()
        self.world["runs"].append(run(44700000007, self.C, "2026-11-21T08:00:00Z"))
        self.world["jobs"]["44700000007"] = [job(701, "Test + Clippy", "failure")]
        self.world["logs"]["701"] = LIB_FAIL
        self.save_world()
        self.calls.unlink()
        self.main("--since", "2026-11-01")
        after = self.ledger.read_bytes()
        self.assertTrue(after.startswith(before))
        added = [json.loads(line) for line in after[len(before):].decode().splitlines()]
        self.assertEqual([(r["kind"], r["run_id"]) for r in added],
                         [("job", 44700000007), ("failure", 44700000007), ("run", 44700000007)])
        self.assertEqual(sorted(c.split("?")[0].rsplit("/", 2)[-2] for c in self.calls_made() if "/jobs" in c
                                or "/logs" in c), ["44700000007", "701"])

    def test_a_rerun_attempt_is_added_once_its_run_is_done_again(self):
        self.world["runs"][1]["run_attempt"] = 1
        self.world["jobs"]["44574043691"] = [j for j in self.world["jobs"]["44574043691"] if j["run_attempt"] == 1]
        self.save_world()
        self.main("--since", "2026-11-01")
        self.assertNotIn((44574043691, 2), [(r["run_id"], r["attempt"]) for r in self.records("run")])
        self.world["runs"][1]["run_attempt"] = 2
        self.world["runs"][1]["status"] = "in_progress"
        self.world["jobs"]["44574043691"] += [job(201, "Test + Clippy", "failure", attempt=2)]
        self.save_world()
        self.main("--since", "2026-11-01")
        self.assertNotIn((44574043691, 2), [(r["run_id"], r["attempt"]) for r in self.records("run")])
        self.world["runs"][1]["status"] = "completed"
        self.save_world()
        self.main("--since", "2026-11-01")
        self.assertEqual([r["attempt"] for r in self.records("run") if r["run_id"] == 44574043691], [1, 2])
        self.assertEqual([r["job_id"] for r in self.records("job") if r["run_id"] == 44574043691], [101, 102, 201])

    def test_a_run_gh_cannot_read_is_left_for_next_time(self):
        self.world["broken"] = ["44589959537"]
        self.save_world()
        rc, _, err = self.main("--since", "2026-11-01")
        self.assertEqual(rc, 1)
        self.assertIn("run 44589959537", err)
        self.assertNotIn(44589959537, [r["run_id"] for r in self.records()])
        self.world["broken"] = []
        self.save_world()
        rc, _, _ = self.main("--since", "2026-11-01")
        self.assertEqual(rc, 0)
        self.assertIn(44589959537, [r["run_id"] for r in self.records("run")])

    def test_dry_run_writes_nothing(self):
        rc, out, err = self.main("--since", "2026-11-01", "--dry-run")
        self.assertEqual(rc, 0)
        self.assertFalse(self.ledger.exists())
        self.assertIn("would add 6 run attempt(s)", err)
        self.assertIn("run 44574043691 attempt 2", out)

    def test_by_default_it_fetches_back_to_the_log_window_and_reports_two_weeks(self):
        self.main(today="2026-12-01")
        self.assertIn("created=%3E%3D2026-09-02", self.calls_made()[0])
        _, out, _ = self.main("--offline", today="2026-12-01")
        self.assertIn("CI failures in runs since 2026-11-17", out)


class TestReport(CheckoutTest):
    def test_the_report_names_the_run_and_where_the_test_failed(self):
        self.main("--since", "2026-11-01")
        rc, out, _ = self.main("--offline", "--since", "2026-11-19")
        self.assertEqual(rc, 0)
        self.assertIn("run 44574043691 attempt 2", out)
        self.assertIn(f"FAILED  -p roko-cli --lib  {PLAN_TEST}", out)
        self.assertIn("at crates/roko-cli/src/graph_execution/plan_runner.rs:11670: assertion `left == right`", out)
        self.assertIn('cancelled at its time limit (10m0s) in step "Run layer check"',
                      self.main("--offline", "--since", "2026-11-18")[1])

    def test_a_failure_then_a_pass_with_the_file_unchanged_needs_an_item(self):
        self.main("--since", "2026-11-01")
        _, out, _ = self.main("--offline", "--since", "2026-11-19")
        block = out.split("Flake candidates", 1)[1]
        # bug-7d13f0 cites run 44574043691 but is about another test; bug-b589fe names the test but is closed and
        # cites another run: neither tracks this failure.
        self.assertIn(f"NEEDS AN ITEM: -p roko-cli --lib  {PLAN_TEST}", block)
        self.assertIn("passed  2026-11-19  CI / Test + Clippy  run 44589959537", block)
        self.assertIn("crates/roko-cli/src/graph_execution/plan_runner.rs unchanged; 1 other file(s) differ", block)
        self.assertIn("cite the run: bug-7d13f0", block)
        self.assertIn("closed, naming the test: bug-b589fe (2026-11-19)", block)

    def test_an_open_item_naming_the_test_tracks_it(self):
        self.item("items", "bug-c0ffee", "The plan check test flakes",
                  f"`{PLAN_TEST}` failed in CI and then passed.")
        self.main("--since", "2026-11-01")
        _, out, _ = self.main("--offline", "--since", "2026-11-19")
        self.assertIn(f"tracked by bug-c0ffee: -p roko-cli --lib  {PLAN_TEST}", out)

    def test_an_item_citing_the_run_and_naming_the_test_tracks_it(self):
        self.item("done", "bug-118d35", "A try's same-size rewrite",
                  f"First seen in run 44574043691 attempt 2: `{PLAN_TEST.rsplit('::', 1)[1]}`.", closed=True)
        self.main("--since", "2026-11-01")
        _, out, _ = self.main("--offline", "--since", "2026-11-19")
        self.assertIn(f"tracked by bug-118d35: -p roko-cli --lib  {PLAN_TEST}", out)

    def test_a_rerun_that_passes_on_the_same_commit_is_a_candidate(self):
        self.main("--since", "2026-11-01")
        _, out, _ = self.main("--offline", "--since", "2026-11-19")
        self.assertIn(f"NEEDS AN ITEM: unittest  {PY_TEST}", out)
        self.assertIn("passed  2026-11-19  CI / Repository checks  run 44574043691 attempt 2", out)
        self.assertIn("(the same commit)", out)

    def test_no_candidate_when_the_file_changed_another_job_passed_or_the_pass_came_first(self):
        # The rungs test failed at A and at B; it passed at C, where rungs.rs changed, in coverage's job at B, and in
        # R0 at A before it failed. None of those is a pass with no change in the same job, later.
        self.main("--since", "2026-11-01")
        _, out, _ = self.main("--offline", "--since", "2026-11-01")
        block = out.split("Flake candidates", 1)[1]
        self.assertNotIn(RUNG_TEST, block)
        self.assertIn("since 2026-11-01: 2, each a test", block)

    def test_a_commit_the_clone_lacks_is_compared_through_gh(self):
        missing = "f" * 40
        self.world["runs"].append(run(44800000008, missing, "2026-11-22T08:00:00Z", conclusion="success"))
        self.world["jobs"]["44800000008"] = [job(801, "Test + Clippy", "success")]
        self.world["runs"] = [r for r in self.world["runs"] if r["id"] != 44589959537]
        path = "crates/roko-cli/src/graph_execution/plan_runner.rs"
        self.world["contents"] = {f"{missing}:{path}": self.git("rev-parse", f"{self.A}:{path}")}
        self.save_world()
        _, out, _ = self.main("--since", "2026-11-19")
        self.assertIn(f"NEEDS AN ITEM: -p roko-cli --lib  {PLAN_TEST}", out)
        self.assertIn("run 44800000008", out)
        self.assertIn(f"{path} unchanged)", out)


class TestHelpers(unittest.TestCase):
    def test_short_names_used_to_find_items(self):
        self.assertEqual(cf.short_name("libtest", PLAN_TEST), PLAN_TEST.rsplit("::", 1)[1])
        self.assertEqual(cf.short_name("unittest", PY_TEST), "test_commit_spans")
        self.assertEqual(cf.short_name("vitest", "src/a.test.ts > Transcript > shows the clock"), "shows the clock")
        self.assertEqual(cf.short_name("check", "out/par-a.txt exists"), "out/par-a.txt exists")
        self.assertEqual(cf.short_name("libtest", "tests::basic"), "tests::basic")  # too short to search alone

    def test_an_attempts_conclusion(self):
        rerun = {"run_attempt": 2, "conclusion": "success"}
        self.assertEqual(cf.attempt_conclusion(rerun, 2, [{"conclusion": "failure"}]), "success")
        self.assertEqual(cf.attempt_conclusion(rerun, 1, [{"conclusion": "success"}, {"conclusion": "failure"}]),
                         "failure")
        self.assertEqual(cf.attempt_conclusion(rerun, 1, [{"conclusion": "cancelled"}, {"conclusion": "success"}]),
                         "cancelled")

    def test_file_of_a_location(self):
        self.assertEqual(cf.file_of("crates/roko-cli/src/a.rs:12"), "crates/roko-cli/src/a.rs")
        self.assertIsNone(cf.file_of("/rustc/abc/library/core/src/option.rs:2"))
        self.assertIsNone(cf.file_of(None))


if __name__ == "__main__":
    unittest.main()
