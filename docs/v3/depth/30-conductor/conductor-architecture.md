# Conductor Architecture -- L3 Harness and Evaluation Flow

> Depth file for [30-CONDUCTOR.md](../../30-CONDUCTOR.md) section 1.
> Source: `crates/roko-conductor/src/conductor.rs`, `crates/roko-conductor/src/lib.rs`

---

## 1. Position in the Five-Layer Architecture

Roko's runtime stacks into five layers. Each layer has a distinct responsibility
boundary:

| Layer | Name | What It Owns | Key Traits |
|-------|------|-------------|------------|
| L0 | Runtime | Processes, I/O, OS-level lifecycle | `Substrate` |
| L1 | Framework | Tool definitions, agent capabilities | (tools API) |
| L2 | Scaffold | Prompt construction, context engineering | `Composer` |
| **L3** | **Harness** | **Output evaluation, meta-cognition** | **`Gate`, `Policy`** |
| L4 | Orchestration | Multi-agent scheduling, DAG execution | `Router`, `Scheduler` |

The Conductor sits at **Layer 3 -- Harness**. It shares this layer with the gate
pipeline (compile, test, clippy, diff, coverage, spec, etc.) but serves a
fundamentally different function:

- **Gates** answer: did the output meet the acceptance criteria?
- **Conductor** answers: is the process itself healthy?

Gates evaluate artifacts. The Conductor evaluates trajectories.

This distinction matters because a plan can pass every individual gate and still be
pathological -- looping through identical implement-gate cycles, burning tokens on
ghost turns, or drifting outside its declared file scope without any single gate
catching it.

---

## 2. Kernel Placement -- Composite Policy

Roko's kernel defines one noun (`Signal`) and twelve verb traits. The Conductor is a
**composite `Policy`** -- a reactive stream evaluator. Every watcher implements the
`React` trait. The Conductor delegates to its inner watchers and aggregates their
outputs through an intervention policy.

```rust
// From crates/roko-conductor/src/conductor.rs
pub struct Conductor {
    watchers: Vec<Box<dyn React>>,
    policy: Box<dyn InterventionPolicy>,
    circuit_breaker: CircuitBreaker,
}
```

The composability means the Conductor can be used anywhere a reactive evaluator is
expected: inside the orchestrator's main loop, as a standalone evaluation pass, or
nested inside a larger policy composition.

---

## 3. What the Conductor Is Not

Understanding the Conductor requires understanding what it deliberately does not do.

**It is not a scheduler.** The Conductor does not decide which task runs next, which
agent gets spawned, or how resources are allocated. That is L4 (Orchestration). The
Conductor evaluates whether the current execution trajectory is healthy and emits
signals when it is not.

**It is not a gate.** Gates produce binary verdicts (pass/fail) on artifacts. The
Conductor produces graduated interventions (continue / restart / fail) on processes.
A gate looks at the code; the Conductor looks at the agent producing the code.

**It is not a timeout manager.** The stall watchdog handles an attempt that stops
making progress. The Conductor's scope is ghost turns, tasks whose checks keep
failing, repeated compile errors and test regressions.

**It does not nudge.** A nudge is "please fix yourself" -- which does not work on
confused agents. The Conductor has exactly three actions: Continue (everything is
fine), Restart (kill and restart with different context), or Fail (mark the plan as
failed). There is no "try harder." This is a deliberate design decision derived from
production experience: agents that are stuck remain stuck after nudges (Hard
Guarantee 6 from the failure prevention catalog).

---

## 4. Core Components

The crate holds these subsystems, each in its own module. The Conductor uses the
watchers, the circuit breaker and the intervention policy (4.1 to 4.3), with the
pattern detector and the threshold learner (`watcher-ensemble-12.md`, section 5).
Nothing outside the crate calls the diagnosis engine, stuck detection, health
monitor or state machine (4.4 to 4.7), and the Conductor does not either.

### 4.1 Watcher Ensemble (`watchers/`)

