+++
id = "find-249e03"
kind = "finding"
title = "roko-compose's BudgetPredictor and load_or_calibrate have no caller since roko run's budget admission was deleted"
status = "done"
triage = "verified"
severity = "p3"
goal = "core"
size = "S"
subsystem = ["roko-compose/budget_predictor"]
created = 2026-12-28
updated = 2026-12-29
last_verified = 2026-12-29
last_verified_rev = "a70df3268"
source = "spend-ceilings worker, refactor round 3 (2026-12-28), found with audit SL-01"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/spend-limits.md#SL-01"
anchors = ["crates/roko-compose/src/budget_predictor.rs::load_or_calibrate"]
links = { depends_on = [], blocks = [], related = ["bug-58ec32"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rn 'budget_predictor' crates/roko-compose/src/lib.rs"

[closed]
at = 2026-12-29
at_ts = "2026-12-28T23:01:35Z"
commit = "f9b1ab6ec"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "f9b1ab6ec deleted roko-compose src/budget_predictor.rs (BudgetPredictor, TaskFeatures, SectionInfluence, load_or_calibrate), its lib.rs module line and re-export, and the README lines about it: +3/-1,064 lines. Re-checked at 72adfe066 with rg -w over crates, apps and tests: only the lib.rs re-export named it; roko-learn self_model TaskFeatures is another type. distributed-context-engineering.md no longer points at a SectionInfluence struct. The verify passes (lib.rs names no budget_predictor). Checks on the branch: rcargo check --workspace --all-targets 0 warnings; cargo test --workspace: roko-compose lib 144 passed (161 with cross-cut-functors), no failure in roko-compose; clippy --workspace -D warnings clean."
+++

## Problem

`roko_compose::budget_predictor` (`BudgetPredictor`, `TaskFeatures`, `SectionInfluence`, `load_or_calibrate`)
has no caller outside roko-compose: its one caller was `roko run`'s `check_budget_admission`, deleted with bug-58ec32.

## Why it matters

1,054 lines that nothing runs, re-exported from roko-compose's root; the crate README now says nothing calls it.

## Where

`crates/roko-compose/src/budget_predictor.rs`, its re-export in `crates/roko-compose/src/lib.rs`.

## Current state

Dead since bug-58ec32 (work/r3-spend-ceilings).

## Plan

Delete the module, its re-export and its tests, and the README lines about it, unless a caller is wanted.

## Done when

`roko-compose` has no `budget_predictor` module; the `[[verify]]` passes.

## Notes

`roko_learn::self_model::features::TaskFeatures` is a different type and stays.
