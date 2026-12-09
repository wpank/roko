+++
id = "gap-c4906e"
kind = "gap"
title = "Coverage runs on every pull request, uncached, for 31-39 of its 45 minutes, on whatever stable is that day (rustup override set stable beats rust-toolchain.toml), though it gates nothing; Plan Validate installs stable that rust-toolchain.toml then replaces"
status = "done"
triage = "verified"
severity = "p3"
goal = "release"
size = "S"
subsystem = ["ci"]
created = 2026-12-09
updated = 2026-12-09
last_verified = 2026-12-09
last_verified_rev = "286e7598f"
source = "refactor round 2026-12-09, worker NB1 (repo audit REPO-06, REPO-04)"
discovered_from = "audit:tmp/refactor-2026-12-09/audit/repo.md#REPO-06"
anchors = [".github/workflows/coverage.yml", ".github/workflows/plan-validate.yml"]
links = { depends_on = [], blocks = [], related = ["find-8cc7ac"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -q 'pull_request' .github/workflows/coverage.yml && grep -q 'workflow_dispatch' .github/workflows/coverage.yml && ! grep -q 'rustup override' .github/workflows/coverage.yml && ! grep -rq 'rust-toolchain@stable' .github/workflows"

[closed]
at = 2026-12-09
at_ts = "2026-12-09T18:37:32Z"
commit = "286e7598f"
forced = false
evidence = "286e7598f: coverage.yml runs on push to main and workflow_dispatch (not on pull requests, where it cost 31.2-38.7 uncached minutes of its 45 in runs 48122282841, 47811538444, 45043181883), installs dtolnay/rust-toolchain@1.96.1 with llvm-tools-preview, drops rustup override set stable, and gets 60 minutes; still no Rust cache on purpose. plan-validate.yml installs @1.96.1 instead of @stable. All workflows parse and every required check is still one unfiltered pull-request job. The verify fails at f042f6fac and passes at 286e7598f."
+++

## Problem

- `.github/workflows/coverage.yml` ran on every pull request and every push to main: an instrumented
  `cargo llvm-cov` build from scratch with no Rust cache, 31.2 to 38.7 minutes in its last three runs
  (48122282841, 47811538444, 45043181883) against a 45-minute limit, that only uploads an HTML report and a
  JSON summary as artifacts. It gates nothing ("informational", find-8cc7ac) and is not a required check.
- It built on whatever `stable` was that day: `dtolnay/rust-toolchain@stable` and then
  `rustup override set stable`, which beats `rust-toolchain.toml` (1.96.1), so coverage measured code
  compiled by a different rustc than every other job.
- `.github/workflows/plan-validate.yml` installed `@stable`, and `rust-toolchain.toml` then made cargo
  download 1.96.1 anyway.

## Why it matters

The largest uncached build on each pull request (a sixth roko build per PR next to the five the repo
audit counted), for an artifact nobody gates on, and close enough to its limit to start timing out.

## Where

`.github/workflows/coverage.yml`, `.github/workflows/plan-validate.yml`.

## Current state

Fixed on branch `work/refactor-ci` (refactor round 2026-12-09, worker NB1).

## Plan

1. Coverage runs on pushes to main and on manual dispatch, on `dtolnay/rust-toolchain@1.96.1` with
   `components: llvm-tools-preview`, without `rustup override set stable`, with a 60-minute limit and,
   deliberately, still no Rust cache (the 10 GB repository budget goes to the CI jobs).
2. Plan Validate installs `@1.96.1`.

## Done when

Coverage no longer starts on pull requests, no workflow installs `@stable` or overrides the pinned
toolchain, and the verify command passes.

## Notes

- Left from the audit's REPO-04: the toolchain version is still written in each workflow that installs
  it (`dtolnay/rust-toolchain@1.96.1`); making `rust-toolchain.toml` the only source needs a step that
  reads it, which can only be proven on a real runner. MSRV's `1.91` and Formatting's `nightly` are named
  on purpose (find-8cc7ac).
- Left from REPO-06: `make coverage` still runs `scripts/coverage.sh` (cargo-tarpaulin) while
  `tools/coverage.sh` (llvm-cov, as CI) has no caller; which local entry point to keep belongs with the
  task-runner cleanup (REPO-07).
