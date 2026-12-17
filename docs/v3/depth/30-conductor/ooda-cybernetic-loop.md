# OODA Cybernetic Loop -- 4 Phases

> Depth file for [30-CONDUCTOR.md](../../30-CONDUCTOR.md) section 8.
> Source: `crates/roko-conductor/src/conductor.rs`,
>         `crates/roko-conductor/src/stuck_detection.rs`

---

## 1. The OODA Framework

Boyd's OODA loop (Observe-Orient-Decide-Act) provides the conceptual framework for
the Conductor's evaluation cycle. Each conductor tick maps directly to one OODA
iteration.

> "The key to victory is operating at a faster tempo than the adversary."
> -- Boyd (1987), *A Discourse on Winning and Losing*

For the Conductor, the adversary is drift -- the gap between what agents are doing
and what they should be doing. The goal is to update the world model faster than
agent behavior can diverge from the plan.

---

## 2. The Four Phases

### 2.1 Observe

The signal stream is the observation input. On a Graph run an attempt's start,
each message and tool call of its live output, and each settled verify run of its
task produce a Signal (`crates/roko-cli/src/runner/conductor_adapter.rs`).

Signals consumed:
- `Custom("conductor.ghost_turn")` -- an attempt's messages and tool calls, as turns
- `GateVerdict` -- a task's settled verify runs: pass/fail and the tests they counted
- `CompileDiagnostic` -- the first compiler error of a failed verify step
- `PlanPhase` -- an attempt's start, which names its plan

The observation phase is pure reading. No state is modified. No decisions are made.

### 2.2 Orient

Orientation is where raw observations become assessments. Each watcher transforms
raw signals into structured evaluations:

- Ghost turn watcher: "3 consecutive turns with no meaningful output and no net
  file changes"
- Iteration loop watcher: "task plan-1/task-1 failed its checks 3 times in a row"
- Test failure budget watcher: "test failures increased for plan-1: 1 -> 3"

The pattern detector then groups what fired into compound patterns. Raw data
becomes typed assessments. The stuck detector and the diagnosis engine take no
part: the Conductor's evaluation does not call them.

The orient phase corresponds to running every watcher against the signal stream
in `evaluate_full()` (`check_all()` does the same through `React::decide`).

### 2.3 Decide

The intervention policy resolves multiple watcher assessments into a single
decision. `WorstSeverityPolicy` selects the maximum severity:

```
Input:  [Warning(iteration-loop), Warning(compile-fail-repeat)]
Output: ConductorDecision::Restart { watcher: "compile-fail-repeat", reason: "..." }
```

The circuit breaker also participates: a tripped plan produces `Fail` regardless of
watcher outputs.

### 2.4 Act

The Conductor does not act directly. It returns a `ConductorDecision` to the Graph
plan host (`crates/roko-cli/src/graph_task_dispatch/supervision.rs`):

| Decision | Plan Host Action |
|----------|-------------------|
| Continue | Do nothing -- proceed; ask the task's verify runs for advice |
| Restart | Drop the attempt's provider call; the task retries under its `max_retries` |
| Fail | Stop the run; its error names the watcher |

A decision drawn from the task's verify runs is advice: published as an advisory
diagnosis, it cancels nothing.

This separation of decision from action is deliberate. The Conductor operates
purely on the signal stream and produces pure decisions. The plan host translates
decisions into effects.

---

## 3. Cybernetic Structure

The Conductor implements a cybernetic feedback loop in the classical sense (Wiener,
1948):

```
+---------------+     Signals      +---------------+
|               | ----------------> |               |
|  Execution    |                   |  Conductor    |
|  (Agents,     |                   |  (Watchers,   |
|   Gates,      |  <-------------- |   Policy,     |
|   Merges)     |   Decision        |   Breaker)    |
|               |                   |               |
+---------------+                   +---------------+
```

**Sensor**: Signal stream (observes execution state)
**Comparator**: Watchers (compare observed state to thresholds)
**Controller**: Intervention policy (decides corrective action)
**Actuator**: Orchestrator (executes the decision)
**Environment**: Agents + codebase + gates (the system being regulated)

### 3.1 Negative Feedback

The Conductor implements negative feedback -- it acts to reduce deviation from the
desired state. When an attempt's messages come back empty three times in a row,
the restart replaces it with a fresh attempt of the task. The verify-run watchers
close no loop on a Graph run: their advice cancels nothing.

### 3.2 Positive Feedback (Absent by Design)

The Conductor does not implement positive feedback -- it does not amplify trends.
Positive feedback lives in the learning system: successful patterns promote to
playbook rules. The Conductor's job is stability, not optimization.

---

## 4. Feedback Loop Frequency

Two frequencies provide layered coverage on a Graph run:

| Frequency | What Runs | Catches |
|-----------|----------|---------|
| Every 5 s (`SUPERVISION_INTERVAL`) | The watchers, over each running attempt | Ghost turns; with the task's verify runs, failing checks |
| Every 1 s | Stall watchdog, per attempt | An attempt that falls silent |

**Periodic evaluation**: The plan host ticks the Conductor on a timer, not after
events: each tick evaluates every running attempt's own signals.

**Stall watchdog**: Runs whether or not the Conductor does. It warns after
`silence_timeout_secs` of silence and cancels the attempt after `task_stall_secs`.

