# roko-daimon

The affect engine: a PAD (pleasure, arousal, dominance) state that task outcomes move and that can shift routing.

## What it is

roko-daimon holds an agent's affect state, appraises task events into it, keeps somatic markers (situations and how
they turned out) in a k-d tree, and turns the state into dispatch parameters. It is a layer 2 library
(`[package.metadata.roko] layer = 2`) that depends only on roko-core.

Dependents: roko-cli, roko-serve, roko-compose and roko-learn. Affect is held, so a default plan run does not use
it: only `[daimon] enabled = true` makes a plan run load the state, appraise each settled attempt and let the state
shift each dispatch's routing tier (`graph_daimon_state` in `crates/roko-cli/src/graph_execution/plan_runner.rs`).
roko-serve keeps a `DaimonState` in its app state and appraises the episodes of its own dispatches. roko-learn reads
`TierThresholds` and appraises gate and task outcomes into its runtime-feedback `DaimonState`; roko-compose's affect
functors are behind its parked `cross-cut-functors` feature.

## Main types and functions

- `DaimonState` (`src/lib.rs`): the single entry point. It owns the `AffectState`, the `SomaticLandscape` and the
  `StrategySpaceDefinition` that gives the somatic markers' eight coordinates their meaning. `load_or_new` reads a
  saved state.
- `AffectEngine` (`src/lib.rs`): the trait `DaimonState` implements: `appraise` an `AffectEvent` (such as
  `AffectEvent::TaskOutcome`), `query` the state, `modulate` a `DispatchParams`, `persist` the state.
- `AffectState` and `AlmaLayers` (`src/lib.rs`): the PAD vector with confidence, in three layers that change at
  different speeds (emotion, mood, temperament).
- `SomaticLandscape`, `SomaticMarker` and `StrategyCoordinates` (`src/lib.rs`): situation-outcome associations in an
  eight-dimensional strategy space, queried by nearest neighbour.
- `RetrievalWeights` and `emotional_congruence` (`src/lib.rs`): four-factor scoring (recency, importance, relevance,
  emotional congruence) for memory retrieval.
- `TierThresholds` (`src/phase2_stubs.rs`): the routing tier thresholds an affect state adjusts.
- `policy::DaimonPolicy` (`src/policy.rs`): the affect policy adapter roko-serve's service factory builds.
- `goals` and `life_review` (`src/goals.rs`, `src/life_review.rs`): emergent goal structures and narrative-arc
  classification of an affect history.
- `somatic_ta` (`src/somatic_ta.rs`, behind the `cross-cut-functors` feature): somatic retrieval, a somatic bias for
  oracle predictions, IIT Phi and synergy detection, for roko-compose's daimon functor.

## Invariants and files

- With `[daimon] enabled` off (the default), a plan run builds no daimon state: it appraises no attempt, routing gets
  the neutral policy, and `.roko/daimon/affect.json` is neither read nor written.
- A plan run builds the state only when `[daimon.strategy_space] dimensions` lists exactly eight labels.
- The state on disk is the whole `DaimonState` as JSON; every field but `state` has a serde default, so a file
  without the newer fields still loads. `load_or_new` falls back to a fresh neutral state when the file is missing or
  does not parse: a damaged state file resets affect rather than failing the run.

Files: `.roko/daimon/affect.json`, read and written by a plan run with `[daimon] enabled` (`DaimonPersistenceSink` in
`crates/roko-cli/src/runtime_feedback/plan_completion.rs`) and by roko-serve's app state.

## Cargo features

- `cross-cut-functors` (off by default; parked, decision 9201): compiles `somatic_ta`. Only roko-compose's daimon
  functor uses it, so roko-compose's own `cross-cut-functors` feature turns this one on (9223).

## Testing

```bash
cargo test -p roko-daimon
cargo test -p roko-daimon --features cross-cut-functors   # somatic_ta's tests too
cargo test -p roko-daimon --test pe09_regression
cargo test -p roko-cli --lib default_config_builds_no_daimon_state   # affect stays off on a default plan run
```

- `tests/pe09_regression.rs`: regression coverage for the crate's public contracts.

See [docs/ARCHITECTURE.md, "Feedback and learning"](../../docs/ARCHITECTURE.md#28-feedback-and-learning): the daimon
sink is the only learning sink that hears a plan's completion.

## Why it looks like this

- Affect is held, not deleted: Will chose on 2026-09-29 to hold the affect and dream items rather than park them
  (dec-e70592), so `[daimon] enabled` defaults to off.
- A plan run shares one daimon state between the feedback facade and dispatch, so an appraisal can shift the next
  dispatch's tier (#144).
- Graph runs emit `FeedbackEvent::PlanCompleted` once per plan for the daimon sink alone (q-6b7cca).
