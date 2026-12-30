+++
id = "gap-e464e6"
kind = "gap"
title = "L1 self-model forecasts swing 0.03-0.97 for a mixed pass rate instead of settling, once warm"
status = "done"
triage = "verified"
severity = "p2"
goal = "cybernetic"
size = "M"
subsystem = ["roko-learn/self-model"]
created = 2026-10-03
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "f2a80b21e"
source = "wave-9 follow-up reports 2026-10-03 (PK52 gap-0c429f)"
discovered_from = "gap-0c429f"
anchors = ["crates/roko-learn/src/self_model/logit.rs::OnlineLogit::update", "crates/roko-learn/src/self_model/model.rs::N_MIN", "tmp/cybernetic-harness/specs/S04-self-model-routing.md:141"]
lane = "rust-cold"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn forecast_settles_at_a_fixed_mixed_pass_rate' crates/roko-learn/ && cargo test -p roko-learn forecast_settles_at_a_fixed_mixed_pass_rate"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T15:25:42Z"
commit = "f2a80b21e"
executor = "claude-agent"
via = "work-batch"
size = "M"
claimed_at = "2026-12-30T13:40:26Z"
forced = false
evidence = "f2a80b21e: OnlineLogit::update grows each feature curvature by w*x^2/4 (the Boehning bound of the 2026-10-15 decision 9, applied to every feature) and keeps the implicit step of fb7136729 (bug-bce0ed). forecast_settles_at_a_fixed_mixed_pass_rate is the decision acceptance: 24 always-on features at a pass rate of 0.6, seeds 1-5, the forecast stays within [0.2, 0.9] from outcome 100 to 400 (0.275-0.882); at 0.9 it stays above 0.7 from outcome 300. Red first on the main rule (h grown by p(1-p)x^2 at the landed forecast): seed 1 reached 0.9058 at outcome 136; the 0.9 case alone failed at seed 4, outcome 336 (0.6717). A Python copy of the update on the same TestRng streams: 30% of 400 seeds leave the 0.6 band on the main rule, 9.5% with the bound. The verify passes at f2a80b21e (1 test run). S04 L1 block (tmp/cybernetic-harness/specs/S04-self-model-routing.md:138-145, gitignored): worktree isolation blocked writing the main checkout, so the change is a patch, S04.patch, in the scratchpad folder work-r4-self-model; it applies cleanly. Tests: roko-learn lib 1187/0, its 11 integration binaries and doctests; roko-cli lib self-model, routing and ladder tests 204/0; learning_wiring_census 4/0; clippy -D warnings and nightly fmt clean."
+++

## Problem

Once the self-model is warm (`outcomes >= N_MIN`, `crates/roko-learn/src/self_model/model.rs:33,116`, `N_MIN = 30`),
its L1 logit forecasts don't settle for a rung with a mixed pass rate. `LogitForecast::update`
(`crates/roko-learn/src/self_model/logit.rs:108-115`):

```rust
let h = self.curvature.entry(name.to_string()).or_insert(0.0);
*h += w * p * (1.0 - p) * value * value;
let step = w * error * value / (*h + LAMBDA2);
*self.weights.entry(name.to_string()).or_insert(0.0) -= step;
```

With roughly 24 always-on features each taking the full `step` on every outcome, and `h` (the curvature/learning
-rate denominator) growing only by `p(1-p)` per update, one outcome moves the aggregate score by about 6 in
log-odds — enough to swing `sigmoid(score)` between 0.03 and 0.97 on consecutive updates, oscillating rather than
converging toward the rung's true pass rate. Nothing in `update` scales the step by the *score's* variance
(`v = Σ x_j²/(h_j+λ2)`, already computed elsewhere in this file for the forecast's own shrinkage term,
`logit.rs:~100`, `(1.0 + π*v/8).sqrt()`) — only each *feature's* own curvature, which several always-on features
sharing credit for the same outcome doesn't account for.

## Why it matters

Goal: cybernetic, M3 self-model (S04). A forecast that swings 0.03-0.97 instead of settling means the
calibration gate (`CalibrationGate::evaluate`, ECE/calibration-in-the-large/BSS/AUROC bounds) would, in practice,
never see it as calibrated — this keeps active mode off indefinitely once the model is warm, defeating the whole
point of having a self-model that's supposed to graduate out of shadow mode.

## Where

