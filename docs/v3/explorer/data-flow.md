---
title: Data Flow Animator
description: Step-by-step animated walkthroughs of five core Roko workflows showing how data moves through the system.
outline: [2, 3]
---

<script setup>
import DataFlowAnimator from '../.vitepress/components/DataFlowAnimator.vue'
</script>

# Data Flow Animator

## Interactive Pipeline

The interactive visualization below shows the high-level 8-stage signal
pipeline: Query, Score, Route, Compose, Act, Verify, Write, React. Use the
Play/Pause controls to animate the flow, or step through one stage at a time.
Click any stage for its description.

<ClientOnly>
  <DataFlowAnimator />
</ClientOnly>

The interactive pipeline above shows the high-level flow. See the detailed
sequence diagrams below for specifics on each workflow scenario.

---

Five animated walkthroughs of the core data flows in Roko. Each scenario
traces data through the system step by step, annotated with the crate
responsible for each stage.

::: tip How to read these diagrams
Each sequence diagram shows participants (components) across the top and
messages flowing between them in time order (top to bottom). Notes explain
what happens at each step. The `alt` blocks show conditional branches
(e.g., gate pass vs. gate fail).
:::

## Scenarios

[[toc]]

---

## 1. Plan Execution {#plan-execution}

The complete lifecycle from a request (a prompt or a written spec) to validated,
committed code. This is the self-hosting loop that Roko uses to develop itself.

### Phase 1: Request to Plan

```mermaid
sequenceDiagram
    actor User
    participant CLI as roko-cli
    participant FS as roko-fs
    participant Agent as roko-agent
    participant Neuro as roko-neuro

    User->>CLI: roko plan generate "Add rate limiting"
    CLI->>Neuro: Query relevant knowledge
    Neuro-->>CLI: Past insights, anti-patterns
    CLI->>Agent: Generate tasks.toml from the prompt + knowledge
    Agent->>FS: Read codebase context
    Agent-->>CLI: Implementation plan (task DAG)
    CLI->>FS: Write plan to plans/add-rate-limiting/

    opt Research-backed improvements
        User->>CLI: roko research enhance-plan add-rate-limiting
        CLI->>Agent: Dispatch research agent
        Agent->>FS: Update the plan files in place
    end

    User->>FS: Review or edit plans/add-rate-limiting/tasks.toml
    User->>CLI: roko run plans/add-rate-limiting
```

`roko run --plan "Add rate limiting"` covers this phase in one command: it writes the
plan, shows it, and asks before running it.

### Phase 2: Execution and Verification

```mermaid
sequenceDiagram
    participant CLI as PlanRunner<br/>(roko-cli)
    participant Graph as GraphEngine<br/>(roko-graph)
    participant Router as CascadeRouter<br/>(roko-learn)
    participant Compose as SystemPromptBuilder<br/>(roko-compose)
    participant Agent as AgentDispatcher<br/>(roko-agent)
    participant Gate as Verify steps<br/>(roko-gate)
    participant Store as FileSubstrate<br/>(roko-fs)
    participant Learn as Feedback<br/>(roko-learn)

    CLI->>Graph: Load plan DAG, build execution graph
    Note right of Graph: Topological sort into<br/>parallel waves

    loop For each task in wave order
        Graph->>Router: Select model for task
        Router-->>Graph: model + provider

        Graph->>Compose: Build 9-layer system prompt
        Compose-->>Graph: Assembled prompt

        Graph->>Agent: Dispatch to LLM provider
        Note right of Agent: Tool loop: read, write,<br/>run commands

        Agent-->>Graph: Code changes + output

        Graph->>Gate: Run the task's checks
        Note right of Gate: Its verify steps, then the<br/>workspace's [[gates.rungs]]

        alt Checks passed
            Gate-->>Graph: PASS
            Graph->>Store: Checkpoint state
            Graph->>Learn: Record episode, update router
        else A check failed
            Gate-->>Graph: FAIL + the failing output
            Note right of Graph: Retry the task: the next try's<br/>prompt carries the failure, and<br/>the model ladder may climb a rung
        end
    end

    Graph-->>CLI: Plan complete
    CLI->>Store: Final state checkpoint
```

