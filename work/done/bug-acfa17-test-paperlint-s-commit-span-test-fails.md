+++
id = "bug-acfa17"
kind = "bug"
title = "test_paperlint's commit-span test fails about one run in 70 (main's CI run 49312017890): a fixture commit's random short sha comes out all digits, which paperlint doesn't read as a commit"
status = "done"
triage = "verified"
severity = "p2"
goal = "release"
size = "S"
subsystem = ["tools/paperlint", "ci"]
created = 2026-12-18
updated = 2026-12-18
last_verified = 2026-12-18
last_verified_rev = "ba5190055"
source = "CI run 49312017890 on main's push after PR #90 (job 151731826822), refactor round 2, 2026-12-18"
discovered_from = "ci:49312017890"
anchors = ["tools/test_paperlint.py::FixtureRepo", "tools/paperlint.py::COMMIT_SPAN"]
lane = "docs"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "GIT_AUTHOR_DATE='@1765000082 +0000' GIT_COMMITTER_DATE='@1765000082 +0000' python3 -B tools/test_paperlint.py TestCommandLine.test_commit_spans"

[[verify]]
command = "GIT_AUTHOR_DATE='@1765000130 +0000' GIT_COMMITTER_DATE='@1765000130 +0000' python3 -B -c 'import sys; sys.path.insert(0, \"tools\"); import paperlint, test_paperlint as t; c = t.FixtureRepo; c.setUpClass(); c.tearDownClass(); sys.exit(not (paperlint.COMMIT_SPAN.match(c.sha) and paperlint.COMMIT_SPAN.match(c.side)))'"

[closed]
at = 2026-12-18
at_ts = "2026-12-18T12:32:14Z"
commit = "ba5190055"
by = "r2-paperlint-flake (refactor round 2)"
executor = "claude-agent"
via = "work-batch"
model = "claude-opus-5-5"
forced = false
evidence = "ba5190055: FixtureRepo.commit re-makes a fixture commit (--amend with a numbered message, at most 20 tries) until its 9-hex short sha matches paperlint.COMMIT_SPAN, so sha and side always mix letters and digits. Red first with the test unchanged: at commit date @1765000082 +0000 the side sha was 051539555 and test_commit_spans failed with the message of CI run 49312017890 (0 != 1 : paperlint: 1 file clean); at @1765000130 +0000 the main sha was 588964016 and the test passed with Repo.in_history broken. With the fix the side commit is re-made as fb8359220 and the main one as 805633c9f, and both [[verify]] commands pass (each failed before). python3 -m unittest discover -s tools -p test_*.py: 117 OK; tools/test_paperlint.py at both dates: 30 OK each. The other commit-making tools tests (test_work, test_work_backfill, test_work_telemetry) accept any [0-9a-f]{7,40} prefix, so they are not exposed."
+++

## Problem

main's push CI after PR #90 failed Repository checks (run 49312017890, job 151731826822): in `tools/test_paperlint.py`,
`TestCommandLine.test_commit_spans`, subtest `[off HEAD]`, `AssertionError: 0 != 1 : paperlint: 1 file clean`.
paperlint was right. The fixture's random commit sha caused the failure.

`FixtureRepo.setUpClass` makes a commit on `main` (`cls.sha`) and one on a side branch (`cls.side`), and the tests cite
their 9-hex short shas in code spans. paperlint reads a span as a commit only when it has letters and digits both
(`COMMIT_SPAN`; its "not hex enough" case: `1234567` is a number, `defaced` a word). A random 9-hex sha is all digits
about 1 time in 69 ((10/16)^9) and all letters about 1 time in 6,800, and then:

- `side`: the "off HEAD" case draws no finding and fails (the CI failure);
- `sha`: the "in HEAD's history" case passes without checking anything. With `Repo.in_history` broken to answer no
  for every sha, `test_commit_spans` still passes at an all-digit `sha`, and fails as it should at a mixed one.

Pinned commit dates make the fixture deterministic. With `GIT_AUTHOR_DATE` and `GIT_COMMITTER_DATE` both
`@1765000082 +0000`, the side sha is `051539555` and `python3 tools/test_paperlint.py TestCommandLine.test_commit_spans`
fails with CI's message. At `@1765000130 +0000` the main sha is `588964016`. The dates were found by running the real
`setUpClass` over successive dates.

## Why it matters

main goes red about one push in 70, with a message that points nowhere near the cause (release goal: CI must pass), and
one of the test's cases sometimes tests nothing.

## Where

- `tools/test_paperlint.py::FixtureRepo`: `setUpClass` makes the two commits that `sha` and `side` name.
- `tools/paperlint.py::COMMIT_SPAN` and `check_commits`: the letters-and-digits rule both shas must meet.

## Current state

The other tools tests that make commits and cite short shas feed tools that don't care whether a prefix has letters.
`test_work.py` (retire `--by`, `superseded_by`), `test_work_backfill.py` ("Merged in <sha>") and
`test_work_telemetry.py` (`merge_sha`) go through `[0-9a-f]{7,40}` or hand the prefix to `git rev-parse` or
`git rev-list`. At the date above, all of these accept the all-digit `051539555`, so those tests are not exposed.

## Plan

Make each fixture commit through one helper. When the commit's short sha doesn't match `COMMIT_SPAN`, the helper
re-makes it (`--amend` with a numbered message) until it does. The retries are bounded, so a broken `COMMIT_SPAN`
errors out instead of hanging.

## Done when

Both `[[verify]]` commands pass, and each fails before the fix:

1. the commit-span test, at the date that made `side` all digits;
2. both fixture shas match `COMMIT_SPAN`, at the date that made `sha` all digits.

## Notes

The dates assume git's default SHA-1 object format and the fixture's current files, identity and messages. If any of
those changes, the commands still pass, but they no longer force the bad case.
