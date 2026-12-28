# roko-conductor

Watchers that scan a running attempt's signals for trouble, and the policy that turns what they find into one
decision: carry on, restart the attempt, or fail the run.

## What it is

Layer 3. It depends on roko-core and roko-learn, and only roko-cli depends on it.

On a Graph plan run, roko-cli's task dispatcher supervises each running attempt with a `Conductor` built from the
`[conductor]` config section. `crates/roko-cli/src/graph_task_dispatch/supervision.rs` feeds each attempt's signals
into a ring (`crates/roko-cli/src/runner/conductor_adapter.rs`) and evaluates the conductor over them on a ticker.
A `Restart` cancels the attempt, which retries under its task's `max_retries`; a `Fail` stops the run with an error
that names the watcher. `[conductor] supervise = false` turns supervision off.

## Main types and functions

- `Conductor` (`src/conductor.rs`): runs every watcher over a signal stream and merges their outputs through the
  intervention policy into one `ConductorDecision` (`evaluate`, or `evaluate_full` for the cognitive signals as
  well). `from_config` takes each watcher's thresholds from `[conductor.watchers.*]`;
  `record_intervention_outcome` tells it whether a restart helped.
- `ConductorDecision` (re-exported from roko-core's `src/conductor.rs`): `Continue`, `Nudge`, `ForceAdvance`,
  `Restart` or `Fail`.
- Watchers (`src/watchers/`): each implements the kernel `React` trait and looks for one pattern: ghost turns
  (`ghost-turn`), a task whose verify runs keep failing (`iteration-loop`), growing test failures
  (`test-failure-budget`) and the same compile error again (`compile-fail-repeat`). Each reads a signal a Graph
  run brings to an evaluation; a plan's spend is held to its budget before each model call, and disk admission
  serialises attempts under disk pressure, so the conductor watches neither (find-a2f66a).
- `InterventionPolicy` and `WorstSeverityPolicy` (`src/interventions.rs`): map each watcher's `Severity` to a
  decision; info is logged, a warning restarts, a critical finding fails. Of equal severities the later watcher
  wins, and the conductor lists its watchers general first, so a specific one's reason wins a tie.
- `CircuitBreaker` (`src/circuit_breaker.rs`): a per-plan failure budget, with `HoltForecaster` to warn before it
  trips.
- `ThresholdLearner` (`src/threshold_learner.rs`): moves a watcher's thresholds by whether its interventions
  helped. `PatternDetector` (`src/pattern_detector.rs`): compound patterns across watcher families, with hysteresis.
- Exported, but nothing outside the crate calls them: `diagnosis` (`DiagnosisEngine`), `health` (`HealthMonitor`),
  `self_healing`, `state_machine`, `stuck_detection` (`StuckDetector`) and `yerkes_dodson`.

## Invariants and files

- Watchers are pure: they read `&[Signal]` and return intervention signals, with no side effects. The conductor
  holds the state (circuit breaker, threshold learner, pattern detector).
- roko-cli evaluates each attempt's signals on their own, so one task's signals never break or extend another's
  patterns, and a restart names the attempt it cancels.
- On a Graph run the conductor evaluates an attempt's start and its live messages and tool calls, then its task's
  settled verify runs (gate verdicts and compile diagnostics), which its four watchers read.
- `Nudge` and `ForceAdvance` are not carried out on a Graph run.
- With a metric registry attached (`attach_metrics`), each evaluation is counted on `/metrics` as well as in
  tracing.
- It reads and writes no `.roko/` file. The threshold learner lives as long as its conductor:
  `ThresholdLearner::load_or_new` and `save` exist, but nothing calls them.

## Cargo features

None.

## Testing

```bash
cargo test -p roko-conductor
cargo test -p roko-conductor --test property_tests
```

- `tests/property_tests.rs`: property tests (proptest) of the circuit breaker and the other core types.
- The unit tests sit beside each watcher in `src/watchers/` and beside the conductor in `src/conductor.rs`.

## Why it looks like this

- The conductor supervises Graph attempts one attempt at a time, beside the stall watchdog (spec-a0403b), and
  does so unless `[conductor] supervise = false` (decision 1210).
- The test and compile watchers compare a task's verify runs across attempts, because a verify run settles after
  the provider call ends (gap-1a7f9c).
- Seven watchers whose signal no Graph run produces were removed: review-loop, disk-pressure, retrieval-precision,
  spec-drift, time-overrun, context-window-pressure and stuck-pattern (find-06bbc6). Their `[conductor.watchers.*]`
  sections and the `[conductor]` context-window settings were removed from the config schema: an old roko.toml that
  sets one loads with a warning that says so.
  `iteration-loop` counts a task's failed verify runs and fires at `warning`, so it never masks the cause a
  specific watcher names for the same runs.
- `Nudge`, `ForceAdvance` and a reaction to failing gates wait on gap-ebd656, which Will put on hold rather than
  park (dec-e70592).
- Conductor evaluations reach `/metrics`, not only tracing (gap-a95898, `5efe0b4a4`).