---

## 2. Agent Dispatch {#agent-dispatch}

A single agent task dispatch, showing the internal pipeline from model
selection through the tool loop to output.

```mermaid
sequenceDiagram
    participant Runner as PlanRunner
    participant Router as CascadeRouter<br/>(roko-learn)
    participant Health as HealthRegistry<br/>(roko-learn)
    participant Compose as SystemPromptBuilder<br/>(roko-compose)
    participant Neuro as KnowledgeStore<br/>(roko-neuro)
    participant Daimon as DaimonState<br/>(roko-daimon)
    participant Playbook as PlaybookStore<br/>(roko-learn)
    participant Dispatch as AgentDispatcher<br/>(roko-agent)
    participant Safety as SafetyLayer<br/>(roko-agent)

    Runner->>Health: Filter unhealthy providers
    Health-->>Runner: Healthy provider set

    Runner->>Router: Select model (Static/Confidence/UCB)
    Note right of Router: Maturity stages:<br/>0-49 obs: Static<br/>50-199: Confidence<br/>200+: UCB bandit
    Router-->>Runner: Selected model + provider

    Runner->>Daimon: Read affect state
    Note right of Daimon: 3 timescales:<br/>fast emotion, medium mood,<br/>slow temperament
    Daimon-->>Runner: DispatchModulation<br/>(temperature, turn budget, exploration)

    Runner->>Neuro: Query relevant knowledge
    Neuro-->>Runner: Matching entries (fact, insight, heuristic)

    Runner->>Playbook: Query matching playbooks
    Playbook-->>Runner: Top when/then patterns

    Runner->>Compose: Build 9-layer prompt
    Note right of Compose: L1 Role / L2 Conventions<br/>L3 Domain / L4 Task<br/>L5 Feedback / L6 Anti-patterns<br/>L7 Playbooks / L8 Knowledge<br/>L9 Affect context
    Compose-->>Runner: Assembled system prompt

    Runner->>Safety: Check tool policy for role
    Safety-->>Runner: Allowed tool set

    Runner->>Dispatch: Send prompt + tools to provider
    Note right of Dispatch: Tool loop with safety<br/>enforcement on each call

    loop Tool calls
        Dispatch->>Safety: Validate tool request
        Safety-->>Dispatch: Allow or deny
        Dispatch->>Dispatch: Execute tool
    end

    Dispatch-->>Runner: Agent output + code changes
```

---

## 3. Gate Validation {#gate-validation}

How a try of a plan task is checked, and what a failed check does. Every try
runs the task's authored `verify` steps and then the workspace's
`[[gates.rungs]]`, one at a time, stopping at the first failure. A failed
check never replans: the Graph engine retries the task, and the next try's
prompt carries what failed. The 7-rung ladder (`ProductionGateService`) runs
only under `roko plan run --rich-topology` and for audit re-runs; see
[Gates and Verification](../07-GATES.md).

```mermaid
sequenceDiagram
    participant Graph as TaskExecutorCell<br/>(roko-graph)
    participant Dispatch as GraphTaskDispatcher<br/>(roko-cli)
    participant Agent as Agent<br/>(roko-agent)
    participant Steps as Verify steps<br/>(ShellGate, roko-gate)
    participant Book as Retry feedback<br/>(retry-feedback.json)
    participant Thresh as Gate thresholds<br/>(gate-thresholds.json)

    Graph->>Dispatch: One try of the task
    Dispatch->>Book: What did the last try leave?
    Book-->>Dispatch: Its failing steps' output and a diagnosis
    Dispatch->>Agent: Prompt with that feedback, on the model ladder's rung
    Agent-->>Dispatch: Changes in the task's checkout
    Note right of Dispatch: Pre-verify screen: runaway output<br/>or tampered checks fail the try<br/>before any step runs

    loop The task's verify steps, then the workspace's [[gates.rungs]]
        Dispatch->>Steps: Run the next step
        Steps-->>Dispatch: Pass or fail, and its output
    end
    Note right of Steps: The first failure stops the loop.<br/>A failed step may get one auto-fix<br/>(cargo fix and the like) and a re-run.<br/>Pack rungs of other kinds (schema,<br/>judge, citations) run once these pass

    Dispatch->>Thresh: Each rung's pass or fail
    Note right of Thresh: A pass-rate EMA per rung. It sets<br/>the retry budget of a task that<br/>authors no max_retries, and never<br/>decides a verdict

    alt Every step passed
        Dispatch->>Book: Clear the task's feedback
        Dispatch-->>Graph: Passed: the try is accepted onto the plan branch
    else A step failed
        Dispatch->>Book: The failing steps' output and a cheap model's diagnosis
        Dispatch-->>Graph: Verify error
        Note over Graph: Retries up to the task's max_retries.<br/>After two agent-blamed failures<br/>on a rung, the model ladder<br/>climbs one rung
        Graph->>Dispatch: The next try
    end
```