The watchers `ghost-turn`, `iteration-loop`, `test-failure-budget` and
`compile-fail-repeat`, each implementing `React`. Each watcher monitors a specific
failure mode by examining the signal stream. See `watcher-ensemble-12.md` for the
full catalog.

### 4.2 Circuit Breaker (`circuit_breaker.rs`)

Per-plan failure budget tracking. Uses `DashMap` for thread-safe concurrent access.
A plan that accumulates `MAX_PLAN_FAILURES` (default 2) failures is permanently
tripped -- no further retries. A Graph run's Conductor makes no `Fail` of its own,
so its breaker records nothing. See `circuit-breaker.md`.

### 4.3 Intervention Policy (`interventions.rs`)

Maps watcher outputs to conductor decisions through a severity system:

```
Info     -> ConductorDecision::Continue
Warning  -> ConductorDecision::Restart
Critical -> ConductorDecision::Fail
```

The default policy is `WorstSeverityPolicy`: the highest severity among all watcher
outputs determines the decision. See `graduated-interventions.md`.

### 4.4 Diagnosis Engine (`diagnosis.rs`)

Thirty-four built-in error patterns covering twenty error categories. Given raw error
output, the diagnosis engine classifies the error, assigns a confidence score, and
suggests an intervention. See `diagnosis-engine.md`.

### 4.5 Stuck Detection (`stuck_detection.rs`)

Six heuristics for detecting stuck agents: OutputLoop, NoProgress, GateLoop,
CompileLoop, EmptyOutput, ExcessiveRetries. The `MetaCognitionHook` wraps them for
periodic self-assessment at Theta frequency. See `stuck-detection.md`.

### 4.6 Health Monitor (`health.rs`)

Four system-level health checks producing a `HealthStatus` (Healthy / Degraded /
Critical): terminal liveness, agent status, spec drift, coverage trend. See
`health-monitors.md`.

### 4.7 State Machine (`state_machine.rs`)

Phase timeout configuration by plan complexity. `PhaseTransition` records capture
the plan ID, source phase, target phase, timestamp, and reason -- providing a
complete audit trail of every plan's progression through the pipeline. See
`adaptive-timeouts-state-machine.md`.

---

## 5. Evaluation Flow

When the Graph plan host calls `conductor.evaluate_full()`
(`crates/roko-cli/src/graph_task_dispatch/supervision.rs`), the following sequence
executes:

```
1. Circuit breaker check
   +-- Plan ID from the latest PlanPhase signal's plan_id tag
   +-- If that plan is tripped -> return Fail ("circuit-breaker") + Shutdown

2. Run every watcher against the signal stream
   +-- Each watcher returns Vec<Signal> (empty = healthy)
   +-- Each intervention signal becomes a WatcherOutput (its severity tag)

3. Derive cognitive signals
   +-- Escalate or Explore, by which watchers fired
   +-- Pattern detector: two watchers of one family -> compound pattern

4. Apply intervention policy
   +-- WorstSeverityPolicy: max(all severities) -> decision
   +-- Info -> Continue, Warning -> Restart, Critical -> Fail
   +-- A critical compound pattern turns Continue into Restart

5. If the decision is Fail: record the failure in the circuit breaker

6. Return ConductorEvaluation (decision + cognitive signals)
```

The watchers are pure: they read the stream and hold only their thresholds. The
Conductor holds the state: the circuit breaker's failure counts (a thread-safe
`DashMap`), the pattern detector's fire counts and the threshold learner.

### 5.1 Evaluation Cost

An evaluation scans the signals in memory and reads and writes no file. The plan
host runs one per running attempt every 5 s (`SUPERVISION_INTERVAL`), and a second
over the task's settled verify runs when the first calls for nothing.

---

## 6. Signal Flow

The Conductor reads `Signal` instances from the stream. Its `React::decide` writes
`Signal` instances back; `evaluate_full`, which a Graph run calls, returns a
`ConductorEvaluation` instead.

**Input signals consumed:**

