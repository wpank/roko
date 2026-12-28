# Watcher Ensemble

> Depth file for [30-CONDUCTOR.md](../../30-CONDUCTOR.md) section 2.
> Source: `crates/roko-conductor/src/watchers/`,
>         `crates/roko-conductor/src/conductor.rs`

---

## 1. The React Trait

Every watcher implements the kernel `React` trait (`crates/roko-core/src/traits.rs`):

```rust
pub trait React: Cell + Send + Sync {
    fn decide(&self, stream: &[Signal], ctx: &Context) -> Vec<Signal>;
    // decide_with_pulses() has a default that calls decide()
    fn name(&self) -> &str;
}
```

`decide()` receives the signal stream and returns intervention signals. An empty
return means "healthy -- nothing to report." A non-empty return means the watcher
has found its pattern: each signal is a `Custom("conductor.intervention")` with a
`watcher` tag and a `severity` tag, which the Conductor turns into a
`WatcherOutput`. A watcher's `Cell` id is its name.

---

## 2. Watcher Catalog

The Conductor runs the watchers in this order (`default_watchers()` in
`conductor.rs`, general before specific; section 4 says why). Each one fires at
`warning`, which the worst-severity policy turns into `Restart`. Its threshold
comes from `[conductor.watchers.*]` when that key is set (`Conductor::from_config`),
else from the constant below.

### 2.1 Ghost Turn Detector

**Module**: `watchers/ghost_turn.rs`
**Constant**: `MAX_GHOST_TURNS = 3`
(`[conductor.watchers.ghost_turn] max_consecutive`)
**Watcher name**: `ghost-turn`

Detects agent turns that produce nothing. It reads `Custom("conductor.ghost_turn")`
signals and counts, from the end of the stream, the turns in a row whose
`output_meaningful` is false and whose `net_new_changes` is 0. At three it fires.
Any other signal at the end of the stream breaks the run.

On a Graph run each message of an attempt's live output is such a turn: an empty
message, or one that repeats the attempt's previous message, is not meaningful.
A tool call is a meaningful turn, so an agent that acts ends a run of ghost turns.

**Severity**: Warning. The intervention carries the plan, task, role, model, cost
and duration of the last turn as tags.

**Why three, not one**: A single empty response can be a transient API issue. Two
might be a flaky connection. Three in a row mean the agent has entered a degenerate
state and will not recover without intervention.

### 2.2 Iteration Loop Detector

**Module**: `watchers/iteration_loop.rs`
**Constant**: `MAX_IMPLEMENTER_ATTEMPTS = 3`, alias `MAX_ITERATION_LOOP`
(`[conductor.watchers.iteration_loop] max_iterations`)
**Watcher name**: `iteration-loop`

Detects a task whose verify runs keep failing. It reads `GateVerdict` signals whose
JSON body names `plan_id`, `task` and `passed`, takes the task of the latest one,
and counts that task's runs that failed in a row, from the latest back. At three it
fires; a pass starts the count again.

**Severity**: Warning. The task's retry budget and the model ladder already bound its
retries, so the watcher only says that the task is looping. At critical it would
mask the cause that `test-failure-budget` or `compile-fail-repeat` names for the same
runs.

### 2.3 Test Failure Budget Detector

**Module**: `watchers/test_failure_budget.rs`
**Constant**: `MIN_FAILURE_INCREASE = 1`
(`[conductor.watchers.test_failure_budget] min_failure_increase`)
**Watcher name**: `test-failure-budget`

Detects test failures growing. It reads `GateVerdict` signals whose body has a
`plan_id` and a `test_count` object, takes the first `failed` count it sees for each
plan as the baseline, and fires when the latest count exceeds the baseline by at
least `MIN_FAILURE_INCREASE`. A verdict with no test count is skipped.

**Severity**: Warning. The intervention carries the baseline, the current count and
the increase as tags.

The agent is making things worse, not better: if a task's checks start with 1
failing test and then report 3, it has introduced 2 regressions.

### 2.4 Compile Fail Repeat Detector

**Module**: `watchers/compile_fail_repeat.rs`
**Constant**: `MAX_IDENTICAL_COMPILE_FAILURES = 3`, alias `MAX_COMPILE_FAIL_REPEAT`
(`[conductor.watchers.compile_fail_repeat] max_repeats`)
**Watcher name**: `compile-fail-repeat`

Detects the same compile error again and again. It reads `CompileDiagnostic`
signals and fires when the last three carry the same error: the body text, or the
`message` field of a JSON body.

**Severity**: Warning. The intervention quotes the error, cut at 100 bytes.

**Why this matters**: An agent stuck on a compile error is the most common form of
agent loop. Without intervention, the cycle continues until the task runs out of
retries.

---

## 3. What a Graph Run Feeds the Watchers

On a Graph plan run, roko-cli supervises each running attempt
(`crates/roko-cli/src/graph_task_dispatch/supervision.rs`), and the mappers in
`crates/roko-cli/src/runner/conductor_adapter.rs` turn what happens into signals:

| Signal | Comes from | Read by |
|--------|-----------|---------|
| `PlanPhase` (`dispatch`) | An attempt's start | The circuit breaker, for the plan ID |
| `Custom("conductor.ghost_turn")` | Each message and tool call of an attempt's live output | `ghost-turn` |
| `GateVerdict` | Each settled verify run of a task: `passed`, and the tests it counted | `iteration-loop`, `test-failure-budget` |
| `CompileDiagnostic` | The first compiler error of a failed verify step, by code, message and file | `compile-fail-repeat` |

The plan host evaluates the Conductor every 5 s over each running attempt's own
signals. A `Restart` from them cancels the attempt, which retries under its task's
`max_retries`. A task's verify run settles after its provider call, so its verdict
and diagnostic are kept as the task's evidence. When an attempt's own signals call
for nothing, the Conductor evaluates them again after that evidence, so
`iteration-loop`, `test-failure-budget` and `compile-fail-repeat` compare the task's
verify runs across its attempts. What that calls for is advice: it is published as
an advisory diagnosis and cancels nothing.

The test `every_conductor_watcher_can_fire_on_a_graph_run` in `conductor_adapter.rs`
drives each watcher the Conductor lists through these mappers, and fails for a
watcher that no Graph run can feed.

The Conductor has no watcher of a run's spend, time, context window, disk or
worktrees, of review cycles, spec drift or retrieval precision, or of an agent
repeating the same tool call. A plan's spend is held to its budget before each model
call, disk admission serialises attempts under disk pressure, and the stall watchdog
cancels an attempt that falls silent. The `[conductor.watchers.*]` sections of
those watchers were removed: an old roko.toml that sets one loads with a warning.

---

## 4. Watcher Independence

Each watcher is independent:

- **No shared state**: Watchers do not read each other's output or keep shared
  counters. They hold only their thresholds.
- **No ordering dependency in what they find**: Each watcher reads the same stream
  and returns the same signals whatever runs before it.
- **One tie-break**: The worst-severity policy takes the highest severity, and of
  equal severities the last output. Because the Conductor lists general watchers
  before specific ones, when `iteration-loop` and `compile-fail-repeat` fire on the
  same verify runs, the restart reason is `compile-fail-repeat`'s error.

This independence is what makes the ensemble testable. Each watcher has its own
`#[cfg(test)] mod tests` with focused test cases.

---

## 5. Around the Watchers

Two parts of the Conductor read the watchers' outputs but are not watchers.

**Pattern detector** (`pattern_detector.rs`). It sorts the watchers into two
families:

- **Quality family**: `compile-fail-repeat`, `test-failure-budget`. The task's checks
  fail, and fail worse.
- **Progress family**: `ghost-turn`, `iteration-loop`. The agent says nothing useful,
  or the task's checks keep failing.

When two watchers of one family fire in the same evaluation, it reports a compound
pattern at critical severity: `quality_degradation` or `progress_stall`. The
Conductor logs it and adds a cognitive signal (`Escalate` to tier 3, or `Explore`
with a doubled budget), and a critical pattern turns a `Continue` decision into a
`Restart`. Watchers of different families firing together make no compound pattern.

**Threshold learner** (`threshold_learner.rs`). After the Conductor restarts an
attempt, the task's next attempt tells it whether the restart helped
(`record_intervention_outcome`), and it moves a per-watcher threshold by an EMA.
Nothing reads those thresholds, and nothing saves the learner: it lives as long as
its Conductor.

---

## 6. Adding a New Watcher

1. Create a file in `watchers/` implementing `React` and `Cell`, with its name as its
   cell id
2. Add it to `watchers/mod.rs`
3. Add it to `default_watchers()` and `configured_watchers()` in `conductor.rs`, in
   the same place in both: general before specific
4. Update the `watcher_count` test, which lists the watcher names in order
5. Give it a Graph producer: map the signal it reads in
   `crates/roko-cli/src/runner/conductor_adapter.rs`, and add its stream to
   `every_conductor_watcher_can_fire_on_a_graph_run`
6. Write focused tests for its detection logic

The cognitive signals, the routing bias and the pattern families match watchers by
name (`derive_cognitive_signals` and `derive_routing_bias` in `conductor.rs`,
`PatternDetector::default`), so a new watcher takes part in them only once it is
named there.

---

## 7. File Reference

| File | What |
|------|------|
| `watchers/mod.rs` | Module declarations, re-exports |
| `watchers/ghost_turn.rs` | Ghost turn detection |
| `watchers/iteration_loop.rs` | Failed verify runs in a row |
| `watchers/test_failure_budget.rs` | Test regression detection |
| `watchers/compile_fail_repeat.rs` | Compile error repetition |
| `conductor.rs` | `default_watchers()`, `configured_watchers()`, the evaluation |
| `pattern_detector.rs` | Watcher families and compound patterns |
| `threshold_learner.rs` | Restart outcomes per watcher |
| `crates/roko-cli/src/runner/conductor_adapter.rs` | The signals a Graph run feeds the watchers |
| `crates/roko-cli/src/graph_task_dispatch/supervision.rs` | Graph supervision: the tick, restarts, advice |
