+++
id = "find-345562"
kind = "finding"
title = "One Beta/Gamma sampler is copied twice in roko-learn and the Wilson and Wald intervals six times across four crates, so the portal and the terminal show different bands for one pass rate"
status = "done"
triage = "verified"
severity = "p3"
size = "S"
subsystem = ["roko-serve/learning"]
created = 2026-12-10
updated = 2026-12-16
last_verified = 2026-12-16
last_verified_rev = "bff9ccb8d"
source = "tmp/refactor-2026-12-09/audit/learn.md#LEARN-09"
anchors = ["crates/roko-learn/src/oracles/selector.rs::sample_beta", "crates/roko-learn/src/model_router.rs::sample_beta", "crates/roko-learn/src/homeostasis/ev.rs::wilson_interval", "crates/roko-gate/src/audit/estimate.rs::wilson"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test \"$(grep -rlE 'fn sample_gamma' crates/ | wc -l | tr -d ' ')\" = 1 && grep -q 'fn sample_gamma' crates/roko-learn/src/sampling.rs && test \"$(grep -rlE '4\\.0 \\* n \\* n' crates/ | wc -l | tr -d ' ')\" = 1 && grep -q 'pub fn wilson' crates/roko-core/src/stats.rs && cargo test -p roko-core --lib stats:: && cargo test -p roko-learn --lib section_effect"

[closed]
at = 2026-12-16
at_ts = "2026-12-16T19:23:55Z"
commit = "bff9ccb8d"
executor = "claude-agent"
via = "manual"
size = "S"
claimed_at = "2026-12-16T18:23:50Z"
forced = false
evidence = "One implementation each in the lowest crate its callers share: crates/roko-learn/src/sampling.rs holds the model router Beta/Gamma sampler, moved unchanged (seeded section-effect and cascade draws identical), and the router, section effects and the oracle selector use it (the selector copy is gone); crates/roko-core/src/stats.rs holds the Wilson formula (wilson, None for no trials, exact ends at p 0 and 1) and wilson_95 (z 1.96, (0,0) for no trials), used by roko-gate audit/estimate.rs (keeps its Result wrapper), roko-learn homeostasis/ev.rs, loop_audit/sim.rs and prompt_experiment.rs, roko-core dashboard_snapshot.rs and roko-cli learn.rs (six copies, two more than the item listed). Each caller keeps its z and no-trials answer, so results are identical. cascade/types.rs Wald width stays (a routing score, not a displayed band); roko-serve router_state Wald band was already deleted (0ac765f3f). Verify rewritten to one file per implementation (one file for both would put rand into roko-core). Checks: wilson_matches_the_copies_it_replaced within 1e-12, roko-core, roko-learn, roko-gate, roko-neuro lib and integration tests pass, roko-cli learning tests pass, clippy and fmt clean."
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

One Beta/Gamma sampler (`crates/roko-learn/src/sampling.rs`; its callers are all in roko-learn) and one Wilson formula
(`crates/roko-core/src/stats.rs`, the lowest crate its callers share): `grep -rl 'fn sample_gamma' crates/` and
`grep -rl '4.0 \* n \* n' crates/` (the Wilson half-width's z²/4n² term) each find one file (`[[verify]]`), and the
affected crates' tests pass. The verify changed on 2026-12-16 from one file holding both: that would have put `rand`
into roko-core for a sampler only roko-learn uses, and counted every thin `*wilson*` adapter.

## Notes

Not reached in RE1's pass.

2026-12-16 (work/r2-learn): the item listed four Wilson copies; there were six (also `prompt_experiment.rs`'s
`confidence_interval_95` and an inline copy in roko-cli's `commands/learn.rs`). roko-serve's Wald band in
`routes/learning/router_state.rs` was already gone (0ac765f3f deleted the route that computed it), so the portal and
the terminal no longer disagree on it. `cascade/types.rs`'s Wald half-width stays: it is not a displayed band but
the confidence stage's routing score, and the lead asked for identical results; its doc now says what it is.
