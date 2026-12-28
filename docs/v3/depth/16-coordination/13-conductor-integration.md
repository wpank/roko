# Depth: Conductor Integration

> Parent: [16-COORDINATION](../../16-COORDINATION.md) -- Section 13
>
> Source: `crates/roko-conductor/src/lib.rs`,
> `crates/roko-cli/src/graph_task_dispatch/supervision.rs`,
> `crates/roko-cli/src/runner/conductor_adapter.rs`

---

## Overview

The Conductor is the meta-cognitive controller that monitors the orchestration
pipeline and detects anomalies. While the Graph engine drives plans through
cells and the PlanRunner dispatches actions, the Conductor watches the
system's behavior over time and intervenes when things go wrong.

The Conductor operates at a different timescale than the executor. The
executor is reactive (process this event, emit this action). The Conductor is
reflective (every 5 seconds: are this attempt's signals healthy?).

---

## Architecture

```
                 +-----------------+
                 |    Conductor    |
                 |                 |
  Vec<Signal> -->| Watchers        |--> ConductorDecision
                 | Policy          |    + cognitive signals
                 | Circuit breaker |
                 | Pattern detector|
                 +-----------------+
```

The Conductor contains:

- **Watchers**: Pattern detectors scanning an attempt's signals for anomalies
- **Intervention policy**: `WorstSeverityPolicy`, which turns the worst
  finding into one decision
- **Circuit breaker**: A per-plan failure budget, checked before the watchers
  run
- **Pattern detector**: Groups watchers that fire together into compound
  patterns

---

## Watchers

Each watcher checks for a specific anomaly pattern:

| # | Watcher | Detects | Reads |
|---|---------|---------|-------|
| 1 | `ghost-turn` | Three turns in a row with no meaningful output | `Custom("conductor.ghost_turn")` |
| 2 | `iteration-loop` | A task's verify runs failing three times in a row | `GateVerdict` |
| 3 | `test-failure-budget` | Test failures rising above the first count seen | `GateVerdict` |
| 4 | `compile-fail-repeat` | The same compile error three times | `CompileDiagnostic` |

Each fires at warning, which the policy turns into `Restart`. The Conductor
has no watcher for agent silence (the stall watchdog covers it), spend, context
window, review loops, disk or worktrees: no Graph run brings those signals to
an evaluation. See [30-CONDUCTOR](../../30-CONDUCTOR.md), section 2.

### Signal-Based Operation

Watchers consume Signal values from a ring that the Graph task dispatcher
fills (`ConductorRing`, `crates/roko-cli/src/runner/conductor_adapter.rs`):
each running attempt's start, and the messages and tool calls of its live
output, tagged with the attempt. A task's settled verify runs become a
`GateVerdict` and, for a compiler error, a `CompileDiagnostic`, kept apart as
the task's evidence. On each tick the plan host evaluates every running
attempt's own signals:

```rust
match self.conductor.evaluate_full(&stream, &ctx).decision { /* ... */ }
```

Interventions are not written to the signal log. Each one is logged and
published as a dashboard diagnosis.

---

## Supervision Ticker

`GraphTaskDispatcher::spawn_conductor_ticker` runs the supervision as a
background Tokio task, which stops when its handle drops:

```rust
pub struct GraphConductor {
    conductor: Arc<Conductor>,
    ring: ConductorRing,
    running: Arc<Mutex<HashMap<String, RunningAttempt>>>,
    restarts: Arc<Mutex<HashMap<String, PendingRestart>>>,
    settled: Arc<Mutex<HashMap<String, Vec<Signal>>>>,
}
```

### Operation Cycle

Every `SUPERVISION_INTERVAL` (5 seconds), `GraphConductor::tick`:

1. Snapshots the ring
2. For each running attempt, evaluates the Conductor over that attempt's own
   signals
3. On `Restart`, cancels the attempt, which fails and retries under its
   task's `max_retries`
4. On `Fail`, stops the run with an error that names the watcher
5. On `Continue`, evaluates again after the task's settled verify runs and
   publishes what that calls for as an advisory diagnosis, which cancels
   nothing
6. Drops an acted-on attempt's signals from the ring, so the same evidence
   never acts twice

`[conductor] supervise = false` turns supervision off, as does setting both
`silence_timeout_secs` and `task_stall_secs` to 0.

---

## Spend and Context

The Conductor watches neither spend nor context.

### Budget Tracking

A plan's spend is held to its budget at the Graph dispatch boundary
(`crates/roko-cli/src/graph_task_dispatch/budget.rs`): each attempt holds part
of the plan budget, and its agent's tool loop asks that hold before each model
call. No spend reaches the Conductor.

### Context Window Pressure

No Graph run brings an attempt's token usage to an evaluation, so the
Conductor has no context-window watcher.

---

## Yerkes-Dodson Dynamics

The design models Yerkes-Dodson pressure dynamics [Yerkes, R.M. & Dodson, J.D.
"The Relation of Strength of Stimulus to Rapidity of Habit-Formation." *J.
Comparative Neurology and Psychology*, 18(5):459-482, 1908] as a Gaussian curve;
no code implements it (`roko-conductor`'s unused curve was deleted, ORPH-06):

> Moderate pressure maximizes multi-agent cooperation; extreme pressure
> collapses it.

The Daimon's arousal dimension maps to this pressure model as a design. The
Conductor reads no arousal and takes none of these actions:

| Arousal Level | Behavior | Conductor Action |
|---------------|----------|------------------|
| Low (< 0.3) | Under-stimulated, over-exploring | Increase urgency signals |
| Moderate (0.3-0.7) | Optimal zone | No intervention |
| High (> 0.7) | Over-stressed, error-prone | Reduce load, pause low-priority plans |

On a plan run the Conductor adjusts no pressure: it restarts an attempt after
ghost turns and advises on failing verify runs. The levers in the design are:

1. **Pausing plans**: If too many plans are active and agents are struggling,
   pause lower-priority plans to reduce load
2. **Model escalation**: If an agent repeatedly fails, escalate to a more
   capable model
3. **Task decomposition**: If a task is too complex, suggest splitting
4. **Budget reallocation**: If one plan consumes too much budget, constrain
   it and redistribute

---

## Diagnosis Engine

The DiagnosisEngine (`crates/roko-conductor/src/diagnosis.rs`) classifies raw
error text into a typed diagnosis with a suggested intervention. Nothing
outside `roko-conductor` calls it, and the Conductor's evaluation does not
either.

What correlates watcher findings is the pattern detector
(`crates/roko-conductor/src/pattern_detector.rs`). When two watchers of one
family fire in the same evaluation, it reports a compound pattern at critical
severity:

```
Watcher: compile-fail-repeat (3 consecutive identical compile failures)
Watcher: test-failure-budget (test failures increased for plan-1: 1 -> 3)
Pattern: quality_degradation
Signal:  Escalate { to_tier: 3 }
```

The pattern detector applies these rules:

| Pattern | Watchers | Cognitive signal |
|---------|----------|------------------|
| `quality_degradation` | `compile-fail-repeat` + `test-failure-budget` | `Escalate` to tier 3 |
| `progress_stall` | `ghost-turn` + `iteration-loop` | `Explore`, budget x2.0 |

The Conductor logs each pattern, and a critical pattern turns a `Continue`
decision into a `Restart`. A Graph run acts on the decision alone; it reads
none of the cognitive signals.

---

## Conductor Decisions

The conductor produces `ConductorDecision` values
(`crates/roko-core/src/conductor.rs`):

| Decision | Effect on a Graph run |
|----------|--------|
| `Continue` | No intervention; the task's verify runs may give advice |
| `Restart { watcher, reason }` | The attempt is cancelled and retried under its task's `max_retries` |
| `Fail { watcher, reason }` | The run stops; its error names the watcher |
| `Nudge`, `ForceAdvance` | Not carried out; logged |

The plan host processes these decisions in `GraphConductor::tick`
(`crates/roko-cli/src/graph_task_dispatch/supervision.rs`):

```rust
match self.conductor.evaluate_full(&stream, &ctx).decision {
    ConductorDecision::Continue => { /* advice from the task's verify runs */ }
    ConductorDecision::Restart { watcher, reason } => { /* cancel the attempt */ }
    ConductorDecision::Fail { watcher, reason } => { /* return a ConductorStop */ }
    decision => { /* logged, not carried out */ }
}
```

---

## Conductor and Coordination

The Conductor connects to the broader coordination system at few points.

### Pheromone Interaction

Conductor interventions reach no pheromone field: a Graph run publishes them
as dashboard diagnoses.

### c-factor Integration

The Conductor's watcher outputs feed no c-factor computation, and the
c-factor is not fed back to the Conductor.

### Morphogenetic Feedback

Conductor decisions reach no morphogenetic specialization.

---

## Circuit Breaker

The circuit breaker follows the Nygard pattern [Nygard, M.T. *Release It!*
Pragmatic Bookshelf, 2007] in a simplified two-state form, per plan:

```
States: Closed --> Tripped
                 (failure count >= max_failures)
```

| State | Behavior |
|-------|----------|
| Closed | Normal operation; each `Fail` decision is counted |
| Tripped | Every evaluation for the plan returns `Fail` |

Configuration:

```rust
pub const MAX_PLAN_FAILURES: u32 = 2;

impl CircuitBreaker {
    /// Default: MAX_PLAN_FAILURES.
    pub fn new(max_failures: u32) -> Self;
}
```

It has no cooldown and no half-open probe. A predictive mode
(`with_predictive`) can also trip it on a Holt forecast of the plan's error
rate; the Conductor a Graph run builds does not turn it on. On a Graph run none
of the watchers fires at critical, so the Conductor makes no `Fail` of its own
and the breaker records nothing.

---

## Viable System Model Connection

The Conductor maps to Beer's Viable System Model [Beer, S. *Brain of the
Firm*. Allen Lane, 1972]:

| VSM System | Roko Component |
|-----------|----------------|
| System 1 (Operations) | Graph engine, agent dispatch |
| System 2 (Coordination) | Pheromone field, morphogenetic specialization |
| System 3 (Control) | **Conductor** -- operational monitoring and intervention |
| System 3* (Audit) | Conductor watchers -- sporadic inspection |
| System 4 (Intelligence) | Learning runtime, research agent |
| System 5 (Policy) | Operator configuration, safety layer |

The Conductor is System 3/3*: it monitors operations (System 1) and
coordination (System 2), intervenes when homeostasis is threatened, and
conducts sporadic inspections through the watcher pattern.

The Good Regulator theorem [Conant, R.C. & Ashby, W.R. "Every Good Regulator
of a System Must Be a Model of That System." *Int. J. Systems Science*,
1(2):89-97, 1970] requires that the Conductor maintains a model of the
orchestration system -- signal patterns, cost trends, progress rates -- to
regulate it effectively. The watchers collectively form this model.

---

## Implementation Status

| Component | Status | Source |
|-----------|--------|--------|
| Conductor with its watchers | Wired | `roko-conductor/src/conductor.rs` |
| Supervision ticker (every 5 s) | Wired | `roko-cli/src/graph_task_dispatch/supervision.rs` |
| Signal ring and mappers | Wired | `roko-cli/src/runner/conductor_adapter.rs` |
| `Restart` and `Fail` decisions | Wired | `roko-cli/src/graph_task_dispatch/supervision.rs` |
| `Nudge` and `ForceAdvance` decisions | Not carried out (gap-ebd656) | -- |
| Advice from a task's verify runs | Wired; advisory only | `roko-cli/src/graph_task_dispatch/supervision.rs` |
| Circuit breaker | Checked; records no failure on a Graph run | `roko-conductor/src/circuit_breaker.rs` |
| Pattern detector | Wired; its patterns reach tracing only | `roko-conductor/src/pattern_detector.rs` |
| DiagnosisEngine | Not called | `roko-conductor/src/diagnosis.rs` |
| Cost monitoring | Not in the Conductor: the plan budget is held before each model call | `roko-cli/src/graph_task_dispatch/budget.rs` |
| Context pressure detection | None | -- |
| c-factor integration | None | -- |

---

## Cross-References

- `12-collective-intelligence-metrics.md` -- c-factor axes
- `11-exponential-flywheel.md` -- Conductor interventions prevent flywheel
  degradation
- [07-GATES](../../07-GATES.md) -- Gate pipeline that Conductor monitors
- [08-LEARNING](../../08-LEARNING.md) -- Learning runtime
- [11-AFFECT](../../11-AFFECT.md) -- Daimon arousal maps to
  Yerkes-Dodson dynamics

---

## References

- [Beer 1972] *Brain of the Firm: The Managerial Cybernetics of
  Organization*, Allen Lane
- [Conant & Ashby 1970] Every Good Regulator of a System Must Be a Model
  of That System, *Int. J. Systems Science*, 1(2):89-97
- [Nygard 2007] *Release It! Design and Deploy Production-Ready Software*,
  Pragmatic Bookshelf
- [Yerkes & Dodson 1908] The Relation of Strength of Stimulus to Rapidity
  of Habit-Formation, *J. Comparative Neurology and Psychology*, 18(5):459-482
