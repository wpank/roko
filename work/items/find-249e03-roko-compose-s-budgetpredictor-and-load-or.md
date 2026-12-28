+++
id = "find-249e03"
kind = "finding"
title = "roko-compose's BudgetPredictor and load_or_calibrate have no caller since roko run's budget admission was deleted"
status = "open"
triage = "verified"
severity = "p3"
goal = "core"
size = "S"
subsystem = ["roko-compose/budget_predictor"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
source = "spend-ceilings worker, refactor round 3 (2026-12-28), found with audit SL-01"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/spend-limits.md#SL-01"
anchors = ["crates/roko-compose/src/budget_predictor.rs::load_or_calibrate"]
links = { depends_on = [], blocks = [], related = ["bug-58ec32"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rn 'budget_predictor' crates/roko-compose/src/lib.rs"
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