When its retries run out the task fails, and nothing replans it: the dashboard
suggests splitting or replanning a task that failed on the ladder's top rung,
and `roko diagnose <plan-id>` shows each try and what its check printed.

---

## 4. Knowledge Query {#knowledge-query}

How knowledge is retrieved, scored, and used during prompt composition.
Shows the HDC similarity lookup, tier filtering, and the path from
knowledge entry to prompt layer.

```mermaid
sequenceDiagram
    participant Compose as SystemPromptBuilder<br/>(roko-compose)
    participant Neuro as KnowledgeStore<br/>(roko-neuro)
    participant HDC as HDC Engine<br/>(roko-primitives)
    participant Decay as Decay Engine<br/>(roko-core)
    participant Daimon as DaimonState<br/>(roko-daimon)

    Compose->>Neuro: query("rate limiting", context)
    Note right of Neuro: Search by text match<br/>and HDC similarity

    Neuro->>HDC: Encode query as HDC vector
    HDC-->>Neuro: 10,240-bit query fingerprint

    Neuro->>HDC: Cosine similarity against stored entries
    HDC-->>Neuro: Ranked candidates by similarity

    Neuro->>Decay: Filter by decay curve
    Note right of Decay: 4 variants:<br/>None, HalfLife, TTL, Ebbinghaus
    Decay-->>Neuro: Active (non-expired) entries

    Neuro->>Neuro: Filter by validation tier
    Note right of Neuro: Transient < Working < Reference<br/>Higher tiers get higher weight

    Neuro->>Daimon: Check mood-congruent retrieval
    Note right of Daimon: 85% standard retrieval<br/>15% contrarian retrieval<br/>(mood-incongruent)
    Daimon-->>Neuro: Retrieval bias adjustment

    Neuro-->>Compose: Ranked knowledge entries
    Note right of Compose: Entries become Layer 8<br/>of the 9-layer prompt

    Compose->>Compose: Token-budget the knowledge
    Note right of Compose: Truncate to fit within<br/>available token budget.<br/>High-tier entries prioritized.
```

### Knowledge Tier Progression

After a successful gate-backed execution, knowledge entries can be promoted:

```mermaid
stateDiagram-v2
    [*] --> Transient: New entry created
    Transient --> Working: Confirmed by gate success<br/>(context evidence)
    Working --> Reference: Consistent confirmation<br/>across multiple episodes
    Reference --> Working: Contradicted by new evidence
    Working --> Transient: Failed to reconfirm<br/>(decay timeout)
    Transient --> [*]: Expired (decay curve)
```

---

## 5. Dream Consolidation {#dream-consolidation}

The offline learning cycle that extracts patterns from completed episodes
and promotes them into durable knowledge and playbooks.

