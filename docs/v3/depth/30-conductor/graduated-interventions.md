# Graduated Interventions -- ConductorDecision and Severity

> Depth file for [30-CONDUCTOR.md](../../30-CONDUCTOR.md) section 4.
> Source: `crates/roko-conductor/src/interventions.rs`,
>         `crates/roko-core/src/agent.rs`

---

## 1. The ConductorDecision Enum

Every evaluation cycle produces exactly one decision:

```rust
pub enum ConductorDecision {
    Continue,
    Restart { reason: String },
    Fail { reason: String },
}
```

**Continue**: All watchers report healthy. The plan proceeds without intervention.

**Restart**: At least one watcher reported Warning severity. On a Graph run the
current attempt's provider call is dropped and the task retries as a fresh attempt
under its `max_retries`. It is not the same agent continuing from a confused state
-- it is a new attempt. A restart drawn from the task's verify runs is advice
instead (section 6).

**Fail**: At least one watcher reported Critical severity, or the circuit breaker is
tripped. On a Graph run the run stops, and its error names the watcher.

---

## 2. Why No Nudge

Production experience (Issue #9, agent ghost turns; Issue #6, conductor nudges
without effect) demonstrated that nudging does not work:

```
Agent is stuck -> Conductor sends nudge message ->
Agent reads nudge -> Agent attempts same approach ->
Agent is still stuck -> Conductor sends another nudge -> ...
```

The problem: a confused agent remains confused after receiving a nudge. The nudge
says "you seem stuck, try a different approach" -- but the agent's confusion is
WITHIN its context. Adding a nudge message to an already-confused context does not
reduce confusion. It may even increase it by adding more text the agent needs to
process.

The structural fix: the Conductor does not nudge. It either restarts (kills the
agent, gives a new agent the error analysis) or fails (marks the plan for human
attention). Both actions create a clean break from the confused state.

This is Hard Guarantee 6 from the failure prevention catalog: "The Conductor
DECIDES, Never Nudges."

---

## 3. The Severity System

### 3.1 Three Levels

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Info = 0,
    Warning = 1,
    Critical = 2,
}
```

The `PartialOrd` derivation enables severity comparison: `Critical > Warning >
Info`. The intervention policy uses this ordering to select the maximum severity.

### 3.2 Mapping to Decisions

| Severity | Decision | Orchestrator Action |
|----------|----------|-------------------|
| Info | Continue | No action. Log the observation. |
| Warning | Restart | Kill current agent. Spawn fresh agent with error context. |
| Critical | Fail | Mark plan as failed. Cancel in-flight work. Move to next plan. |

### 3.3 Watcher Severity Defaults

| Watcher | Default Severity | Rationale |
|---------|-----------------|-----------|
| ghost-turn | Warning | Agent may recover; a fresh attempt often helps |
| iteration-loop | Warning | The task's retry budget and the model ladder already bound its retries; the watcher says the task is looping |
| test-failure-budget | Warning | Agent is introducing regressions |
| compile-fail-repeat | Warning | Different context may resolve the error |

Every watcher produces Warning, so no watcher alone fails a run. At Critical,
`iteration-loop` would mask the cause that `test-failure-budget` or
`compile-fail-repeat` names for the same verify runs. On a Graph run only
`ghost-turn`'s restart acts: the other three read the task's settled verify runs,
and what they call for is published as advice.

---

## 4. WatcherOutput

The intermediate representation between watcher signals and conductor decisions:

```rust
pub struct WatcherOutput {
    pub watcher: String,       // which watcher fired
    pub severity: Severity,    // info / warning / critical
    pub description: String,   // human-readable explanation
    pub metric: Option<f64>,   // optional numeric value (ratio, count, etc.)
}
```

The Conductor collects `WatcherOutput`s from all watchers that fired, then passes
the collection to the `InterventionPolicy` for resolution.

---

## 5. The InterventionPolicy Trait

```rust
pub trait InterventionPolicy: Send + Sync {
    fn evaluate(
        &self,
        outputs: &[WatcherOutput],
        ctx: &Context,
    ) -> ConductorDecision;
}
```

### 5.1 WorstSeverityPolicy (Default)

```rust
pub struct WorstSeverityPolicy;

