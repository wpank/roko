+++
id = "bug-71990f"
kind = "bug"
title = "Agent-run debris is tracked in the repository: five empty root files named after a mis-split cargo command, a root src/ that nothing compiles, and .local-bin/cargo, a no-op script that exits 0 and would turn every cargo check green if put on PATH"
status = "done"
triage = "verified"
severity = "p2"
goal = "release"
size = "S"
subsystem = ["repo"]
created = 2026-12-09
updated = 2026-12-09
last_verified = 2026-12-09
last_verified_rev = "7738f1b4e"
source = "refactor round 2026-12-09, worker NB1 (repo audit REPO-01)"
discovered_from = "audit:tmp/refactor-2026-12-09/audit/repo.md#REPO-01"
anchors = [".github/workflows/ci.yml", "Cargo.toml"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test -z \"$(git ls-files -- '-p' 'RUSTFLAGS=-C link-arg=-fuse-ld=mold' build cargo roko-cli hello.txt src .local-bin .claire test-results)\" && grep -q 'name: No agent-run debris in the repository' .github/workflows/ci.yml"

[closed]
at = 2026-12-09
at_ts = "2026-12-09T18:32:06Z"
commit = "7738f1b4e"
forced = false
evidence = "7738f1b4e: git rm of 21 tracked debris files: the empty root files -p, RUSTFLAGS=-C link-arg=-fuse-ld=mold, build, cargo, roko-cli (34bc12d86), hello.txt and the root src/ calculator (57f5ddf69, 3f7cbcfa7), .local-bin/cargo (a no-op that exits 0, 9c61a255d), the .claire/ worktree file and test-results/.last-run.json; rg outside tmp and work finds no reference. ci.yml job repo-checks gains the step No agent-run debris in the repository (fails on an empty tracked root file, a tracked root src/ or a tracked file named cargo): its run text under bash -e passes on 7738f1b4e and fails on main naming exactly that debris. The verify fails at f042f6fac and passes at 7738f1b4e."
+++

## Problem

Agent runs that committed in a checkout left debris in the repository, all tracked:

- Five empty files at the root, `-p`, `RUSTFLAGS=-C link-arg=-fuse-ld=mold`, `build`, `cargo` and
  `roko-cli` (blob `e69de29`, from `34bc12d86 feat: Reply with only the word: pong`): the words of
  `RUSTFLAGS=-C link-arg=-fuse-ld=mold cargo build -p roko-cli`, each turned into a file.
- `hello.txt` and a root `src/` (12 files of a "CLI calculator", `57f5ddf69` and `3f7cbcfa7 feat: Build a
  CLI calculator in Rust`). The root `Cargo.toml` is a workspace with no package, so nothing compiles it.
- `.local-bin/cargo` (`9c61a255d`): `echo "cargo $1: skipped (deferred to merge pipeline)"; exit 0`.
- `.claire/worktrees/agent-adbd1807/crates/roko-serve/src/routes/isfr.rs` (a typo of `.claude/`) and
  `test-results/.last-run.json` (a Playwright run's leftover).

`rg` outside `tmp/` and `work/` finds no reference to any of them (the `hello.txt` matches are test
fixtures that write their own file in a temp dir; `test-results` matches are `demo/demo-app`'s).

## Why it matters

A newcomer reads the root `src/` as roko's source. Worse, `.local-bin/cargo` turns any cargo verify into
a pass the moment a script or agent puts `.local-bin` on `PATH`: a silent false green, the failure roko's
gates exist to stop. Nothing stopped such files from being committed, so it would happen again.

## Where

The repository root, plus `.github/workflows/ci.yml`, job `repo-checks` ("Repository checks"), step "No
agent-run debris in the repository".

## Current state

Deleted on branch `work/refactor-ci` (refactor round 2026-12-09, worker NB1), and the CI step added.

## Plan

1. `git rm` the files above (21 files).
2. A CI step that fails on an empty tracked file at the root, on a tracked root `src/`, and on any tracked
   file named `cargo`.

## Done when

The files are gone, the CI step exists and passes on the cleaned tree and fails on main's (checked
locally by running the step's own `run:` text with `bash -e`), and the verify command passes.

## Notes

No `.gitignore` change is needed for the removals (`.gitignore` edits need Will's approval).
