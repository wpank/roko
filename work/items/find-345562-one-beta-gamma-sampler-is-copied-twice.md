+++
id = "find-345562"
kind = "finding"
title = "One Beta/Gamma sampler is copied twice in roko-learn and the Wilson and Wald intervals six times across four crates, so the portal and the terminal show different bands for one pass rate"
status = "open"
triage = "unverified"
severity = "p3"
size = "S"
subsystem = ["roko-serve/learning"]
created = 2026-12-10
updated = 2026-12-10
source = "tmp/refactor-2026-12-09/audit/learn.md#LEARN-09"
anchors = ["crates/roko-learn/src/oracles/selector.rs::sample_beta", "crates/roko-learn/src/model_router.rs::sample_beta", "crates/roko-learn/src/homeostasis/ev.rs::wilson_interval", "crates/roko-gate/src/audit/estimate.rs::wilson"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test \"$(grep -rlE 'fn sample_gamma|fn [a-z_]*wilson[a-z_]*' crates/ | wc -l | tr -d ' ')\" = 1 && cargo test -p roko-learn --lib section_effect"
+++

## Problem

One Beta/Gamma sampler exists twice in roko-learn, and the Wilson and normal-approximation intervals are written six
times across four crates, each handling edge cases its own way:

- Marsaglia-Tsang Beta/Gamma: `oracles/selector.rs::sample_beta`/`sample_gamma` (private) and
  `model_router.rs::sample_beta`/`sample_gamma` (`pub(crate)`, also used by `section_effect.rs`). They drifted: the
  selector returns 0.5 when `total < f64::EPSILON`; the router returns 0.5 when `total <= 0.0`, short-cuts shape == 1 to
  an exponential draw, and returns 0 for shape <= 0.
- Wilson: `homeostasis/ev.rs::wilson_interval`/`wilson_interval_at`, `loop_audit/sim.rs` (a method), roko-gate's
  `audit/estimate.rs::wilson` (returns `Result`), roko-core's `dashboard_snapshot.rs::wilson_confidence_interval`.
- Normal approximation (Wald): `cascade/types.rs` and roko-serve's `routes/learning/router_state.rs`
  (`1.96 * (p*(1-p)/trials).sqrt()`), which collapses to width 0 at p = 0 or 1 where the terminal's Wilson band does
  not, so the portal and the terminal show different bands for the same pass rate.

## Why it matters

Small, but each copy fixes n = 0 and p in {0, 1} differently, and two surfaces disagree on one number. Audit finding
LEARN-09 (`tmp/refactor-2026-12-09/audit/learn.md`).

## Where

The files above. Re-verified 2026-12-10 at de3698b09.

## Current state

The audit proposed `roko_primitives::stats`; since then the refactor round's RD1 deleted roko-primitives' math
(roko-primitives keeps `hdc`, `pad` and `tier`), so the shared home needs choosing again. roko-core sits below
roko-gate, roko-learn and roko-serve and already holds one copy.

## Plan

1. One `stats` module (roko-core, or roko-primitives if it is to hold math again) with `sample_beta`, `sample_gamma`,
   `wilson(successes, trials, z)` and `Z_95`, keeping the model_router sampler's behaviour (section_effect and cascade
   fixtures depend on its draw sequence).
2. Point the selector, ev.rs, sim.rs, estimate.rs (keeping its `Result` wrapper) and dashboard_snapshot.rs at it.
3. Switch router_state.rs and cascade/types.rs to Wilson, so displayed bands agree.
4. Expect seeded oracle-selector fixtures to change where the shape-1 short-cut alters draws; check each.

## Done when

`rg -n 'fn sample_gamma|fn \w*wilson\w*' crates` finds only the shared module (`[[verify]]`), and the affected crates'
tests pass.

## Notes

Not reached in RE1's pass.