- `crates/roko-learn/src/self_model/logit.rs::LogitForecast::update` (the step/curvature computation) and
  `::score`/the `v` computation (the already-available score-variance term this update doesn't use).
- `crates/roko-learn/src/self_model/model.rs::N_MIN` (the warm-up threshold at which this becomes observable).

## Current state

Confirmed as described: no damping term in `update` beyond each feature's own `h`.

## Plan

Two options, as reported:

1. **Scale the update by the score's variance**: something like dividing the step by `(1 + v*p*(1-p))` (using
   the same `v` the forecast's shrinkage term already computes), so a shared outcome's effect on each always-on
   feature shrinks as the aggregate score's uncertainty shrinks.
2. **Damp shared always-on features specifically**: give always-on features their own, faster-growing curvature
   (e.g. a shared pseudo-count), so they individually converge faster and stop contributing large steps once
   well-estimated, without changing every feature's update rule.

Either needs a test simulating many outcomes at a fixed mixed pass rate (e.g. p=0.6) and asserting the forecast's
variance across the tail of updates stays bounded (doesn't keep swinging 0.03-0.97).

## Done when

- At a fixed, mixed true pass rate, repeated outcomes make the L1 forecast converge and stay near that rate,
  not oscillate between near-0 and near-1.
- The `[[verify]]` command passes.

## Notes

- Severity p2, per the report's own framing (a design issue for S04/M3, not yet a committed fix — the two
  options above are suggestions, not a decided approach).
- Discovered during PK52's work (gap-0c429f, done).

2026-10-15 decision (Will delegated it to the coordinator's recommendation, tmp/status-quo/2026-10-15/DECISIONS-2026-10-15.md, decision 9; he can veto it): Option 2, applied to every feature rather than special-casing always-on ones: the curvature grows by the logistic bound, h_j += w * x_j^2 / 4, instead of w * p(1-p) * x_j^2 (Böhning's bound). The step rule is otherwise unchanged. Option 1 as written (divide the step by 1 + v*p(1-p)) is rejected. Acceptance for the item's test forecast_settles_at_a_fixed_mixed_pass_rate: with 24 always-on features at a true pass rate of 0.6, the forecast stays within [0.2, 0.9] from outcome 100 to 400 for 5 seeds. Update S04's description of the update rule in the same change. Why: LogitForecast::update grows h by w*p*(1-p)*x^2 (crates/roko-learn/src/self_model/logit.rs:108-115). When forecasts reach the extremes, p(1-p) is small, so h barely grows and the next step stays large; the oscillation feeds itself. A Python replica of the update and the shrunk forecast (logit.rs:99-100) gave these forecast ranges over outcomes 100-400 at p = 0.6, 5 seeds: 0.04-0.96 today; 0.06-0.94 with option 1 as written; 0.27-0.85 with the bound. The bound is one expression, keeps one update rule for every feature, and is the standard monotone-convergence bound for logistic regression. Self-model mode stays shadow by default (decision 2), so this is safe to change. If vetoed: With option 1 as written, the forecast keeps swinging (0.06-0.94 in simulation) and the item's test cannot pass. With option 2 as filed, always-on features get a separate pseudo-count curvature, and other features keep p(1-p).

Checked 2026-10-27: 2026-10-26 sweep: Will's 2026-10-15 decision (option 2, Böhning's bound, applied to every feature) is recorded in the item body but not yet implemented in code.

2026-12-22 (sweep at 0fce7fe60): fb7136729 (bug-bce0ed) changed OnlineLogit::update to an implicit step (logit.rs:115-140): the score moves by d = w·v·(y − σ(z + d)), so a forecast never passes the outcome; curvature still grows by p'(1 − p')x_j² at the landed forecast (logit.rs:136), not the Böhning bound decided on 2026-10-15. A Python replica of the new update, with 24 always-on features at a true pass rate of 0.6, keeps the forecast within 0.23-0.89 from outcome 100 to 400 for 5 seeds, inside the decision's acceptance band [0.2, 0.9]. What remains: the test forecast_settles_at_a_fixed_mixed_pass_rate (the verify), which would confirm the band on the Rust code, and S04's L1 block (tmp/cybernetic-harness/specs/S04-self-model-routing.md:141-142), which still states the explicit rule h_j += p(1 − p)x_j², w_j −= (p − y)x_j/(h_j + λ2).
