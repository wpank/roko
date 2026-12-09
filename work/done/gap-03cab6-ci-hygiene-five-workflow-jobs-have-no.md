+++
id = "gap-03cab6"
kind = "gap"
title = "CI hygiene: five workflow jobs have no timeout-minutes (GitHub's default is six hours), the Release check keeps the 60-minute limit CI raised to 120 for the same work (bug-623001), release.yml claims to use cargo-dist, and the deploy and image workflows still say to set ALLOW_PUBLIC_DEPLOY once bug-7eef96 is fixed, which it is"
status = "done"
triage = "verified"
severity = "p3"
goal = "release"
size = "S"
subsystem = ["ci"]
created = 2026-12-09
updated = 2026-12-09
last_verified = 2026-12-09
last_verified_rev = "515c6b654"
source = "refactor round 2026-12-09, worker NB1 (repo audit REPO-05, REPO-15, REPO-21)"
discovered_from = "audit:tmp/refactor-2026-12-09/audit/repo.md#REPO-05"
anchors = [".github/workflows/release.yml", ".github/workflows/docs-lint.yml", ".github/workflows/deploy-fly.yml", ".github/workflows/docker-publish.yml"]
links = { depends_on = [], blocks = [], related = ["bug-623001", "gap-8636f8", "bug-7eef96", "find-8cc7ac"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "python3 -c \"import glob,sys,yaml; bad=[f+':'+j for f in sorted(glob.glob('.github/workflows/*.yml')) for j,d in (yaml.safe_load(open(f)).get('jobs') or {}).items() if 'uses' not in d and 'timeout-minutes' not in d]; print(bad); sys.exit(1 if bad else 0)\" && ! grep -q 'cargo-dist' .github/workflows/release.yml && ! grep -q 'To re-enable after the fix' .github/workflows/deploy-fly.yml .github/workflows/docker-publish.yml && awk '/^  check:/{f=1} f && /timeout-minutes:/{print; exit}' .github/workflows/release.yml | grep -q 'timeout-minutes: 120'"

[closed]
at = 2026-12-09
at_ts = "2026-12-09T18:36:01Z"
commit = "515c6b654"
forced = false
evidence = "515c6b654: timeout-minutes on the five jobs that had none (docs-lint 10, release build 120 and release 15, Fly deploy 60, image publishing 90); release.yml check 60 to 120 as CI (bug-623001); release.yml header no longer claims cargo-dist; deploy-fly.yml and docker-publish.yml say ALLOW_PUBLIC_DEPLOY stays unset because publishing needs Will go (gap-8636f8), bug-7eef96 being fixed; the gate itself is unchanged. All workflows parse; a script finds every job with a limit and each required check on one unfiltered pull-request job. The verify fails at f042f6fac and passes at 515c6b654."
+++

## Problem

Four leftovers in the workflow files, found on 2026-12-09:

1. Five jobs had no `timeout-minutes`, so GitHub's default of 360 minutes applied: `docs-lint.yml`
   (`docs-lint`), `release.yml` (`build`, `release`), `deploy-fly.yml` (`deploy`) and
   `docker-publish.yml` (`build-and-push`). A hung step holds a runner for six hours.
2. `release.yml`'s `check` job runs the same `cargo clippy --workspace` and `cargo test --workspace` as
   CI's Test + Clippy with `timeout-minutes: 60`, the limit CI had to raise to 120 because a cold run
   outlasts 60 minutes and a cancelled job saves no cache (bug-623001). Its cache key (job `check` of
   workflow Release) is never warmed by CI, so the first tag build would likely be cancelled before any
   binary is built.
3. `release.yml`'s header said "Uses cargo-dist to build binaries"; the jobs are a hand-written cargo
   matrix and nothing reads `[workspace.metadata.dist]`.
4. `deploy-fly.yml` and `docker-publish.yml` said they are "Held off until bug-7eef96 ... is fixed ... To
   re-enable after the fix, set the repository variable ALLOW_PUBLIC_DEPLOY=true". bug-7eef96 is done
   (`work/done/`), so the comment now reads as an invitation; the real gate is publishing, which needs
   Will's go (gap-8636f8).

## Why it matters

Runner time and honest comments: the next person to read the deploy workflows should not conclude that
public deploys are cleared, and a tag build should not die at a limit CI already knows is too short.

## Where

`.github/workflows/docs-lint.yml`, `release.yml`, `deploy-fly.yml`, `docker-publish.yml`.

## Current state

Fixed on branch `work/refactor-ci` (refactor round 2026-12-09, worker NB1).

## Plan

Limits sized to each job's work: Docs Lint 10 (Python and grep over Markdown), Release `check` 120 (as
CI), `build` 120 (a cold thin-LTO release build per target), `release` 15, Fly deploy 60 (a remote
release build), image publishing 90. Rewrite the header and the two hold comments; the
`ALLOW_PUBLIC_DEPLOY` gate itself is unchanged.

## Done when

Every job in `.github/workflows/` has a `timeout-minutes`, the verify command passes, and nothing
publishes or deploys differently.

## Notes

- `release.yml` is the anchor of the held gap-8636f8 (publishing). This change only edits limits and a
  comment; it neither publishes nor makes publishing possible.
- Left for Will (release tooling choices): `cliff.toml` (the Release job's `git-cliff` branch never runs,
  as nothing installs it), `release-plz.toml` (no workflow) and `[workspace.metadata.dist]` (unused); the
  repo audit's REPO-05 proposes deleting them or wiring them in.