| Kind | What the Conductor Reads |
|------|------------------------|
| `Custom("conductor.ghost_turn")` | An attempt's messages and tool calls, as turns, for ghost turns |
| `GateVerdict` | A task's settled verify runs: `passed` for the iteration loop, `test_count` for the failure budget |
| `CompileDiagnostic` | The first compiler error of a failed verify step, for compile-fail repeats |
| `PlanPhase` | An attempt's start; its `plan_id` tag names the plan for the circuit breaker |

On a Graph run, `crates/roko-cli/src/runner/conductor_adapter.rs` maps the run's
events and verify runs to these signals.

**Output signals emitted:**

| Kind | When |
|------|------|
| `Custom("conductor.intervention")` | Any watcher fires |
| `Custom("conductor.decision")` | `React::decide` makes a decision other than Continue |

Intervention signals carry tags: `watcher` (which watcher fired), `severity`
(info/warning/critical), and watcher-specific metadata (count, plan_id, task_id,
etc.). A Graph run publishes each intervention as a dashboard diagnosis.

---

## 7. Design Decisions

### 7.1 Why Watchers Are Policies, Not Gates

Gates produce binary verdicts. Policies produce signals with graduated severity and
the name of the watcher that fired. The Conductor needs both because not every
anomaly warrants the same response:

- Three empty messages in a row -- warning, and the attempt restarts
- A task's verify runs failing three times in a row -- warning, published as advice
- The same compile error three times -- warning, published as advice naming it

A gate would reduce all of these to "fail," losing the information needed for
appropriate response.

### 7.2 Why Several Watchers Instead of One Smart Monitor

Each watcher is a focused detector for one failure mode. This decomposition
provides:

1. **Testability** -- each watcher has isolated unit tests
2. **Configurability** -- thresholds are per-watcher
3. **Composability** -- add or remove watchers without touching others
4. **Diagnosability** -- the intervention signal says which watcher fired

A monolithic monitor would conflate detection with diagnosis. By keeping watchers
separate, the system can tell you not just "something is wrong" but "the agent has
produced three identical compile errors" -- a much more actionable signal.

### 7.3 Why the Circuit Breaker is Per-Plan

Plans are the unit of retry. A failing plan should not poison other plans. The
circuit breaker tracks failures per plan ID, so plan A hitting its failure budget
does not affect plan B. The `DashMap` provides thread-safe concurrent access because
the orchestrator may evaluate multiple plans in parallel.

---

## 8. References

- Conant & Ashby (1970) -- "Every good regulator of a system must be a model of
  that system." The Conductor models the pipeline's health.
- Beer (1972) -- Viable System Model, System 3 (internal oversight) + System 3*
  (audit). The Conductor fills both roles.
- Boyd (1987) -- OODA loop (Observe-Orient-Decide-Act). Each conductor evaluation
  cycle is one OODA iteration.

---

## 9. File Reference

| File | What |
|------|------|
| `crates/roko-conductor/src/lib.rs` | Module structure, re-exports |
| `crates/roko-conductor/src/conductor.rs` | Conductor struct, evaluate(), React impl |
| `crates/roko-conductor/src/circuit_breaker.rs` | Per-plan failure tracking |
| `crates/roko-conductor/src/interventions.rs` | Severity, WatcherOutput, InterventionPolicy |
| `crates/roko-conductor/src/diagnosis.rs` | 34 error patterns, 20 categories |
| `crates/roko-conductor/src/health.rs` | SystemSnapshot, 4 health checks |
| `crates/roko-conductor/src/state_machine.rs` | Phase timeouts, PhaseTransition records |
| `crates/roko-conductor/src/stuck_detection.rs` | 6 stuck heuristics, MetaCognitionHook |
| `crates/roko-conductor/src/watchers/` | The watcher modules |
| `crates/roko-conductor/src/pattern_detector.rs` | Watcher families, compound patterns |
| `crates/roko-conductor/src/threshold_learner.rs` | Restart outcomes per watcher |
