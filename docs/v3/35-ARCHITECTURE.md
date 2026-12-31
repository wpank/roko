# Architecture Guide

> **Implementation status (corrected 2026-12-30):** REFERENCE -- This chapter is the
> architecture guide: how roko is built and why. It keeps no counts and no per-crate status.
> Open work is in the work graph (`work/`, `work/NOW.md` first), each crate's README says what
> the crate holds, and the Graph engine is the only plan executor (#260/#276).

---

## Table of Contents

1. [What is Roko?](#1-what-is-roko)
2. [The Core Idea: Agents That Build Themselves](#2-the-core-idea-agents-that-build-themselves)
3. [The Self-Hosting Loop](#3-the-self-hosting-loop)
4. [System Overview Diagram](#4-system-overview-diagram)
5. [The Signal-Cell-Graph Model](#5-the-signal-cell-graph-model)
6. [Data Flow: From Idea to Completed Code](#6-data-flow-from-idea-to-completed-code)
7. [Crate Map](#7-crate-map)
8. [Entry Points](#8-entry-points)
9. [Key Architectural Decisions](#9-key-architectural-decisions)
10. [Verification Commands](#10-verification-commands)
11. [How to Navigate These Docs](#11-how-to-navigate-these-docs)
12. [References](#12-references)

---

## 1. What is Roko?

Roko is a Rust toolkit for building AI agents that improve their own source code. You
point it at a codebase, describe what you want in plain language, and Roko handles the
rest: it composes a prompt from your project context, dispatches an LLM agent to write
the code, verifies the result with compilation and test gates, records what happened,
and learns from the outcome so the next run is better. The entire pipeline -- from
natural-language intent to validated, committed code -- runs as a single CLI command.

What makes Roko unusual is that this pipeline is also how Roko develops *itself*. The
same plan-execute-verify loop that builds your features is the loop that builds Roko's
own features. This is called **self-hosting**: the system is its own primary user. Every
architectural decision in this document exists because the self-hosting loop needed it.
If you understand why a self-improving agent needs a gate pipeline, a durable knowledge
store, an affect engine, and an adaptive model router, you understand why Roko has the
shape it does.

---

## 2. The Core Idea: Agents That Build Themselves

Most AI coding tools work in a single shot: you write a prompt, the model writes code,
and you decide whether it is good enough. Roko turns this into a **closed loop**.

The key insight is that software development is a cycle, not a line:

1. **Observe** -- understand what needs to be done (read the request, scan the codebase).
2. **Plan** -- break the work into tasks with dependencies.
3. **Execute** -- dispatch an LLM agent to write code for each task.
4. **Verify** -- run the compiler, tests, linter, and other gates on the output.
5. **Learn** -- record what worked, what failed, which model was used, how much it cost.
6. **Iterate** -- feed what failed back into the next attempt and try again.

When the loop runs once, you have an AI coding assistant. When the loop runs
continuously and remembers its outcomes, you have an agent that gets better at software
engineering over time. When that agent is pointed at its own source code, it builds
itself.

This loop is not theoretical. Every step maps to a concrete CLI command and a wired
code path. The next section shows exactly how.

---

## 3. The Self-Hosting Loop

The loop below is how Roko develops itself. Each node is a real CLI command or a step a
person takes. Work starts from a request, a prompt or a written spec, which becomes a
plan; the plan is the unit of work. The arrow marked with a gate failure sends the
gate's findings back into the next attempt, creating a closed loop that converges on
working code.

```mermaid
graph LR
    REQUEST["Request<br/><i>a prompt or<br/>a written spec</i>"]
    PLAN["Plan<br/><code>roko plan generate</code>"]
    RESEARCH["Research<br/><code>roko research enhance-plan</code>"]
    REVIEW["Review<br/><i>edit tasks.toml</i>"]
    EXECUTE["Execute<br/><code>roko run plans/&lt;slug&gt;</code>"]
    GATE{"Gates<br/>pass?"}
    LEARN["Learn<br/><i>episodes, routing,<br/>knowledge, affect</i>"]
    IMPROVE["Improve<br/><i>playbooks, thresholds,<br/>model selection</i>"]

    REQUEST --> PLAN
    PLAN --> RESEARCH
    RESEARCH --> REVIEW
    REVIEW --> EXECUTE
    EXECUTE --> GATE

    GATE -- "Yes" --> LEARN
    GATE -- "No: retry with feedback" --> EXECUTE

    LEARN --> IMPROVE
    IMPROVE --> REQUEST

    style REQUEST fill:#e8f5e9,stroke:#2e7d32
    style PLAN fill:#fff3e0,stroke:#e65100
    style RESEARCH fill:#e3f2fd,stroke:#1565c0
    style REVIEW fill:#e8f5e9,stroke:#2e7d32
    style EXECUTE fill:#fff3e0,stroke:#e65100
    style GATE fill:#fce4ec,stroke:#b71c1c
    style LEARN fill:#f3e5f5,stroke:#6a1b9a
    style IMPROVE fill:#f3e5f5,stroke:#6a1b9a
```

Here is the same workflow expanded as CLI commands. Each command is implemented
and wired to the runtime today.

```
    roko plan generate "..."     Write a plan from the request: plans/<slug>/
         |                        - tasks.toml: tasks, dependencies, verify commands
         |                        - plan.md: prose context
         v
    roko research enhance-plan   Research-backed improvements to the plan (optional)
         |
         v
    review / edit tasks.toml     Read and adjust the plan; roko plan validate lints it
         |
         v
    roko run plans/<slug>        Execute the plan through the Graph engine
         |                        - each task dispatches an LLM agent
         |                        - each agent output runs through gates
         |                        - state checkpoints after each task
         |
         +---> gate fails?        Retry the task with the gate's feedback
         |                        (up to max_retries)
         |
         +---> interrupted?       roko plan run plans/<slug> --resume-plan
         |
         v
    roko dashboard               Watch progress in real time (TUI)
         |
         v
    roko status                  Inspect the final state
```

In concrete shell commands:

```bash
# 1. Write a plan from a request (an agent writes plans/<slug>/tasks.toml and plan.md)
roko plan generate "Add rate limiting to the API endpoints"

# 2. Optional: research-backed improvements to the plan
roko research enhance-plan <slug>

# 3. Review and edit plans/<slug>/tasks.toml, then lint it without executing
roko plan validate plans/<slug>

# 4. Execute the plan
#    The Graph engine runs each task: agent writes code -> gates verify -> state persists
roko run plans/<slug>

# 5. If interrupted, resume from the last checkpoint
roko plan run plans/<slug> --resume-plan

# 6. Watch progress in the terminal dashboard
roko dashboard

# 7. Check the final result
roko status
```

`roko run --plan "<prompt>"` does steps 1 and 4 in one command: it writes the plan,
shows it, and asks before running it. For a quick task, give `roko run` the prompt
directly:

```bash
# One step: a small change runs as one checked task;
# a larger one gets a plan written first, which then runs
roko run "add a health check endpoint to the API"
```

This is the same pipeline compressed into a single step. Internally it still composes a
prompt, dispatches an agent, runs gates, and persists the result.

---

## 4. System Overview Diagram

This diagram shows the major components and how they depend on each other: an arrow
points from a crate to a crate it depends on (its manifest's normal dependencies; an arrow
that a longer path implies is left out). User-facing entry points sit at the top. The
[Crate Map](explorer/crate-map.md) draws every crate and app the same way.

```mermaid
graph TB
    %% tools/docs_integrity/crate_graph.py --check checks these edges against the manifests
    subgraph UserFacing ["User-Facing Entry Points"]
        CLI["roko-cli<br/><i>the roko binary: commands,<br/>TUI dashboard, plan runner</i>"]
        SERVE["roko-serve<br/><i>HTTP control plane,<br/>REST routes, SSE, WebSocket</i>"]
        ACP["roko-acp<br/><i>Editor integration protocol<br/>(Cursor, etc.)</i>"]
    end

    subgraph Execution ["Execution Layer"]
        GRAPH["roko-graph<br/><i>Sole execution engine:<br/>DAG cells, parallel waves,<br/>cost enforcement, checkpoints</i>"]
        EXEC["roko-execution<br/><i>diagnostics,<br/>authored-graph controller</i>"]
        RUNTIME["roko-runtime<br/><i>ProcessSupervisor,<br/>event bus, cancellation</i>"]
    end

    subgraph Operations ["Operational Core"]
        AGENT["roko-agent<br/><i>provider adapters,<br/>tool loop, MCP, safety</i>"]
        COMPOSE["roko-compose<br/><i>layered prompt builder,<br/>role identities</i>"]
        GATE["roko-gate<br/><i>gates, rung pipeline,<br/>adaptive thresholds</i>"]
        CONDUCTOR["roko-conductor<br/><i>attempt watchers,<br/>circuit breaker</i>"]
    end

    subgraph Learning ["Learning & Memory"]
        LEARN["roko-learn<br/><i>Episodes, routing,<br/>playbooks, experiments</i>"]
        NEURO["roko-neuro<br/><i>Knowledge store,<br/>distillation, tiers</i>"]
        DREAMS["roko-dreams<br/><i>Offline consolidation,<br/>pattern extraction</i>"]
        DAIMON["roko-daimon<br/><i>Affect engine,<br/>somatic markers</i>"]
    end

    subgraph Kernel ["Core Kernel"]
        CORE["roko-core<br/><i>Signal type, 8 kernel traits,<br/>config, tools, errors</i>"]
        PRIMS["roko-primitives<br/><i>HDC vectors, PAD affect,<br/>tier routing</i>"]
        FS["roko-fs<br/><i>JSONL substrate,<br/>GC, file layout</i>"]
        STD["roko-std<br/><i>Default trait impls,<br/>tool registry</i>"]
    end

    CLI --> SERVE
    CLI --> ACP
    CLI --> EXEC
    CLI --> CONDUCTOR
    SERVE --> COMPOSE
    SERVE --> GATE
    SERVE --> RUNTIME
    ACP --> COMPOSE
    ACP --> GATE
    ACP --> RUNTIME

    EXEC --> GRAPH
    GRAPH --> CORE
    RUNTIME --> CORE

    AGENT --> GRAPH
    AGENT --> STD
    COMPOSE --> DREAMS
    GATE --> LEARN
    CONDUCTOR --> LEARN

    LEARN --> AGENT
    LEARN --> DAIMON
    NEURO --> LEARN
    DREAMS --> NEURO
    DAIMON --> CORE

    STD --> FS
    FS --> CORE
    CORE --> PRIMS

    style UserFacing fill:#e8f5e9,stroke:#2e7d32,stroke-width:2px
    style Execution fill:#e3f2fd,stroke:#1565c0,stroke-width:2px
    style Operations fill:#fff3e0,stroke:#e65100,stroke-width:2px
    style Learning fill:#f3e5f5,stroke:#6a1b9a,stroke-width:2px
    style Kernel fill:#fce4ec,stroke:#b71c1c,stroke-width:2px
```

Three user-facing entry points sit at the top. Everything below is internal.

### Key relationships

- **roko-core** defines the vocabulary: the Signal type, the kernel traits, the
  configuration schema and loader, and the types every crate shares. Every crate in the
  diagram depends on it, directly or through another crate, except roko-primitives, which
  it builds on.
- **roko-graph** is the sole execution engine. It runs task DAGs as parallel waves of
  cells, and depends on roko-core alone: it knows nothing of agents or gates. roko-cli's
  dispatcher (`GraphTaskDispatcher`) runs each try of a plan task for it. The older
  Runner-v2 was deleted on 2026-09-06 (`6b5da8616`), and the `--engine` flag on
  2026-12-09 (`fa909619c`).
- **roko-cli**, **roko-serve**, and **roko-acp** are the three entry points. They wire
  the internal crates together and expose them to users via CLI, HTTP, and editor
  protocol respectively.
- The learning stack (roko-learn, roko-neuro, roko-dreams, roko-daimon) forms a feedback
  loop: execution outcomes feed into routing decisions, knowledge, and affect state,
  which in turn influence future executions.

---

## 5. The Signal-Cell-Graph Model

Three concepts form the backbone of Roko's design. Understanding these three things
gives you a mental model for everything else in the system.

```mermaid
graph TB
    subgraph Signal_Box ["Signal -- the universal data type"]
        S1["Agent output"]
        S2["Gate verdict"]
        S3["Knowledge entry"]
        S4["Task definition"]
        SPROPS["Content-addressed (BLAKE3)<br/>Immutable once created<br/>Decay curve + multi-dim score<br/>Parent pointers form a DAG"]
    end

    subgraph Cell_Box ["Cell -- a unit of computation"]
        C1["ComposeCell<br/><i>builds prompts</i>"]
        C2["AgentCell<br/><i>dispatches LLM</i>"]
        C3["PlanGateCell<br/><i>verifies output</i>"]
        C4["PersistCell<br/><i>writes results</i>"]
        CPROPS["Declares the protocols it serves<br/>(Store, Score, Verify, Route,<br/>Compose, React, ...)"]
    end

    subgraph Graph_Box ["Graph -- the execution engine"]
        direction LR
        W1["Wave 1<br/><i>independent cells</i>"]
        W2["Wave 2<br/><i>dependent cells</i>"]
        W3["Wave 3<br/><i>final cells</i>"]
        W1 --> W2 --> W3
    end

    Signal_Box -- "Signals flow<br/>between Cells" --> Cell_Box
    Cell_Box -- "Cells are arranged<br/>into a Graph DAG" --> Graph_Box

    style Signal_Box fill:#e3f2fd,stroke:#1565c0,stroke-width:2px
    style Cell_Box fill:#fff3e0,stroke:#e65100,stroke-width:2px
    style Graph_Box fill:#e8f5e9,stroke:#2e7d32,stroke-width:2px
```

### Signal: the universal data type

Everything in Roko is a **Signal**. An agent's output is a Signal. A gate verdict is a
Signal. A knowledge entry is a Signal. A task definition is a Signal.

A Signal is like a Git commit for a piece of information:

- **Content-addressed**: its identity is a BLAKE3 hash of what it contains. Two Signals
  with identical content always have the same ID.
- **Immutable**: once created, a Signal does not change.
- **Traceable**: it carries parent pointers (lineage) that form a DAG. You can always
  walk backward to see *why* an agent made a decision.

Unlike a Git commit, a Signal also has:

- A **decay curve** -- knowledge has a half-life. A warning decays in hours; a fact
  persists for months.
- A **score** -- multi-dimensional: confidence, novelty, utility, reputation.
- **Lineage** -- parent content hashes, forming an auditable DAG.
- An optional **HDC fingerprint** -- a 10,240-bit vector for semantic similarity lookup.

The Rust struct is `Signal` (defined in `roko-core/src/signal.rs`), with a
backward-compatible alias `pub type Engram = Signal` in `roko-core/src/engram.rs`.
You will see both names in the codebase; they refer to the same thing. `Signal` is
the canonical name.

```rust
// Creating a Signal
let signal = Signal::builder(Kind::Task)
    .body(Body::text("implement login"))
    .tag("priority", "high")
    .decay(Decay::HalfLife { half_life_ms: 86_400_000 })
    .build();
```

### Cell: a unit of computation

A **Cell** is any component that can participate in execution. It has an identity, a
version, a list of protocols it supports, and optional cost/duration estimates.

```rust
pub trait Cell: Send + Sync + 'static {
    fn cell_id(&self) -> &str;
    fn cell_name(&self) -> &str;
    fn protocols(&self) -> &[&str];
    fn estimated_cost(&self) -> Option<f64>;
}
```

The kernel defines 8 traits (`crates/roko-core/src/traits.rs`), each with production
implementations:

| Trait | What it does |
|----------|-------------|
| **Store** | Persist and retrieve Signals (memory, disk, chain) |
| **ColdStore** | Archive aged-out Signals to cold storage |
| **Score** | Rate a Signal along dimensions (relevance, recency, reputation) |
| **Verify** | Check a Signal against ground truth (compile, test, lint) |
| **Compose** | Combine Signals into a token-budgeted prompt |
| **React** | Watch signal streams and emit interventions |
| **Bus** | Publish/subscribe for ephemeral Pulses |
| **Connect** | Manage network connections |

`Route`, `Observe` and `Trigger` are `ProtocolId` labels a cell declares, with no kernel
trait: those traits and the `Substrate` alias of `Store` were deleted on 2026-12-10
(`55ad820cd`), since nothing outside tests and toy routers implemented them. Model routing is
the model ladder in roko-cli and `CascadeRouter` in `roko-learn` (Section 6).

The traits are contracts over Signals. A plan run does not drive its subsystems through a
generic loop over them: the Graph engine runs each task's cell, and roko-cli's dispatcher
calls routing, prompt assembly, the agent and the task's checks through their concrete
types.

### Graph: the execution engine

A **Graph** is a directed acyclic graph (DAG) of Cells. When you run a plan, each task
becomes a cell (`TaskExecutorCell`), and a task's dependencies become edges;
`roko plan run --rich-topology` builds a subgraph per task instead (context, prompt,
executor and gate cells). The Graph engine executes the cells in topological order,
running independent branches in parallel.

Key properties of the Graph engine:

- **Parallel waves**: independent cells execute concurrently within a wave.
- **Conditional routing**: cells can route to different downstream paths based on output.
- **Cost enforcement**: per-plan and per-task USD budgets are enforced atomically.
- **Checkpoint/resume**: state is durably checkpointed after each task completion.
  Resume from the exact point of interruption with `--resume-plan`.
- **Immune graph**: a five-stage graph of cells (`cells/immune.rs`) that roko-agent's
  tool dispatcher runs on each tool result before the model sees it; a suspicious result
  is withheld and quarantined.

The conceptual flow through any execution is:

```
query -> score -> route -> compose -> act -> verify -> write -> react
```

Stop at any step and you still have something useful. A composer without an agent is a
retrieval pipeline. An agent without gates is a raw LLM wrapper. The pieces are
independent and composable.

---

## 6. Data Flow: From Idea to Completed Code

This section traces a single task through the system, showing which crates are involved
at each step. This is the path that runs when `roko plan run` executes one task in a
plan: the Graph engine's task cell (`TaskExecutorCell`, roko-graph) asks roko-cli's
dispatcher (`GraphTaskDispatcher`) for one try at a time, and retries a try that fails.
The Gate Validation scenario of the [Data Flow Animator](explorer/data-flow.md) shows the
checks and the retry in more detail.

```mermaid
sequenceDiagram
    participant Dispatch as GraphTaskDispatcher<br/>(roko-cli)
    participant Router as Model ladder<br/>(roko-cli, roko-learn)
    participant Composer as SystemPromptBuilder<br/>(roko-compose)
    participant Agent as Agent<br/>(roko-agent)
    participant Gate as Verify steps<br/>(roko-gate)
    participant Store as Run records<br/>(.roko/)
    participant Learn as Learners<br/>(roko-learn, roko-neuro)

    Dispatch->>Router: 1. ROUTE: pick the try's model
    Note right of Router: The task's rung on the model ladder:<br/>its tier's start rung, one rung up<br/>after two agent-blamed failures
    Router-->>Dispatch: model + provider

    Dispatch->>Composer: 2. COMPOSE: build the system prompt
    Note right of Composer: Role, conventions, domain, task,<br/>the last try's gate feedback, tools,<br/>techniques, anti-patterns, affect
    Composer-->>Dispatch: system prompt

    Dispatch->>Agent: 3. ACT: run the agent
    Note right of Agent: Tool loop: read files,<br/>write code, run commands.<br/>Safety layer enforces policy.
    Agent-->>Dispatch: changes in the task's checkout

    Dispatch->>Gate: 4. VERIFY: run the task's checks
    Note right of Gate: Its verify steps, then the<br/>workspace's [[gates.rungs]],<br/>stopping at the first failure
    Gate-->>Dispatch: pass or fail + output

    Dispatch->>Store: 5. PERSIST: the attempt's verdict and episode
    Dispatch->>Learn: 6. LEARN: settle the attempt
    Note right of Learn: Router outcome, threshold EMA,<br/>efficiency event, and playbooks<br/>and knowledge from verified passes

    alt Checks passed
        Note over Dispatch,Store: Accepted onto the plan branch,<br/>and the engine checkpoints the run
    else A check failed
        Note over Dispatch,Store: 7. RETRY: the failing output and a<br/>diagnosis go to the next try's prompt,<br/>and the engine retries up to max_retries
    end
```

Below is the same flow described step by step with crate annotations.

```
Step 1: ROUTE -- pick a model
  With [routing.ladder] on (the default), a plan task runs on its rung of the model
  ladder: its tier's start rung, then one rung up after two agent-blamed failures on a
  rung (a failed check, a turn cap, a timeout after the first token). A pinned model
  (--model, a task's model_hint) never moves. The CascadeRouter (roko-learn) records its
  own pick beside the rung. When the ladder is off, routing falls back to the task's
  model hint and the CascadeRouter, whose Static, Confidence and UCB stages follow its
  observation count. Provider failover moves a try whose provider fails to another
  model. With [daimon] enabled (off by default), the affect state shifts the routing tier.
     |
     v
Step 2: COMPOSE -- build the prompt
  SystemPromptBuilder (roko-compose) assembles the system prompt in layers: role
  identity, project conventions, domain context, the task, the last try's gate
  feedback, tool instructions, learned techniques (playbooks and skills), anti-patterns
  and affect guidance. roko-cli's prompt builder adds knowledge from the neuro store.
     |
     v
Step 3: ACT -- dispatch the agent
  roko-agent runs the model through the adapter for its provider (05-AGENT lists the
  provider kinds). The agent runs in a tool loop: it can read files, write code, run
  commands. Safety checks (roko-agent/safety) enforce tool policies and role-based access.
     |
     v
Step 4: VERIFY -- run the task's checks
  A pre-verify screen rejects runaway output and tampered checks first. Then the task's
  authored verify steps run, and the workspace's [[gates.rungs]], each as a ShellGate
  (roko-gate), one at a time, stopping at the first failure. A failed step may get one
  auto-fix (cargo fix and the like) and a re-run. Pack rungs of other kinds (schema,
  judge, citations) run once those pass. The 7-rung ladder (ProductionGateService) runs
  only under --rich-topology and for audit re-runs.
     |
     v
Step 5: PERSIST -- record the attempt
  The attempt's verdict is recorded in .roko/runs/<run>/attempts.jsonl and its episode
  in .roko/episodes.jsonl. A passed try is accepted onto the plan branch, and the Graph
  engine checkpoints state to .roko/state/graph/ (a plan run writes nothing to the
  Signal log, .roko/signals.jsonl).
     |
     v
Step 6: LEARN -- update the feedback loop
  The CascadeRouter journals the settled outcome (.roko/learn/cascade-router.json)
  The per-rung pass-rate EMA in .roko/learn/gate-thresholds.json moves; it sets the
    retry budget of a task that authors no max_retries, and never decides a verdict
  An efficiency event is written to .roko/learn/efficiency.jsonl
  A verified pass feeds playbooks (roko-learn) and the knowledge lifecycle (roko-neuro)
  With [daimon] enabled, the attempt is appraised into the affect state (roko-daimon)
     |
     v
Step 7: RETRY -- after a failed check
  The failing steps' output and a cheap model's diagnosis are kept for the task's next
  try, whose prompt carries them (graph_task_dispatch/retry_feedback.rs). The Graph
  engine retries the task up to its max_retries; nothing replans it.
  Every 5 s the conductor (roko-conductor) evaluates each running attempt:
  ghost-turn restarts an attempt whose messages keep coming back empty or
  repeated, and iteration-loop, test-failure-budget and compile-fail-repeat
  publish advice from the task's verify runs. The plan's budget is held at
  the dispatch boundary (graph_task_dispatch/budget.rs), not by a watcher.
```

### Offline learning: the Dream cycle

Between work sessions, an offline consolidation cycle runs:

1. Batch completed episodes.
2. Cluster by task shape using HDC fingerprints.
3. Distill knowledge: extract facts, insights, heuristics, procedures.
4. Promote reliable success patterns into playbooks.
5. Playbooks are injected into future prompts (step 2 above, as learned techniques).

This is how the system gets better over time: successful patterns are extracted,
stored, and reused.

```bash
roko knowledge dream run      # trigger a dream consolidation cycle
roko knowledge dream report   # see what was consolidated
roko knowledge query "auth"   # search the durable knowledge store
```

---

## 7. Crate Map

roko's crates and apps, grouped by purpose into nine tiers. The
[Crate Map](explorer/crate-map.md) draws the same tiers with each crate's dependency
edges, and the [Architecture Explorer](explorer/architecture.md) draws the crates from
their manifests, each with its layer (`tools/docs_integrity/crate_graph.py` writes its
data). The tiers group crates by purpose; they are not the layers the Layer Check
enforces. roko-demo, mirage-rs and roko-chain-watcher belong to the separate chain
workspace (`chain/Cargo.toml`).

```mermaid
graph LR
    %% No edges. Unlinked nodes share a rank, which a direction lays out across its flow: the
    %% tiers stack in this left-to-right graph, and each tier's crates sit in a row. A link
    %% would make Mermaid ignore a tier's direction. The Crate Map draws the edges.
    subgraph T9 ["Tier 9: Apps and Tests"]
        direction TB
        ar["agent-relay"]
        mirage["mirage-rs"]
        cw["roko-chain-watcher"]
        demo["roko-demo"]
        tests["roko-tests"]
    end

    subgraph T8 ["Tier 8: Chain and Economy"]
        direction TB
        chain["roko-chain"]
    end

    subgraph T7 ["Tier 7: MCP and Plugin"]
        direction TB
        mcpgh["roko-mcp-github"]
        mcpstdio["roko-mcp-stdio"]
        plugin["roko-plugin"]
    end

    subgraph T6 ["Tier 6: Code Intelligence"]
        direction TB
        idx["roko-index"]
        mcpcode["roko-mcp-code"]
        langrs["roko-lang-rust"]
        langts["roko-lang-typescript"]
        langgo["roko-lang-go"]
    end

    subgraph T5 ["Tier 5: External Interfaces"]
        direction TB
        cli["roko-cli"]
        serve["roko-serve"]
        acp["roko-acp"]
        agserv["roko-agent-server"]
    end

    subgraph T4 ["Tier 4: Learning and Memory"]
        direction TB
        learn["roko-learn"]
        neuro["roko-neuro"]
        dreams["roko-dreams"]
        daimon["roko-daimon"]
    end

    subgraph T3 ["Tier 3: Agent and Composition"]
        direction TB
        agent["roko-agent"]
        compose["roko-compose"]
        gate["roko-gate"]
        conductor["roko-conductor"]
    end

    subgraph T2 ["Tier 2: Execution Engine"]
        direction TB
        graph_e["roko-graph"]
        execution["roko-execution"]
        runtime["roko-runtime"]
    end

    subgraph T1 ["Tier 1: Core Kernel"]
        direction TB
        core["roko-core"]
        prims["roko-primitives"]
        fs["roko-fs"]
        std["roko-std"]
    end

    style T1 fill:#fce4ec,stroke:#b71c1c,stroke-width:2px
    style T2 fill:#e3f2fd,stroke:#1565c0,stroke-width:2px
    style T3 fill:#fff3e0,stroke:#e65100,stroke-width:2px
    style T4 fill:#f3e5f5,stroke:#6a1b9a,stroke-width:2px
    style T5 fill:#e8f5e9,stroke:#2e7d32,stroke-width:2px
    style T6 fill:#e0f2f1,stroke:#00695c,stroke-width:2px
    style T7 fill:#fff8e1,stroke:#f57f17,stroke-width:2px
    style T8 fill:#efebe9,stroke:#4e342e,stroke-width:2px
    style T9 fill:#eceff1,stroke:#37474f,stroke-width:2px
```

### Tier 1: Core Kernel

These crates are always used. They define the vocabulary and foundational abstractions.

| Crate | What it does | Key types |
|-------|-------------|-----------|
| **roko-core** | The kernel: the Signal type, the 8 kernel traits, the configuration schema and loader, and the types every roko crate shares. | `Signal` (primary), `Engram` (compat alias), `ContentHash`, `Kind`, `Score`, `Context` |
| **roko-primitives** | Dependency-free compute primitives: hyperdimensional (HDC) vectors, the PAD affect vector and the inference tier type. | `HdcVector`, `PadVector`, `InferenceTier` |
| **roko-fs** | The filesystem side of roko's state: the signal log behind the kernel Store, locked JSON and JSONL writes, per-run event indexes and disk housekeeping. | `FileSubstrate`, `ArchiveColdSubstrate` |
| **roko-std** | The built-in agent tools and their path sandbox, the static tool registry, role tool profiles, an in-memory substrate. | `StaticToolRegistry`, `RoleToolProfile`, `MemorySubstrate` |

### Tier 2: Execution Engine

The machinery that runs task DAGs.

| Crate | What it does | Key types |
|-------|-------------|-----------|
| **roko-graph** | **Sole execution engine** since #260/#276: a DAG of Cells that pass Signals, with topology, cost state and checkpoints. | `GraphEngine`, `TaskExecutorCell`, `ProductionPlanTopology` |
| **roko-execution** | The diagnostic service behind `roko doctor` and preflight, and the authored-graph controller behind `roko graph run`. Plan runs, serve and ACP each assemble their own services. | `AuthoredGraphController` |
| **roko-runtime** | Async infrastructure: event buses, cancellation, process supervision, the dashboard state hub and runtime-event logs. | `EventBus`, `CancelToken`, `ProcessSupervisor`, `StateHub` |

### Tier 3: Agent and Composition

The operational core: LLM dispatch, prompt assembly, verification.

| Crate | What it does | Key types |
|-------|-------------|-----------|
| **roko-agent** | The agents roko runs: provider adapters, the tool loop, the tool dispatcher and its safety layer, the MCP client and agent process supervision. | `Agent`, `ProviderAdapter`, `ToolDispatcher`, `SafetyLayer` |
| **roko-compose** | Prompt assembly: the layered system prompt builder, the role identities, and the composer that fits prompt sections to a token budget. | `SystemPromptBuilder`, `RoleSystemPromptSpec`, `PromptComposer` |
| **roko-gate** | Verification: the gates that check an attempt's work (each plan task's verify steps run as `ShellGate`s), the rung pipeline, adaptive thresholds, the analysis of failures and the deep audits ([roko-gate's README](../../crates/roko-gate/README.md) says which caller runs which). | `GatePayload`, `ShellGate`, `ProductionGateService` |
| **roko-conductor** | Reactive watchers (ghost-turn, iteration-loop, test-failure-budget, compile-fail-repeat), circuit breaker, diagnosis engine. A Graph run evaluates it on each running attempt every 5 s: ghost-turn restarts an attempt whose messages keep coming back empty or repeated, and what the other watchers find in a task's verify runs is published as advice ([30-CONDUCTOR](30-CONDUCTOR.md)). | `Conductor`, `CircuitBreaker`, `DiagnosisEngine` |

### Tier 4: Learning and Memory

The feedback loop that makes the system improve over time.

| Crate | What it does | Key types |
|-------|-------------|-----------|
| **roko-learn** | Learning: episodes, pattern discovery, model routing, bandits, when/then playbooks, prompt experiments and efficiency events. | `CascadeRouter`, `EpisodeLogger`, `PlaybookStore` |
| **roko-neuro** | The durable knowledge store: the lessons runs learn, and how they are admitted, ranked, promoted through tiers and retired. | `KnowledgeStore`, `KnowledgeEntry`, `ContextAssembler` |
| **roko-dreams** | Offline consolidation: a dream replays past episodes, distils them into knowledge, and writes a report (a playbook it drafts stays in the report). | `DreamRunner`, `DreamCycle`, `StagingBuffer` |
| **roko-daimon** | The affect engine: a pleasure-arousal-dominance state, in three layers that change at different speeds (emotion, mood, temperament), that task outcomes move. With `[daimon] enabled` (off by default) it shifts each plan dispatch's routing tier. | `DaimonState`, `AffectState`, `SomaticLandscape` |

### Tier 5: External Interfaces

How users and external systems interact with Roko.

| Crate | What it does | Key types |
|-------|-------------|-----------|
| **roko-cli** | The roko binary: runs prompts and plans (`run_graph_plan` is the Graph run's host side), shows runs as they go in the terminal or the ratatui dashboard, reports what roko has learned, and serves the HTTP control plane and portal. | `GraphTaskDispatcher`, `App` (the dashboard) |
| **roko-serve** | The HTTP control plane: REST routes (`python3 tools/http_route_inventory.py` lists them), SSE and WebSocket streams and webhook ingestion on one port (6677 by default). | `ServerBuilder`, `AppState` |
| **roko-acp** | roko as a coding agent inside an editor: an Agent Client Protocol server, JSON-RPC 2.0 over stdio, with mutation consent and budget enforcement. | `SessionManager`, `AcpSession` |
| **roko-agent-server** | Per-agent HTTP sidecar: `/message` (real LLM dispatch), `/stream` (WebSocket), `/predictions`, `/research`, `/tasks`. | Sidecar routes |

### Tier 6: Code Intelligence

Static analysis and language support for richer prompts.

| Crate | What it does |
|-------|-------------|
| **roko-index** | Code intelligence: parses source files into symbols, links them into a graph, ranks them with PageRank and fingerprints them for similarity search. |
| **roko-lang-rust** | Rust language provider for the index (tree-sitter parsing). |
| **roko-lang-typescript** | TypeScript language provider. |
| **roko-lang-go** | Go language provider. |
| **roko-mcp-code** | Code-intelligence MCP server (shipped binary). Symbol lookup, dependency graph. |

### Tier 7: MCP and Plugin

Tool ecosystem: roko's MCP servers and the plugin contract.

| Crate | What it does |
|-------|-------------|
| **roko-mcp-github** | GitHub for roko: an MCP server (shipped binary) that gives agents `github.*` tools, and the REST client roko-cli calls directly. |
| **roko-mcp-stdio** | Shared JSON-RPC 2.0 transport for all MCP servers. |
| **roko-plugin** | Plugin manifests, the signed extension-package contract, and the event sources that turn cron ticks and file changes into signals. |

### Tier 8: Chain and Economy

Local state machines for on-chain integration, parked behind the `chain` cargo feature
(decision 9201): a default build leaves them out.

| Crate | What it does |
|-------|-------------|
| **roko-chain** | Chain client primitives and local registry, marketplace, arena and DeFi state machines. |

### Tier 9: Apps and Tests

Standalone binaries and integration scaffolding.

| Crate | What it does |
|-------|-------------|
| **agent-relay** | A standalone relay between agents: WebSocket presence, agent cards, message forwarding and topic pub/sub. |
| **mirage-rs** | An in-process EVM fork simulator (chain workspace). |
| **roko-chain-watcher** | An agent that watches a mirage-rs chain and posts insights (chain workspace). |
| **roko-demo** | Contract deploys, fixtures and agent spawning for the demo environment (chain workspace). |
| **roko-tests** | Cross-crate integration tests, and smoke scripts that drive a built `roko` binary. |

---

## 8. Entry Points

There are three ways into Roko. Each serves a different audience.

### roko-cli: the command-line interface

This is the primary way to use Roko. The `roko` binary is built from `crates/roko-cli/`.

```bash
# Build and install
cargo install --path crates/roko-cli

# Initialize a workspace
roko init

# Run a single task
roko run "add error handling to the parser"

# Plan first: write the plan, review it, run it
roko run --plan "Add OAuth2 support"

# Or in steps
roko plan generate "Add OAuth2 support"   # writes plans/<slug>/
roko run plans/<slug>

# Interactive dashboard
roko dashboard
```

The CLI's commands are organized into groups: core workflow, planning, agents,
research, knowledge, learning, configuration, server/deployment, graph/feeds/triggers,
and utilities. `roko --help` lists them, and the [CLI chapter](28-CLI.md) describes each
with its flags.

### roko-serve: the HTTP control plane

A long-running HTTP server that exposes the full system over REST, SSE, and WebSocket.
Built from `crates/roko-serve/`.

```bash
roko serve                             # default: 127.0.0.1:6677
roko serve --port 9090                 # another port

# Probe liveness (no token needed)
curl http://localhost:6677/health
# {"status":"ok","version":"...",...}

# Prometheus metrics
curl http://localhost:6677/metrics

# Execute a plan via the API: /api calls take the launch token roko serve
# prints (.roko/runtime/serve.token) as a bearer token
curl -X POST http://localhost:6677/api/plans/execute \
  -H "Authorization: Bearer $(cat .roko/runtime/serve.token)" \
  -H "Content-Type: application/json" -d '{"plans":["add-rate-limiting"]}'
```

The server exposes REST routes organized by subsystem: health/metrics, plans, agents,
knowledge, learning, configuration, events, and more.
`python3 tools/http_route_inventory.py` lists them.

### roko-acp: editor integration

An Agent Client Protocol server that integrates with editors like Cursor. Built from
`crates/roko-acp/`.

```bash
roko acp  # start the ACP server
```

ACP provides mutation consent (file writes require editor permission), budget
enforcement and health-aware provider selection. An ACP prompt draws no
prompt-experiment arm and settles none: a prompt is a capture, with no check to settle
a trial, and Graph runs settle the arms. It exposes the full Roko runtime to
editor-driven development workflows.

---

## 9. Key Architectural Decisions

These are the major design choices and why they were made.

### "Everything is a Signal"

**Decision**: A single data type (Signal) represents every piece of information in the
system -- agent outputs, gate verdicts, knowledge entries, task definitions, episodes.

**Why**: Uniformity enables the universal loop. When everything is the same type, the
same scoring, routing, composing, and verification operations apply everywhere. You do
not need separate systems for "agent output management" and "knowledge management" and
"task tracking" -- they are all Signals with different `Kind` values.

**Trade-off**: The Signal struct carries fields (decay, emotional_tag, attestation)
that are irrelevant for many use cases. This is an acceptable cost for the composability
it enables.

### Graph engine as sole executor

**Decision**: All execution runs through a single DAG-based Graph engine. The older
WorkflowEngine was retired (#276) and Runner-v2 deleted on 2026-09-06 (`6b5da8616`), and
the `--engine` flag on 2026-12-09 (`fa909619c`).

**Why**: Multiple execution engines meant multiple code paths for the same operation,
with different bug profiles, different checkpoint formats, and different feature sets.
Converging on one engine means one place to add features, one checkpoint format, and
one set of invariants.

### Checks before acceptance, retries with feedback

**Decision**: Every try of a plan task passes its checks before it is accepted: the
task's authored verify steps, then the workspace's `[[gates.rungs]]`. A failed check
fails the try, and the task's next try gets the failing output in its prompt. Each
rung's pass rate is tracked as an exponential moving average, which sets the retry
budget of a task that authors none.

**Why**: LLM output is unreliable. The checks are what make the system trustworthy: if
the code does not compile, does not pass tests, or does not pass linting, it is rejected
regardless of how confident the model sounded. The thresholds never decide a verdict;
they only size how many tries a task gets.

### Model routing: verify, then escalate

**Decision**: A plan task starts on the cheapest model its tier allows, on a ladder of
models (`[routing.ladder]`, on by default), and moves one rung up after repeated
failures it caused. The cascade router (Static, then Confidence, then UCB as
observations accumulate) records its own pick beside each rung, and routes when the
ladder is off.

**Why**: Different tasks need different models. Renaming a variable does not need
the most capable model; designing an API may. Starting cheap and escalating on
verified failure keeps cost down without accepting unverified work.

### Affect-aware dispatch

**Decision**: An affect engine (DaimonState) keeps a pleasure-arousal-dominance state
that task outcomes move, in three layers that change at different speeds. With
`[daimon] enabled` (off by default: affect is held, dec-e70592), a plan run appraises
each attempt and the state shifts each dispatch's routing tier.

**Why**: After a string of failures, retrying with the same routing wastes money. The
affect state is a slow signal of how a run is going that routing can take into account.

### Separation of composition and execution

**Decision**: Prompt assembly (roko-compose) is a separate crate from agent dispatch
(roko-agent). The prompt is fully assembled before the agent is called.

**Why**: This makes prompts inspectable, testable, and reproducible. You can look at
exactly what prompt was sent to the model. You can write tests for prompt assembly
without calling an LLM. You can replay a prompt against a different model.

### JSONL-based durable state

**Decision**: State is stored as files in the `.roko/` directory: append-only JSONL for
logs (episodes, signals, efficiency events, attempt verdicts), and JSON rewritten
atomically for state that changes in place (checkpoints, gate thresholds, the router).

**Why**: JSONL is human-readable, grep-able, and trivially appendable. It requires no
database server. It works on every OS. It is easy to back up, diff, and version
control. For a developer tool that runs on laptops, this is the right trade-off.

### Workspace-local data

**Decision**: A project's state lives in the `.roko/` directory inside its workspace.
There is no global daemon database: what lives outside it is the global configuration,
provider keys and the registry of running serves (`~/.roko/`), and the deep audits'
vault, which is kept outside every workdir.

**Why**: Each project is self-contained. You can copy a project directory and bring its
full history. You can have multiple projects with different configurations. There is no
"Roko corrupted my other project" failure mode.

---

## 10. Verification Commands

After cloning the repository, run these commands to verify that everything is working.

### Build the workspace

```bash
cd /path/to/roko
rustup show                   # installs the toolchain rust-toolchain.toml pins
cargo build --workspace       # build every member of the default workspace
# The chain workspace (roko-demo, mirage-rs, roko-chain-watcher) builds apart:
cargo test --manifest-path chain/Cargo.toml --target-dir target --workspace --all-features
```

### Run the test suite

```bash
cargo test --workspace
```

### Check for lint violations

```bash
cargo clippy --workspace --no-deps -- -D warnings
```

### Verify the CLI works

```bash
# Build and check the binary
cargo run -p roko-cli -- doctor

# Initialize a workspace (creates .roko/ and roko.toml)
cargo run -p roko-cli -- init

# Check workspace status
cargo run -p roko-cli -- status

# Check disk health
cargo run -p roko-cli -- doctor disk

# Inspect config
cargo run -p roko-cli -- config show
```

### Pre-commit checks (mandatory before any commit)

```bash
cargo +nightly fmt --all                              # format (nightly required)
cargo clippy --workspace --no-deps -- -D warnings     # lint
cargo test --workspace                                # test
```

All three must pass before pushing. CI will reject code that fails any of these.

---

## 11. How to Navigate These Docs

### If you are new to the project

Read this document first. Then:

1. Run the verification commands in Section 10 to confirm your setup works.
2. Try the one-shot command: `roko run "add a TODO comment to main.rs"` in a test
   project.
3. Open `crates/roko-core/src/signal.rs` to see the Signal struct.
4. Open `crates/roko-core/src/traits.rs` to see the 8 kernel traits.
5. Follow one execution path: start at `run_graph_plan` in
   `crates/roko-cli/src/graph_execution/plan_runner.rs` and trace how a task moves
   through dispatch (`graph_task_dispatch.rs`), its checks and persistence.
   [docs/ARCHITECTURE.md](../ARCHITECTURE.md) walks the same path file by file.

### If you want to add a feature

1. Check the work graph first (`work/items/`, `python3 tools/work.py`) -- the feature
   may already be partially built or tracked. `.roko/GAPS.md` is frozen.
2. Search the codebase: `grep -rn 'StructName' crates/ --include='*.rs' | grep -v target/`
3. Identify the kernel trait or cell protocol (Section 5) your feature maps to.
4. Wire existing code before writing new code. The most common pattern in this
   codebase is "built but never connected."

### If you want to understand a specific subsystem

Each subsystem has a chapter in this tree ([00-INDEX](00-INDEX.md) lists them), with a
`depth/` folder:

- [CLI](28-CLI.md) -- every command with flags and examples
- [Gates](07-GATES.md) -- the gates, the rung ladder, adaptive thresholds
- [Learning](08-LEARNING.md) -- episodes, routing, experiments
- [Memory](09-MEMORY.md) -- knowledge entries, tiers, distillation
- [Safety](12-SAFETY.md) -- trust origin, immune graph, capabilities

Three guides live in chapter depth folders:
[GitHub Integration](depth/19-tools/github-integration.md) (credentials, issues, MCP, webhooks, CI),
[FAST Development](depth/31-self-hosting/07-fast-development.md) (the FAST self-development lane) and
[Run Evidence Bundles](depth/31-self-hosting/08-evidence-bundles.md).

### Key files to read

| What | Path |
|------|------|
| Signal struct definition | `crates/roko-core/src/signal.rs` (primary); `crates/roko-core/src/engram.rs` (re-export) |
| 8 kernel traits | `crates/roko-core/src/traits.rs` |
| Config schema | `crates/roko-core/src/config/schema.rs` |
| Graph plan execution | `crates/roko-cli/src/graph_execution/plan_runner.rs` (`run_graph_plan`) |
| Agent dispatcher | `crates/roko-agent/src/dispatcher/mod.rs` |
| Safety layer | `crates/roko-agent/src/safety/` |
| Layered system prompt builder | `crates/roko-compose/src/system_prompt_builder.rs` |
| Role identities | `crates/roko-compose/src/role_identity.rs` |
| Graph engine | `crates/roko-graph/src/` |
| Gate pipeline | `crates/roko-gate/src/` |
| Cascade model router | `crates/roko-learn/src/` |
| Knowledge store | `crates/roko-neuro/src/` |
| HTTP routes | `crates/roko-serve/src/routes/` |
| TUI dashboard | `crates/roko-cli/src/tui/` |
| Work graph (open work) | `work/items/`, `python3 tools/work.py` |

---

## 12. References

### Internal documentation

| Document | What it covers |
|----------|---------------|
| `work/` | The work graph: open work, one item per file (`work/README.md`); `work/NOW.md` says what is next. Check before starting new work. |
| `CLAUDE.md` | Project context for agents: components, CLI commands, crates, build instructions. It tracks no status. |
| `README.md` | Quick start, configuration, deployment, gate pipeline, multi-provider setup. |
| `docs/ARCHITECTURE.md` | How roko works and why, walked file by file. |
| `docs/v3/28-CLI.md` | The CLI chapter: every command with its flags and examples. |
| `docs/v3/depth/19-tools/github-integration.md` | GitHub integration: setup, what plan runs do, webhooks, troubleshooting. |
| `docs/v3/depth/31-self-hosting/07-fast-development.md` | FAST self-development lane contract and boundaries. |
| `docs/v3/depth/31-self-hosting/08-evidence-bundles.md` | Run evidence bundle format and collection. |

### Project coordinates

| Property | Value |
|----------|-------|
| Repository | `https://github.com/nunchi/roko` |
| Language | Rust (the toolchain `rust-toolchain.toml` pins; nightly for formatting) |
| License | MIT OR Apache-2.0 (dual-licensed) |
| Default binary targets | `roko-cli`, `roko-mcp-code`, `roko-mcp-github` |