impl InterventionPolicy for WorstSeverityPolicy {
    fn evaluate(&self, outputs: &[WatcherOutput], _ctx: &Context)
        -> ConductorDecision
    {
        // `max_by_key` returns the last of several equal maxima.
        let worst = outputs.iter().max_by_key(|o| o.severity);
        worst.map_or_else(ConductorDecision::cont, WatcherOutput::to_decision)
    }
}
```

`WatcherOutput::to_decision` maps the worst output's severity: Info to `Continue`,
Warning to `Restart` and Critical to `Fail`, each naming that output's watcher and
description.

Conservative: if ANY watcher reports a problem, the Conductor acts on it. One
watcher saying "critical" overrides every watcher that says nothing. Of equal
severities the last output wins, and the Conductor lists its watchers general
before specific, so a specific watcher's reason wins a tie.

### 5.2 BanditPolicy (Learned)

`BanditPolicy` wraps `ConductorBandit` from `roko-learn` and falls back to
`WorstSeverityPolicy` when confidence is low. The bandit is built but not yet wired
into the live `evaluate()` path. See `conductor-learning-federation.md`.

---

## 6. Decision Flow

The decision flow from signal stream to plan host action, for an attempt whose own
signals call for nothing, evaluated after its task's settled verify runs:

```
Signal Stream (the task's verify runs, then the attempt's own signals)
    |
    +-- Watcher 1: ghost-turn          -> [no fire]
    +-- Watcher 2: iteration-loop      -> Warning: "task plan-1/task-1 failed its
    |                                     checks 3 times in a row"
    +-- Watcher 3: test-failure-budget -> [no fire]
    +-- Watcher 4: compile-fail-repeat -> Warning: "3 consecutive identical compile
    |                                     failures: error[E0308]: mismatched types"
    v
WatcherOutputs: [
    { watcher: "iteration-loop", severity: Warning, ... },
    { watcher: "compile-fail-repeat", severity: Warning, ... },
]
    |
    v
WorstSeverityPolicy: max(Warning, Warning) = Warning; the later output wins
    |
    v
ConductorDecision::Restart {
    watcher: "compile-fail-repeat",
    reason: "3 consecutive identical compile failures: error[E0308]: ...",
}
    |
    v
Graph plan host (graph_task_dispatch/supervision.rs):
    The decision came from the task's verify runs, so it is advice:
    1. Log it and publish an advisory diagnosis
    2. Cancel nothing
    3. Drop the task's verify runs from the evidence, so the advice is given once
```

A `Restart` drawn from the attempt's own signals -- three ghost turns -- acts: see
section 7.

---

## 7. Escalation Semantics

On a Graph run (`crates/roko-cli/src/graph_task_dispatch/supervision.rs`):

### 7.1 What Happens on Restart

1. The dispatcher drops the attempt's provider call. Not paused, not given a final
   chance -- dropped.
2. The attempt fails with an error naming the watcher and its reason, and settles
   as a provider failure.
3. The Graph engine retries the task under its `max_retries`: a fresh attempt,
   evaluated on its own signals.
4. When the task's next attempt ends, the threshold learner learns whether the
   restart helped.

### 7.2 What Happens on Fail

1. The circuit breaker records the failure against the plan.
2. The run stops the way SIGTERM stops it.
3. The run's error names the watcher and the reason, and the failure is published
   as a dashboard diagnosis.

`Nudge` and `ForceAdvance` are not carried out on a Graph run; the plan host logs
them.

---

## 8. Cooldown Periods

The Conductor keeps no timed cooldown. Once a Graph run restarts or fails an
attempt, that attempt's signals leave the ring, so the Conductor never fires the
same intervention twice on the same evidence, even on the next tick before the
restart has taken effect. Advice drops the task's verify runs it was drawn from,
so it is given once.

---

## 9. Yerkes-Dodson Connection

Every Conductor threshold is a position on the Yerkes-Dodson inverted-U curve. Too
aggressive and agents collapse. Too lenient and agents waste. The learning system
provides data for tuning these thresholds over time -- moving along the
Yerkes-Dodson curve toward the peak. See `yerkes-dodson-pressure.md`.

---

## 10. File Reference

| File | What |
|------|------|
| `crates/roko-conductor/src/interventions.rs` | Severity, WatcherOutput, InterventionPolicy, WorstSeverityPolicy |
| `crates/roko-conductor/src/conductor.rs` | evaluate() -- decision flow |
| `crates/roko-core/src/agent.rs` | ConductorDecision enum |
