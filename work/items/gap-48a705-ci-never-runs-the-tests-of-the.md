+++
id = "gap-48a705"
kind = "gap"
title = "CI never runs the tests of the repository's own tools: tools/test_work*.py (the work-graph tool) and tools/test_paperlint.py have 93 passing tests and no job, while the hook that runs work.py discards its errors"
status = "open"
triage = "verified"
severity = "p2"
goal = "release"
size = "S"
subsystem = ["ci"]
created = 2026-12-09
updated = 2026-12-09
last_verified = 2026-12-09
last_verified_rev = "f042f6fac"
source = "refactor round 2026-12-09, worker NB1 (repo audit REPO-13)"
discovered_from = "audit:tmp/refactor-2026-12-09/audit/repo.md#REPO-13"
anchors = [".github/workflows/ci.yml", "tools/test_work.py", "tools/test_paperlint.py"]
links = { depends_on = [], blocks = [], related = ["find-8cc7ac", "bug-37a893", "bug-cf7c5b"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "J=\"$(awk '/^  repo-checks:/{f=1;next} /^  [a-z][a-z-]*:$/{f=0} f' .github/workflows/ci.yml)\" && printf '%s\\n' \"$J\" | grep -qF \"python -m unittest discover -s tools -p 'test_*.py'\" && python3 -m unittest discover -s tools -p 'test_*.py'"
+++

## Problem

Six Python test suites for the repository's own tools never run in CI: `tools/test_work.py`,
`tools/test_work_backfill.py`, `tools/test_work_harvest.py`, `tools/test_work_import_checklist.py`,
`tools/test_work_telemetry.py` (the work-graph tool, `tools/work.py`) and `tools/test_paperlint.py`.
`rg -n 'test_work|test_paperlint' .github` was empty. The only Python test steps in CI were
`tools/test_http_route_inventory.py` (job `route-inventory`), the two `tools.docs_integrity` suites
(Docs Lint, path-filtered) and ViabilityBench's.

## Why it matters

`tools/work.py` closes items, renders `work/NOW.md` and `STATUS.md` and backs the `/work-next`,
`/work-batch` and `/work-sweep` skills; a local PostToolUse hook also runs `work.py hook` after every
Bash call with its errors discarded (`2>/dev/null || true`), so a broken `work.py` fails silently
there. Its tests exist, take under a minute and pass, but nothing ran them.

## Where

- `.github/workflows/ci.yml`, new job `repo-checks` ("Repository checks"): `actions/setup-python@v5`
  (3.12, as ViabilityBench's jobs use), then `python -m unittest discover -s tools -p 'test_*.py'`.
- The suites build throwaway git repositories in temp dirs and set a repo-local git identity, so they
  need nothing from the runner (which has no git identity, bug-37a893).

## Current state

Run like a runner would on 2026-12-09 (`env -i`, scratch `HOME` with no git config,
`GIT_CONFIG_NOSYSTEM=1`, `TMPDIR` outside the repository, Python 3.12.8): the discovery runs 117
tests from the seven top-level `tools/test_*.py` modules in about 50 s, all passing (work 46,
paperlint 30, http_route_inventory 24, work_harvest 8, work_telemetry 4, work_backfill 3,
work_import_checklist 2). The route-inventory tests also stay in the required `HTTP route inventory`
job; running them twice costs a fraction of a second, and discovering every `tools/test_*.py` means a
new suite there runs without editing the workflow.

## Plan

Add the job (not a required check; branch protection is Will's), with a 10-minute limit.

## Done when

- CI has a job that runs every `tools/test_*.py` suite on each pull request and push to main.
- A broken `tools/work.py` turns that job red (checked locally: a syntax error in a copy of `tools/`
  makes the discovery exit 1).
- The verify command passes.

## Notes

- `scripts/test_run_evidence_graph.py`, which the audit (REPO-13) also listed, is left out: its
  end-to-end tests run a prebuilt `target/debug/roko` and fail without one, so it belongs in a job
  that builds roko, not in this one. Against a fresh roko it fails 2 of its 9 tests: bug-cf7c5b.
- `tools/docs_integrity/test_*.py` are not discovered (`tools/docs_integrity` has no `__init__.py`);
  Docs Lint runs them.