Nothing outside `roko-conductor` calls the health monitor or the
`MetaCognitionHook`, so no plan run has a periodic health check or Theta-frequency
self-assessment.

---

## 5. Closed-Loop Properties

### 5.1 Stability

The feedback loop is stable because:

1. **Bounded responses**: Every decision is one of three options
2. **Spent evidence**: An intervention's signals leave the ring, so the same
   evidence never acts twice
3. **Retry budget**: Each task's `max_retries` bounds its restarts; the circuit
   breaker records no failure on a Graph run
4. **Monotonic progress**: Failed plans do not re-enter automatically

### 5.2 Observability

Every intervention is logged and published as a dashboard diagnosis, advice as an
advisory one. Each evaluation is counted in tracing, and on `/metrics` when `roko
serve` hosts the run. Decisions do not enter the signal log: plan runs do not write
it.

### 5.3 Latency

An evaluation scans an attempt's signals in memory and reads and writes no file.
Agent turns take seconds to minutes.

---

## 6. Nested OODA Loops -- Multi-Timescale Control

A single OODA loop is insufficient for a system operating across multiple
timescales. Agent turns happen in seconds, tasks take minutes, plans run for hours.

### 6.1 Three-Level Nesting

```
+-----------------------------------------------------+
|  Delta Loop (Strategic)                               |
|  Period: per-batch (hours)                            |
|  Orient: cross-plan patterns, model effectiveness     |
|  Decide: cascade router updates, threshold tuning     |
|                                                       |
|  +----------------------------------------------+   |
|  |  Theta Loop (Operational)                     |   |
|  |  Period: per-task (minutes)                    |   |
|  |  Orient: MetaCognitionHook assessment          |   |
|  |  Decide: strategy adjustment, escalation       |   |
|  |                                                |   |
|  |  +----------------------------------------+  |   |
|  |  |  Gamma Loop (Tactical)                  |  |   |
|  |  |  Period: per-turn (seconds)              |  |   |
|  |  |  Orient: the watchers                    |  |   |
|  |  |  Decide: intervention policy             |  |   |
|  |  +----------------------------------------+  |   |
|  +----------------------------------------------+   |
+-----------------------------------------------------+
```

### 6.2 Parameter Cascade

Slower loops set the parameters for faster loops. This is the foundational
principle from hierarchical control theory (Mesarovic et al., 1970):

- **Delta sets Theta**: adaptive gate thresholds, default model tier, cost budgets
- **Theta sets Gamma**: adjusted watcher thresholds, intervention cooldown periods

The cascade flows one direction: slow to fast. If the Gamma loop detects something
requiring a strategic response, it emits a signal. The Delta loop picks it up at
its own pace.

### 6.3 Singular Perturbation

When timescales are well-separated (~15x between adjacent levels), each loop can be
analyzed independently. The Gamma loop treats Theta parameters as constants. This
makes the hierarchical architecture tractable.

---

## 7. Algedonic Signals -- Priority Interrupts

Algedonic signals (Beer, 1972) bypass the normal hierarchy. Four conditions trigger
algedonic escalation:

1. **Runaway cost**: total session cost exceeds 2x budget before 50% of wall time
2. **Safety violation**: modification outside declared workspace scope
3. **Total infrastructure failure**: all agents down simultaneously
4. **Operator interrupt**: Ctrl+C or shutdown command

Each layer gets a bounded window to respond before escalation:

```
Agent detects anomaly -> Conductor has 5s to respond
    | (no response)
Orchestrator has 30s to respond
    | (no response)
Policy layer triggers emergency shutdown
```

---

## 8. Implicit Guidance and Control (IG&C)

Boyd described a shortcut: when the Orient phase recognizes a well-known pattern, it
can bypass full Decide and jump straight to Act. Pre-compiled rules for common
failure patterns:

```rust
pub struct ImplicitRule {
    pub name: &'static str,
    pub matcher: Box<dyn Fn(&[Signal]) -> bool + Send + Sync>,
    pub action: ConductorDecision,
    pub min_confidence: f64,
}
```

IG&C rules should be extracted from the ConductorBandit's converged actions. When a
bandit arm converges to >95% selection rate, that pattern graduates to an IG&C rule.

---

## 9. References

- Boyd, J. (1987). *A Discourse on Winning and Losing*. OODA loop, tempo, IG&C.
- Beer, S. (1972). *Brain of the Firm*. Viable System Model, algedonic signals.
- Wiener, N. (1948). *Cybernetics*. Feedback loops, homeostatic regulation.
- Mesarovic, M., Macko, D., & Takahara, Y. (1970). *Theory of Hierarchical,
  Multilevel Systems*. Parameter cascade.
- Klein, G. (1998). *Sources of Power*. Recognition-Primed Decision model.

---

## 10. File Reference

| File | What |
|------|------|
| `crates/roko-conductor/src/conductor.rs` | The OODA loop implementation (evaluate()) |
| `crates/roko-conductor/src/stuck_detection.rs` | MetaCognitionHook (Theta assessment) |
| `crates/roko-conductor/src/health.rs` | Health monitor (periodic check) |
| `crates/roko-conductor/src/interventions.rs` | Decision resolution (Orient -> Decide) |
