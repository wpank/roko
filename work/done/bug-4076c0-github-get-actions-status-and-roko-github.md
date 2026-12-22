+++
id = "bug-4076c0"
kind = "bug"
title = "github.get_actions_status and roko github status read the combined commit-status API, which reports a commit that has only GitHub Actions checks as pending"
status = "done"
triage = "verified"
severity = "p3"
size = "S"
subsystem = ["roko-mcp-github"]
created = 2026-12-16
updated = 2026-12-16
last_verified = 2026-12-16
last_verified_rev = "84fd07183"
source = "find-7fc5db split (refactor round 2, R2-9 sec, 2026-12-16)"
discovered_from = "find-7fc5db"
anchors = ["crates/roko-mcp-github/src/lib.rs", "crates/roko-cli/src/commands/github.rs"]
links = { depends_on = [], blocks = [], related = ["find-7fc5db"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -q 'check-runs' crates/roko-mcp-github/src/lib.rs"

[closed]
at = 2026-12-16
at_ts = "2026-12-16T20:38:18Z"
commit = "84fd07183"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-16T18:24:38Z"
forced = false
evidence = "84fd07183: GitHubClient::get_actions_status reads the commit check-runs and the combined status and folds them (fold_ci_state); get_actions_status_reads_check_runs_and_commit_statuses was red (pending) and reads success for a commit with only passing check runs; the verify grep passes; rcargo test -p roko-mcp-github 43 pass"
+++

## Problem

`github.get_actions_status` (`crates/roko-mcp-github/src/lib.rs`, the `/repos/{owner}/{repo}/commits/{ref}/status`
request) and the CI state `roko github status` shows read GitHub's combined commit-status API. GitHub Actions reports
through the Checks API (check runs and suites), not commit statuses, so a commit whose only CI is Actions has an empty
combined status, `pending`, whatever its checks did.

## Why it matters

`roko github status` and an agent's `get_actions_status` call say CI is pending for a commit whose checks passed or
failed (find-7fc5db point 4).

## Where

`crates/roko-mcp-github/src/lib.rs` (the status request), the CI state in `crates/roko-cli/src/commands/github.rs` and
`crates/roko-cli/src/github_ops_impl.rs`.

## Current state

Split out of find-7fc5db.

## Plan

Read `/repos/{owner}/{repo}/commits/{ref}/check-runs` (and the combined status for third-party CI), and fold them into
one state: failure if any failed, pending if any is still running, success when all passed. Test against a stand-in
server, as the existing status test does.

## Done when

The verify passes and a test shows a commit with only passing check runs reads as success.
