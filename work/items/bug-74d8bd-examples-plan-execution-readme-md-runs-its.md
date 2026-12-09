+++
id = "bug-74d8bd"
kind = "bug"
title = "examples/plan-execution/README.md runs its plan with --engine runner-v2, which exits with an error, and says state lives in .roko/state/state-snapshot.json"
status = "open"
triage = "verified"
severity = "p2"
goal = "tooling"
size = "S"
subsystem = ["docs/examples"]
created = 2026-12-09
updated = 2026-12-09
last_verified = 2026-12-09
source = "audit:tmp/refactor-2026-12-09/audit/repo.md#REPO-17"
discovered_from = "audit:refactor-2026-12-09 repo (REPO-17)"
anchors = ["examples/plan-execution/README.md"]
lane = "docs"
links = { depends_on = [], blocks = [], related = ["gap-d4c763"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -nE 'runner-v2|state-snapshot[.]json' examples/plan-execution/README.md"
+++

## Problem

`examples/plan-execution/README.md`, the example `examples/plan-workflow/README.md` sends readers to for "every
field" and "detailed execution guidance", walks a newcomer through `roko plan run plans/my-first-plan --engine
runner-v2` (also for resume and for a fresh run), shows `[runner-v2]` sample output, and says state lives in
`.roko/state/state-snapshot.json`. Runner-v2 was deleted on 2026-09-06 (`6b5da8616`): `--engine runner-v2` exits
with an error (`crates/roko-cli/src/commands/plan.rs`), and a Graph run checkpoints under
`.roko/state/graph/<plan>/`. Its "what happens during execution" list describes Runner-v2's loop (the 7-rung gate
pipeline on every task), not the Graph run's (the task's verify steps, then `[[gates.rungs]]`).

## Why it matters

Goal `tooling`: the first example a newcomer runs fails at its main command. Found by the refactor round's repo
audit (2026-12-09), REPO-17.

## Where

`examples/plan-execution/README.md` (the intro, sections 3, 4 and 7).

## Current state

The `tasks.toml` field reference in the same file is still useful, and `examples/plan-workflow/README.md` links
it, so the file is fixed rather than deleted.

## Plan

Rewrite the execution, resume and troubleshooting steps around the Graph run (`roko run plans/<dir>` /
`roko plan run`), describe output without inventing a transcript, and name the real state paths.

## Done when

The `[[verify]]` command passes.

## Notes

REPO-17's other proposal, one roko-core test that parses every `examples/roko-*.toml`, needs Rust and is not part
of this item.