```mermaid
sequenceDiagram
    participant Daemon as Dream Daemon<br/>(roko-dreams)
    participant Episodes as EpisodeLogger<br/>(roko-learn)
    participant HDC as HDC Engine<br/>(roko-primitives)
    participant Neuro as KnowledgeStore<br/>(roko-neuro)
    participant Playbook as PlaybookStore<br/>(roko-learn)
    participant Bus as EventBus<br/>(roko-runtime)

    Note over Daemon: Triggered by:<br/>adaptive idle, cron,<br/>or episode count

    Daemon->>Episodes: Batch recent completed episodes
    Episodes-->>Daemon: Episode batch

    rect rgb(45, 40, 55)
        Note right of Daemon: Phase 1: Hypnagogia
        Daemon->>HDC: Compute HDC fingerprint per episode
        HDC-->>Daemon: Fingerprint vectors

        Daemon->>Daemon: Cluster episodes by HDC similarity
        Note right of Daemon: Group similar task shapes<br/>(e.g., "add API endpoint",<br/>"fix test failure")
    end

    rect rgb(40, 45, 55)
        Note right of Daemon: Phase 2: NREM Replay
        Daemon->>Daemon: Replay success patterns
        Note right of Daemon: Extract: what model worked,<br/>which tools were used,<br/>what prompt patterns succeeded

        Daemon->>Neuro: Distill knowledge entries
        Note right of Neuro: 6 types: fact, insight,<br/>heuristic, procedure,<br/>constraint, anti-knowledge
        Neuro-->>Daemon: Stored entries with tiers
    end

    rect rgb(45, 45, 50)
        Note right of Daemon: Phase 3: REM Imagination
        Daemon->>Daemon: Generate counterfactual scenarios
        Note right of Daemon: "What if we had used<br/>a different model?"<br/>"What if the test gate<br/>had been stricter?"

        Daemon->>Playbook: Promote reliable patterns
        Note right of Playbook: when/then rules:<br/>"When task matches X,<br/>then use strategy Y"
        Playbook-->>Daemon: Stored playbooks
    end

    Daemon->>Bus: Publish DreamConsolidated event
    Bus-->>Daemon: Event delivered to watchers

    Daemon->>Daemon: Write dream journal
    Note right of Daemon: .roko/dreams/journal/<br/>timestamped entries
```

### How Consolidated Knowledge Feeds Back

The playbooks and knowledge entries produced by dream consolidation are
injected into future agent dispatches, completing the learning loop:

```mermaid
graph LR
    EXEC["Agent Execution<br/><i>roko-agent</i>"]
    GATE["Gate Verification<br/><i>roko-gate</i>"]
    EPISODE["Episode Recording<br/><i>roko-learn</i>"]
    DREAM["Dream Consolidation<br/><i>roko-dreams</i>"]
    KNOWLEDGE["Knowledge Store<br/><i>roko-neuro</i>"]
    PLAYBOOK["Playbook Store<br/><i>roko-learn</i>"]
    COMPOSE["Prompt Composition<br/><i>roko-compose</i>"]

    EXEC --> GATE
    GATE --> EPISODE
    EPISODE --> DREAM
    DREAM --> KNOWLEDGE
    DREAM --> PLAYBOOK
    KNOWLEDGE --> COMPOSE
    PLAYBOOK --> COMPOSE
    COMPOSE --> EXEC

    style EXEC fill:#fff3e0,stroke:#e65100
    style GATE fill:#fce4ec,stroke:#b71c1c
    style EPISODE fill:#f3e5f5,stroke:#6a1b9a
    style DREAM fill:#f3e5f5,stroke:#6a1b9a
    style KNOWLEDGE fill:#f3e5f5,stroke:#6a1b9a
    style PLAYBOOK fill:#f3e5f5,stroke:#6a1b9a
    style COMPOSE fill:#fff3e0,stroke:#e65100
```

---

## CLI Commands for Each Flow

| Flow | Commands |
|------|----------|
| Plan Execution | `roko plan generate`, `roko research enhance-plan`, `roko run plans/<slug>` (or `roko plan run`), `roko run --plan` |
| Agent Dispatch | `roko run "<prompt>"` |
| Gate Validation | Automatic in every plan run; `roko diagnose <plan-id>` shows a failed task's tries, `roko learn gates` the thresholds |
| Knowledge Query | `roko knowledge query "<topic>"`, `roko knowledge stats` |
| Dream Consolidation | `roko knowledge dream run`, `roko knowledge dream report` |

---

## Related

- [Architecture Explorer](./architecture.md) -- interactive component diagram
- [Crate Map](./crate-map.md) -- dependency graph for all crates
- [Architecture Guide: Data Flow](/35-ARCHITECTURE#6-data-flow-from-idea-to-completed-code) -- narrative walkthrough
