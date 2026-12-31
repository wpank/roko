+++
id = "q-22bf2c"
kind = "question"
title = "Should a first try take L1's forecast while L1 beats L0 on recent first tries? L0's is lesson-blind, so with lessons on the self-model's gate rarely holds"
status = "open"
triage = "verified"
severity = "p2"
goal = "cybernetic"
size = "M"
subsystem = ["roko-learn/self_model"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
source = "work/r4-self-model 2026-12-30: gap-7c041c's notes (once fixed, first tries could go back to L1)"
discovered_from = "gap-7c041c"
anchors = ["crates/roko-learn/src/self_model/model.rs::forecast_arm"]
links = { depends_on = [], blocks = [], related = ["gap-7c041c", "gap-3f36a6", "gap-e464e6", "gap-dd89ff"], supersedes = [], duplicate_of = "" }
+++

## Problem

Since gap-3f36a6 (74946738a, its decision A), every first try is forecast from L0's per-arm rate
(`crates/roko-learn/src/self_model/model.rs::forecast_arm`): on ladder data the arm and the attempt order move
together, and L1 credited the order. L0 sees no task content, so its forecast for a first try is the same whether or
not the prompt carries the stored lesson that decides it.

In the start-rung demo's half-holdout series (`fix-lessons-h50`: cheap passes its first try exactly when the prompt
carries the lesson), the ten runs since gap-3f36a6 show it. They are the evidence sets `AB`, `v7-after-ad16cc844`,
`v7-before-a1d12fc1c` and `v7-fg-e0-d1` to `v7-fg-e0-d7` under
`tmp/hermes-roko-v6/learning-research/evidence/start-rung/`:
- every warm first try of cheap is forecast on basis `prior`, at 0.13–0.47 with or without the lesson (exactly 0 in
  `v7-before-a1d12fc1c`, bug-7683aa's saturated false-green head);
- ECE is above 0.08 after 26–33 of each run's 27–33 warm tasks;
- the gate became eligible in one run of the ten (`v7-fg-e0-d3`, after task 23; 2 self-model starts of 45), and in
  the other nine never ("Gate first eligible after task None; self-model starts: 0 of 45").

At 5ca1cb3ac (the `merged` set), when L1 still forecast first tries, the gate first held after task 41.

## Why it matters

Goal: cybernetic (S04, M3). With lessons on, an active self-model cannot act on such a family, and the lesson
features (gap-dd89ff) inform only retries and climbs, never the start. gap-7c041c's notes anticipated this: once its
first warm forecasts beat L0's, first tries could go back to L1 for lesson-aware starts.

## Where

- `crates/roko-learn/src/self_model/model.rs::forecast_arm`: a first try takes L0's per-arm rate; L1 forecasts
  retries and climbs.
- `crates/roko-learn/src/self_model/recal.rs::Recalibrator`: the pattern for a forecaster that must earn its place
  (a map is used only while it beats the raw forecasts' Brier on held-out outcomes).

## Current state

- With gap-e464e6's bound (branch `work/r4-self-model`), L1's raw forecast for cheap's first try on the demo's chains
  (`model.rs::first_warm_forecasts`, the first 16 tasks after warm-up, 400 seeds):
  - Brier 0.143 against L0's 0.297, lower on 400 of 400 seeds;
  - on the lesson's side of 0.5 for 79% of them: 65% at the first warm task, 86–89% by the 16th;
  - on warm tasks 17–32, 94.5% on the right side, Brier 0.069 against L0's 0.290.
- On ladder-ordered data L1 still credits the attempt order:
  `ladder_ordered_outcomes_do_not_confound_the_start_forecast` is why first tries left L1, and the bound does not
  change the features.

## Why this needs Will

It partly reverses gap-3f36a6's decision A. Options:

1. **Keep L0 for every first try (today).** Safe from the arm-by-order confound. Lessons cannot steer a start, and
   with lessons on the gate rarely holds.
2. **A handover per arm**, as `Recalibrator` does for its map: an arm's first try takes L1's forecast only while L1's
   Brier on that arm's recent first tries beats L0's on the same outcomes, else L0's. A rung that has never started
   a task has no first tries to score and keeps L0. The handover is meant to catch the case of gap-3f36a6, where
   warm L1 forecast cheap's first try at 0.95 after seven failures; that is untested.
3. **An arm-by-order feature** (an attempt one-hot per model, say), so L1 can tell a third try's pass from a first
   try's. A feature-schema change: a new predictor version, with every workspace's state set aside.

Recommendation: option 2, with a test that keeps `ladder_ordered_outcomes_do_not_confound_the_start_forecast` green
and starts lesson-carrying tasks on cheap in the demo's chains, and the `fix-lessons-h50` series ($0,
`tmp/hermes-roko-v6/learning-research/scripts/rung_rerun.sh`) as the end-to-end check.

## Notes

- Raised while closing gap-e464e6 and gap-7c041c (branch `work/r4-self-model`, 2026-12-30).
- In gap-7c041c's Python replica a Brier handover scored worse on first tries than L1 alone (76% on the right side,
  Brier 0.168, against 80% and 0.144 over 200 seeds), and far better than L0 alone (Brier 0.296), which is what first
  tries use today.
