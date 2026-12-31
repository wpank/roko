# How roko works

This guide is for an engineer who is new to roko. It explains how a request becomes checked, merged work, which
code does each step, and why the code is shaped the way it is. [CLAUDE.md](../CLAUDE.md) lists the subsystems and
commands, and `CONTRIBUTING.md` in the repository root covers building, testing and landing a change. This page ties
the code to the loop it runs.

Each claim names the file, and often the function, that implements it. Every claim was checked against local `main`
on 2026-12-09. Where the guide says something is not wired, that is a claim about the code too: if your change makes
it untrue, update this page in the same change.

Contents

1. [Overview](#1-overview)
2. [The loop, hop by hop](#2-the-loop-hop-by-hop)
   - [2.1 Run sizing and plan generation](#21-run-sizing-and-plan-generation)
   - [2.2 The plan run and the Graph engine](#22-the-plan-run-and-the-graph-engine)
   - [2.3 One try of a task](#23-one-try-of-a-task)
   - [2.4 Agent dispatch and providers](#24-agent-dispatch-and-providers)
   - [2.5 Verification](#25-verification)
   - [2.6 Delivery](#26-delivery)
   - [2.7 Persistence: the files under `.roko/`](#27-persistence-the-files-under-roko)
   - [2.8 Feedback and learning](#28-feedback-and-learning)
3. [Cross-cutting concerns](#3-cross-cutting-concerns)
   - [3.1 Safety, and why it fails closed](#31-safety-and-why-it-fails-closed)
   - [3.2 Process supervision, cancellation and control](#32-process-supervision-cancellation-and-control)
   - [3.3 Configuration](#33-configuration)
   - [3.4 Surfaces and the contracts they keep](#34-surfaces-and-the-contracts-they-keep)
   - [3.5 Crate layering and how it is enforced](#35-crate-layering-and-how-it-is-enforced)
   - [3.6 Parked features](#36-parked-features)
4. [Why it is like this](#4-why-it-is-like-this)
5. [Reading the code's history](#5-reading-the-codes-history)

## 1. Overview

### What roko does

roko runs AI agents under supervision. A request becomes a plan of small tasks, and each task carries checks that
are able to fail. By default roko runs each task's agent in its own git worktree, accepts the work only if the checks
pass, and merges finished plans into a branch of their own, so the operator's checkout is not changed. It records
every attempt so that later runs route, prompt and budget better. roko is vendor-neutral: an agent can be a CLI
harness (Claude Code, Codex, Gemini, Cursor, Hermes, OpenClaw) or an HTTP model API that roko drives with its own
tool loop.

### The loop

```mermaid
flowchart TD
    n_req["roko run 'prompt'<br/>commands/run_cmd.rs"]
    n_host["roko plan run plans/SLUG<br/>also serve, MCP, cloud worker, trigger cells"]
    n_one["one-task plan<br/>run.rs: run_prompt"]
    n_gen["plan generation<br/>plan_generate/pipeline.rs: generate_plan"]
    n_run["plan run<br/>graph_execution/plan_runner.rs: run_graph_plan"]
    n_engine["Graph engine<br/>roko-graph/src/engine.rs"]
    n_try["one try of one task<br/>graph_task_dispatch.rs: dispatch"]
    n_agent["route, prompt, run the agent<br/>dispatch/ and roko-agent"]
    n_verify["verify steps, then rungs<br/>graph_task_dispatch/verification.rs"]
    n_accept["commit onto the plan branch<br/>roko/plan/PLAN"]
    n_deliver["merge into the batch branch<br/>roko/work/SLUG, after the whole-plan check"]
    n_records[(".roko/ records")]
    n_learn["feedback sinks and learning<br/>runtime_feedback/ and roko-learn"]

    n_req -->|"trivial or simple"| n_one
    n_req -->|"standard, complex or --plan"| n_gen
    n_one --> n_run
    n_gen --> n_run
    n_host --> n_run
    n_run --> n_engine
    n_engine -->|"each ready task, each retry"| n_try
    n_try --> n_agent
    n_agent --> n_verify
    n_verify -->|"failed: retry with the failure as feedback"| n_engine
    n_verify -->|"passed"| n_accept
    n_accept -->|"every task of the plan passed"| n_deliver
    n_try -.-> n_records
    n_verify -.-> n_learn
```

In words:

1. `roko run "<prompt>"` sizes the prompt with a fixed heuristic. A small change becomes a one-task plan. A larger one,
   or any prompt with `--plan`, goes to the planner model, which writes `plans/<slug>/tasks.toml` and `plan.md`.
2. Every way of running a plan (the CLI, serve, the MCP tools, the cloud worker, trigger cells) ends in one function,
   `run_graph_plan`. It turns each plan into a graph with one node per task and hands the graph to the Graph engine.
3. The engine starts each task once its dependencies have settled. Each start is one *try*: the CLI picks a model,
   builds the prompt and runs the agent in the task's worktree. Then it runs the task's checks.
4. A failed try is retried, with the failure in the next prompt. A passed try is committed to the plan's branch. When
   every task of a plan has passed, the plan branch is merged into the run's batch branch, and that merge must pass
   the plan's whole-plan check before the batch moves.
5. Every step writes durable records under `.roko/`. Each settled attempt is also fanned out to the learning sinks:
   episodes, knowledge, playbooks, error patterns, and the model router.

### Words this guide uses

| Word | Meaning |
|---|---|
| plan | A directory with `tasks.toml` (and usually `plan.md`). The unit of work. Schema: `task_parser::TasksFile` |
| task | One `[[task]]` of a plan: a role, files it owns, a tier, and `[[task.verify]]` steps |
| try, attempt | One dispatch of a task's agent and its verification. Each has a durable attempt key |
| check, verify step | A shell command that passes on exit 0. A task's own steps come first, then workspace rungs |
| rung | Two meanings, kept apart here. A *gate rung* is a workspace check (`[[gates.rungs]]`). A *ladder rung* is a model step on the routing ladder (`[routing.ladder]`), which a task climbs after failures |
| plan branch, batch branch | `roko/plan/<plan>` collects a plan's accepted attempts. `roko/work/<slug>` collects a run's delivered plans |
| checkpoint | A plan's resumable state under `.roko/state/graph/<plan>/` |
| StateHub | The in-process event hub every view reads: run view, TUI, serve's SSE |

### Where to start reading

| To understand | Read first |
|---|---|
| What `roko run` does with an input | `crates/roko-cli/src/commands/run_cmd.rs` (module doc has the route table) |
| How a plan is written | `crates/roko-cli/src/plan_generate/pipeline.rs` |
| How a plan run is driven | `crates/roko-cli/src/graph_execution/plan_runner.rs` (`run_graph_plan_body` and its phase modules in `plan_runner/`, `run_one_plan`) |
| How the engine schedules cells | `crates/roko-graph/src/engine.rs`, `crates/roko-graph/src/cells/task_executor.rs` |
| What one try does | `crates/roko-cli/src/graph_task_dispatch.rs` (`impl TaskDispatcher for GraphTaskDispatcher`) |
| How a task is checked | `crates/roko-cli/src/graph_task_dispatch/verification.rs` |
| How an agent is built | `crates/roko-agent/src/provider/mod.rs` (`create_agent_for_model`) |
| How tool calls are policed | `crates/roko-agent/src/dispatcher/mod.rs`, `crates/roko-agent/src/safety/` |
| How work reaches a branch | `crates/roko-cli/src/graph_execution/batch.rs`, `delivery.rs`, `plan_verify.rs` |
| What a run leaves on disk | `crates/roko-cli/src/graph_checkpoint.rs` (types; its child modules act on them), `crates/roko-core/src/layout.rs` |

## 2. The loop, hop by hop

### 2.1 Run sizing and plan generation

**Sizing.** `cmd_run` in `crates/roko-cli/src/commands/run_cmd.rs` first decides what its input is. A path to a plan
directory runs that plan, as `roko plan run` would. A single word that names `plans/<word>` only prints the command
that would run it, so a prompt never starts a plan by accident (#278). Any other input is a prompt.
`ScopeResolver::classify_prompt_complexity` (`crates/roko-cli/src/scope_resolver.rs`) sizes the prompt with a
deterministic word-count and keyword heuristic, with no model call. `resolve_run_route` maps the size to a route:
trivial and simple prompts run as one task, at the `mechanical` and `focused` tiers. Standard and complex prompts get
a plan first, and `--plan` plans whatever the size. The run holds the workspace's runner lock
(`workspace_lock::acquire_runner_lock`) for its whole life, plan generation included. A second run cannot start in
the same workspace, while read-only commands still can.

**One task.** `run::run_prompt` (`crates/roko-cli/src/run.rs`) writes the prompt as a one-task plan,
`.roko/runs/<run_id>/tasks.toml` (never under `plans/`). The plan holds one `implementer` task whose verify steps are
the workspace's gates (`prompt_verify_steps`), and `run_prompt` runs it with `run_graph_plan_in_run`. A prompt
therefore gets exactly what a plan run gets: dispatch, failover, safety, budget, checks, checkpoints and learning.
Its Python test checks run on the base commit first. A check that already fails there is judged by the failures the
change adds, and the agent is told which tests already fail (bug-5089fb). A workspace with no gate still runs, but
its task ends `unverified`, which is never a success (bug-1410e8).

**A plan.** Every path that writes a plan calls `plan_generate::generate_plan`
(`crates/roko-cli/src/plan_generate/pipeline.rs`). That covers `roko run` when it plans, `roko plan generate` and
`regenerate`, and serve's `POST /api/plans/generate` and the MCP `plan_generate` tool (through `serve_runtime.rs`).
There is one generator so that a planner fix lands once (gap-2623b2). The planner's system prompt
and templates live in `crates/roko-cli/src/plan_generate.rs`. `generate_plan` runs five phases, each a module beside
`pipeline.rs`: `inputs` (what the planner reads), `planner_call` (the planner calls, under the spend cap),
`draft_repairs` (a reply made a plan roko can run), `candidates` (asking again, and the plan kept) and `write` (the plan
written and checked as written). After the model answers, the pipeline works through these steps:

- It repairs the TOML (`task_parser::repair_toml`).
- The `plan_generate/` submodules post-process the draft. Files the spec names become task ownership. Checks the spec
  states become verify steps. Each check is probed for whether it can run on this machine. Tasks are sized.
- It validates and scores the draft. A draft that fails is retried with an escalated model, under a spend cap
  (`[authoring] max_generation_usd`, gap-18bfa2).
- It writes `plans/<slug>/tasks.toml`, `plan.md` and any planner-written acceptance tests.

**The schema.** `TasksFile` and `TaskDef` in `crates/roko-cli/src/task_parser.rs` are the `tasks.toml` contract.
Deserialization goes through a shadow struct, `TaskDefSerde`, so aliases and defaults apply in one place.
`TASK_KEYS`, `VERIFY_KEYS` and their siblings list every key, so a misspelt key gets a near-miss suggestion.

**Validation is layered.** Each layer refuses what the next one cannot see, and every layer reports its findings as
rules of one table, `crates/roko-cli/src/plan_rules.rs` (id, severity, layer, whether it blocks a run; listed in
`docs/v3/28-CLI.md`). The first three are one check, `roko plan validate`'s per-plan check, and `plan run`, serve's
run, the editor's save and the plan loader (`runner/plan_loader.rs`) all refuse a plan on its findings that block a
run (`PlanDiagnostics::blocking`) and on no other, so they agree on what stops a plan:

- `task_parser`'s own schema and structure checks.
- `roko plan validate` (`crates/roko-cli/src/plan_validate.rs`), the `PLAN_0NN` rules.
- The execution policy (`crates/roko-cli/src/plan_policy.rs`), budgets and declared context.
- At `plan run`, the spec gate (`crates/roko-cli/src/spec_gate.rs`, decision 3201). It blocks a task when a verify
  step can never fail, when every step already passes on the base, or when its tests contradict themselves.
- The red-on-base check (`crates/roko-cli/src/spec_red_on_base.rs`). It runs each implementer task's checks twice on a
  clean checkout of the base commit, to tell which checks are red before the work starts.

**Editing a plan.** The portal and serve never edit TOML by structure: `plan_authoring::save_plan_source`
(`crates/roko-cli/src/plan_authoring.rs`) validates the whole source text and saves it byte for byte.
`roko research enhance-plan` (`crates/roko-cli/src/research.rs`) is an optional research pass over a written plan.

### 2.2 The plan run and the Graph engine

**One entry point.** Every host that runs a plan builds a `GraphPlanRunParams` and calls `run_graph_plan` or
`run_graph_plan_in_run` in `crates/roko-cli/src/graph_execution/plan_runner.rs`. The hosts are:

- `roko plan run` (`cmd_plan_run_engine` in `commands/plan.rs`);
- `roko run`, directly for a plan directory or a generated plan, and through `run_prompt` for one task;
- serve (`serve_runtime.rs`);
- the cloud worker (`worker/cloud.rs`);
- the `plan.run` and `agent.task` trigger cells (`graph_entry_cells.rs`).

`run_graph_plan_observed` wraps every run, so each of these behaves the same. It owns the run's StateHub. It writes
`.roko/state/status.json` (`runner/status_file.rs`) and the workspace event log `.roko/events.jsonl` with a per-run
index (`event_log::WorkspaceEventLog`). It publishes `DashboardEvent::RunCompleted` on every exit path, early errors
included.

**One run, one id.** A run's id is the caller's, or `graph-<uuid>`. It names `status.json`, the event log, the batch
branch and the run's records. A single plan's fresh checkpoint takes the same id, so a run's attempts and its events
never carry two unrelated ids (bug-c872f6, bug-ccc7c4). A resumed checkpoint keeps the run it recorded, and each plan
of a multi-plan set gets a run of its own.

**The run body.** `run_graph_plan_body` runs a host's parameters (`GraphPlanRunParams`, `run_params.rs`: one set of
defaults, `GraphPlanRunParams::new`) through four phases, each a module of `plan_runner` that says what it owns:

1. The setup (`plan_runner/run_setup.rs`). Load the plans: `runner::plan_loader::load_plans` takes one plan directory,
   or every plan below a plans directory except `archive/`. Pin planner-written acceptance tests outside any worktree
   (`task_accept::pin_plans`). Read FAST mode once (`fast_lane.rs`), resolve config, and arm the run's time limit,
   `[timeouts] plan_total_secs` or a FAST run's deadline (`time_limit.rs`). Check free disk space
   (`disk_admission.rs`). Start the run view. Probe the model ladder's rungs (`dispatch/rung_probe.rs`). Run the
   plan-load spec gate, which can end the run before any dispatch.
2. The services (`plan_runner/run_services.rs`): the agent factory, the learning sinks, the batch branch and
   worktrees, the conductor and the task dispatcher, built once for every plan of the run.
3. The plan-set driver (`plan_runner/plan_set_driver.rs`) schedules the plan set (`plan_set.rs`): `depends_on_plan`
   orders the plans, and plans whose file footprints overlap never run at the same time. It routes the operator's
   commands to the running plans.
4. The close (`run_close::close_run`): batch promotion, the guarded learning commit, run metrics, the summary.

**Each plan becomes a graph** (`run_one_plan`). By default `graph_checkpoint::convert_plan` calls
`roko_graph::convert::plan_to_graph`. That makes one `task-executor` node per task, one edge per `depends_on`, and
uses each task's `files` as the node's exclusive paths. Under `--worktree-per-task` (the default) every task writes
its own checkout, so `drop_exclusion_for_worktrees` clears those paths and lets such tasks run together
(gap-19e596). `--rich-topology`, which is off by default, builds five nodes per task instead (task context, compose,
executor, gate, success boundary) with `roko_graph::topology::ProductionPlanTopology`.

**The engine.** `GraphEngine` (`crates/roko-graph/src/engine.rs`) sorts the nodes topologically. It starts each node's
`Cell` (`crates/roko-graph/src/cell.rs`) as soon as the node's dependencies have settled, within the graph's
parallelism bound. Cells pass `Signal`s to each other (`crates/roko-core/src/signal.rs`). The CLI registers the
`task-executor` cell type with a factory that builds `TaskExecutorCell::live(config, dispatcher)`
(`crates/roko-graph/src/cells/task_executor.rs`). It starts the engine with `start()`, so the host can watch the run
and cancel it. Production starts refuse cells that are flagged as stubs (`allow_test_stubs` in `engine.rs`,
`is_stub` in `registry.rs`). `default_registry()` (`builtin_cells.rs`) holds the other cell types, which authored
graphs can name (`roko graph run`, `crates/roko-execution/src/authored_graph.rs`).

**The engine knows nothing about agents.** roko-graph depends only on roko-core. Live work comes in through the
`TaskDispatcher` trait, which the CLI implements as `GraphTaskDispatcher`. A registry that was not given a dispatcher
fails closed: it never reports synthetic output as work that was done.

**Retries belong to the cell.** `TaskExecutorCell` calls `TaskDispatcher::dispatch` once per try and runs the retry
loop under the task's `max_retries`. The dispatcher computes those budgets (`task_retry_budgets`). A task routed by
the model ladder gets at least `LADDER_MIN_RETRIES` (`graph_task_dispatch/ladder.rs`), which is enough tries to climb
every rung. Three kinds of error end the task at once: `RokoError::Rejected`, a `Gateway` error with
`retryable: false` (such as an exhausted budget, or no provider able to take the task), and a cancellation. A
provider error waits with backoff before its retry (`wait_before`); any other failure, such as a failed verify step,
retries at once.

**Checkpoints.** Before the engine starts, `prepare_graph_checkpoint_for_run`
(`crates/roko-cli/src/graph_checkpoint/resume.rs`) starts a fresh checkpoint or resumes the existing one. The engine's
`ActivityRecorder` appends each settled task's output to `activities.jsonl`. On resume, the `ActivityReplayer` uses
the recorded outputs instead of running those tasks again. A task that has verify steps is replayed only from a record
whose verdict passed. Section 2.7 describes the commit protocol.

### 2.3 One try of a task

`GraphTaskDispatcher` (`crates/roko-cli/src/graph_task_dispatch.rs`, with submodules in `graph_task_dispatch/`) is
the host side of `TaskDispatcher`. One dispatcher lives for the whole plan run, so it can carry what one try leaves
for the next:

- gate feedback (`retry_feedback.rs`), saved beside the checkpoint as `retry-feedback.json` so a resume sees it;
- the task's ladder standing (`ladder.rs`);
- a raised turn cap or timeout;
- the best try so far (`best_try.rs`, gap-fefdf5). When a later try passes fewer checks, the next try starts from the
  best try's files.

One call of `dispatch` is one try. It runs these steps in order:

1. **Admission.** The try waits while the run is paused (`operator_pause.rs`, decision 1206). It checks the daily
   budget, then reserves room in the plan budget (`budget.rs`). `reserve_waiting` waits while another call holds the
   rest (bug-0bc2b4). It checks the task's own budget, refuses a task whose role is disabled, and checks disk
   headroom.
2. **Checkout.** With worktrees on (section 2.6), the try gets the task's worktree from the workspace provider
   (`graph_execution/workspaces.rs`, over `WorktreeManager` in `crates/roko-cli/src/orchestrator/worktree/`), and a
   retry continues in its predecessor's checkout. Data that git does not hold gets a scratch copy instead
   (`orchestrator/scratch.rs`, 9135). With worktrees off, the try runs in the shared working tree.
3. **Attempt open.** `open_attempt` (`graph_task_dispatch/attempt.rs`) mints the durable attempt key. It writes the
   `roko.attempt_open/1` line to the run's `attempts.jsonl` before the prompt is assembled.
4. **Route and prompt.** `plan_dispatch` picks the model (`dispatch/model_routing.rs`) and assembles the prompt
   (`dispatch/prompt_builder.rs`). The retry feedback, the rung allowance (`try_allowance.rs`) and the FAST bounds
   (`fast.rs`) are applied here.
5. **Run.** `run_watched(run_bridge_with_failover(..))` runs the agent under the stall watchdog (`watchdog.rs`) and,
   when it is on, the conductor (`supervision.rs`). Provider failover happens inside the try (`failover.rs`).
6. **Settle the call.** The try classifies how the call ended, records the spend and settles the budget reservation.
   A failed call settles the attempt at once and returns a classified error.
7. **Verify.** `settle_task_verification` runs the task's checks (`verification.rs`, section 2.5).
8. **Settle and publish.** The attempt settles exactly once: `AttemptContext::settle`, or `fail_attempt` for a harness
   failure after the open line. Its `roko.verdict/1` record goes to `attempts.jsonl`, and `emit_feedback` publishes
   it to the learning sinks (section 2.8).
9. **Accept.** A passed attempt is committed and folded into the plan branch `roko/plan/<plan>` (`accept_attempt` in
   `attempt_workspace.rs`, gap-3b5361). The plan's later attempts start from that branch.

Invariants to keep:

- **The attempt opens before the prompt is assembled** (S01 §4.2). A crash then leaves an open line with no verdict.
  On resume that attempt is settled as `abandoned`, and its budget hold is charged as spent (`settle_abandoned_attempts`
  in `graph_checkpoint/abandoned.rs` and `settle_dead_holds` in `graph_checkpoint/cost.rs`, bug-b7f6a8).
- **A successful call settles only after verification**, so learners see the verified outcome, not the provider's
  claim. Learners read only the verdict's learning label.
- **Attempt ordinals are durable.** A resumed run continues from the highest ordinal in `attempts.jsonl`, so no
  attempt key is ever used twice.

**Budgets come in layers.** There is a daily ceiling and a plan budget. The plan budget hands out reservations, which
are holds that roko's own tool loop checks before each model call (`AttemptAllowance`). Then come the task's own
spend limit and the rung allowance while the task can still climb. A CLI agent runs its own loop, so roko cannot ask
before each of its calls. Instead the watchdog prices what the agent streams, and stops it once the hold cannot cover
one more message (gap-ca1c92).

**The model ladder** (`ladder.rs`, gap-460230). A task routed by `[routing.ladder]` (on by default) climbs one rung
after `FAILURES_PER_RUNG` failures the agent is blamed for, at most `MAX_ESCALATIONS` times. Provider and harness
failures never climb: failover handles them. A pinned model never moves. When a task exhausts the ladder, dispatch
logs it, and nothing splits the task automatically.

**Failover** (`failover.rs`). Within one try, a refused provider hands the call to the next candidate. A 429 with
nowhere to go waits and calls again, so a rate limit never costs a try (bug-4b6844). The Codex, Cursor and Gemini CLIs,
Hermes and an OpenClaw ACP session never run in the person's shared checkout, because roko cannot check their commands
before they run. Failover passes them over there (decision 1214, `[runner] allow_unguarded_agents_in_checkout`).

### 2.4 Agent dispatch and providers

`crates/roko-cli/src/dispatch/` covers route, compose and act for one try. `SharedAgentFactory` (`dispatch/factory.rs`)
builds the expensive parts once per run and hands them to every dispatch: provider semaphores, MCP discovery, and the
`Dispatcher` with its `ModelRouter`, `PromptAssembler` and `WarmPool`.

**Model choice** (`dispatch/model_routing.rs`) follows a fixed order:

1. `--model`: an operator pin.
2. The task's `model_hint`: the plan author's intent.
3. The model ladder (`[routing.ladder]`): the task's role and tier pick a start rung. A rung with `alternates` draws
   among its models ε-greedily and logs each model's chance of being drawn (gap-51d2ca, decision 4111).
4. The `CascadeRouter` (`crates/roko-learn/src/cascade_router.rs`), used when no pin, hint or rung applies. It masks
   out models that cannot run here and explores with probability ε.
5. The configured default.

Every choice records why it was made, so the learners can tell an operator's intent from their own picks. The planner
uses `[authoring] planner_model` unless the request names a model. Every command outside a plan run (chat, the
one-task `roko run`, `roko research` and the agent calls that write plans) picks its model with
`model_selection::resolve_effective_model` (`crates/roko-cli/src/model_selection.rs`): `--model`, then the role's
`[agent.roles.<role>] model`, then `[agent] default_model`.

**Prompt assembly.** `PromptAssembler::assemble` (`dispatch/prompt_builder.rs`) builds a `RoleSystemPromptSpec`
(`crates/roko-compose/src/role_prompts.rs`). The spec drives roko-compose's `SystemPromptBuilder`
(`system_prompt_builder.rs`), then `PromptComposer` (`prompt.rs`) for the token budget, then `dynamic_placement`
(`attention.rs`). On top of roko-compose, the assembler adds what the plan path needs:

- the task's context;
- knowledge read from the roko-neuro store (`roko_neuro::KnowledgeStore`);
- playbooks;
- error patterns keyed to the task's verify commands;
- retry feedback;
- a prompt cache and a per-section bandit.

When the prompt is over budget, sections are dropped in a fixed priority order, and the dropped sections are listed
in the prompt's diagnostics. `SystemPromptBuilder::build` normalizes its output (`normalize_for_caching`) so that it
stays byte-stable for provider prompt caching. The role's identity, the prompt's first layer, comes from
`crates/roko-compose/src/role_identity.rs` (`role_identity_for`).

**Act.** `ProviderDispatcher` (`crates/roko-cli/src/dispatch/provider.rs`) builds the agent with roko-agent's one
constructor, `create_agent_for_model` (`crates/roko-agent/src/provider/mod.rs`). That function:

- resolves the model key to a provider profile from config;
- picks the provider's static adapter (`adapter_for_kind`; the kinds are `ProviderKind` in
  `crates/roko-core/src/agent.rs`);
- applies the role's safety layer, timeouts and credential scrub;
- wraps the agent in the immune boundary (`immune_boundary.rs`).

A model key that no provider resolves fails here. It used to fall back to running `cat`, which echoed the prompt back
as an answer (gap-fd44df).

**Two families of agent.**

- **Opaque harnesses.** The CLI and ACP agents (Claude CLI, Codex CLI, Gemini CLI, Cursor CLI, Hermes, OpenClaw) run
  their own tool loop. roko sees their event stream, bounds their turns with a native flag or by counting tool calls,
  and prices what they stream. It cannot run its own tools inside them. roko spawns them in their own process group,
  with a credential scrub (`crates/roko-agent/src/process/`).
- **In-process tool loops.** For the HTTP APIs (Anthropic, OpenAI-compatible, Cerebras, the Gemini API), roko drives
  the conversation with `ToolLoop` (`crates/roko-agent/src/tool_loop/`). Every tool call goes through `ToolDispatcher`
  (`crates/roko-agent/src/dispatcher/mod.rs`) and its safety layer (section 3.1). Only these adapters report
  `supports_local_tool_runtime() == true`.

Agents reach roko's built-in tools through roko-std (`roko_std::tool::handler_for`) and MCP tools through roko-agent's
MCP client (`crates/roko-agent/src/mcp/`). MCP tools are named `<server>.<tool>` (`MCP_TOOL_SEPARATOR`).

### 2.5 Verification

A task is verified in roko-cli, by `GraphTaskDispatcher::settle_task_verification` in
`crates/roko-cli/src/graph_task_dispatch/verification.rs`. roko-gate (`crates/roko-gate/`) supplies the pieces it uses:
the gate types (`ShellGate` and the others implement the kernel `Verify` trait), failure classification, diff and
gaming analysis, and the audit lottery.

The order:

1. **Pre-verify screen** (`red_flags.rs`). The provider may report a try as successful, but the try is rejected
   before any step runs when:
   - its output ran away;
   - its product (a reviewer's verdict, a planner's plan) is empty or malformed;
   - its role's post-dispatch safety check blocks it: a secret in the output, a changed path outside the tree, or a
     write by a role that may not write;
   - it tampered with what checks it (`roko_gate::attempt_diff`): a weakened or deleted test, or an edited verify
     script, `tasks.toml` or gate config;
   - an implementer changed nothing.
2. **The task's own `[[task.verify]]` steps, then the workspace rungs** that the task's work domain selects
   (`task_rungs`; `pack_rungs.rs`). A task with no domain, or a `code` task with no `code` pack, faces
   `[[gates.rungs]]`. A task of another domain faces `[gates.packs.<domain>]`, or only its own steps when that
   domain has no pack, so it ends unverified rather than running cargo on a brief. A plan opts out of workspace
   rungs with `[meta] workspace_rungs = false`. Each step:
   - runs as a `ShellGate` (`bash -c`, `crates/roko-gate/src/shell.rs`) in the check environment (section 3.1),
     fail-fast, under a compile lock (`verify_step_locked`);
   - when it fails while sibling tasks in the same tree are still mid-try, is re-run once after they finish
     (`sibling_settle.rs`);
   - when its failure also fails on the plan run's start commit, does not count against the try
     (`baseline_verify.rs`, gap-161be1).
3. **Rungs of other kinds** in the pack (citations, judge, schema; `check_kind_rungs` in `pack_rungs.rs`) run once the
   steps pass.
4. **Recovery.** After a failed step comes one auto-fix and a re-run (`runner::gate_dispatch::attempt_auto_fix`,
   with the project's own fixer: `cargo fix` or `cargo clippy --fix`, `eslint --fix`, `gofmt`, `ruff`; never under
   FAST, `fast.rs`). Then the best checked tree is restored and re-run.
5. **Last checks.** An optional LLM judge (gap-85f102), verify-depth checks, and gate learning.

**Verdicts** are `TaskGateVerdict` (`crates/roko-graph/src/cells/task_executor.rs`):

- `Passed`.
- `PassedWithPreexistingFailures`.
- `AlreadySatisfied`: the steps pass on a tree the try left unchanged (gap-9eb1e1).
- `Unverified`: the task has no verify step, or it passed but the gaming screen flagged it (find-2ba86d).
- `ForcedAccept`: never a pass.

Acceptance follows the verdicts a completed task replays (passed, unverified); a forced accept is never accepted. A
run whose plans ended `unverified` reports `unverified`, and that is not a success (bug-db89d4).

**The seven-rung gate ladder is not the default verifier.** roko-gate's rung pipeline (`rung_dispatch`: compile,
lint, test, symbol, generated tests, property tests, judge and integration) runs only through `ProductionGateService`
(`crates/roko-gate/src/production_service.rs`). Two paths reach it: the `plan.gate` cells of
`roko plan run --rich-topology` (`plan_cell_resources` in `plan_runner.rs`), and the deep audit's re-runs
(`crates/roko-cli/src/audit/rerun.rs`, decision 7102). A default plan run never runs it.

**Deep audits** (`crates/roko-cli/src/audit/`, S05 §4.3) re-check a random draw of green attempts away from the agent,
in a worktree of the audit vault. The selection is in `graph_task_dispatch/audit_select.rs`, and the lottery and
ledger are in `roko_gate::audit`. Each audit runs the task's checks several times (`RUNS` in `audit/rerun.rs`), writes
a hidden suite with a model of another family, makes mutants, and asks a cross-family review. `roko audit` reads the
results.

### 2.6 Delivery

Nothing in a plan run checks out, merges or commits in the operator's checkout (gap-4ec59f). The setting
`[runner] worktree_per_task` is on by default (`crates/roko-core/src/config/schema.rs`). `--worktree-per-task` and
`--no-worktree-per-task` override it per run. A workdir that is not the top level of a git checkout with a commit
falls back to the shared tree (`batch::resolve_worktree_per_task`). With worktrees on:

1. Each try runs in its own worktree. A passed try is committed and folded into its plan's branch, `roko/plan/<plan>`
   (gap-3b5361).
2. A run has one batch branch, `roko/work/<slug>` (gap-b67fdd). It starts at the operator's `HEAD`, and every plan's
   tries start from it.
3. When every task of a plan has passed, `deliver_plan_to_batch` (`plan_runner.rs`) hands the plan to the delivery
   service (`graph_execution/batch.rs`, `delivery.rs`). The service computes the merge of the plan branch into the
   batch with git plumbing. It runs the plan's whole-plan check (`[meta] verify`, `plan_verify.rs`, gap-60233f) on
   that merge in the repository's regression checkout. Only once the check passed does it move the batch to the
   merge, by compare-and-swap (bug-700d7c). Deliveries run one at a time, because the batch has one tip. Delivery
   never pushes.
4. A failed whole-plan check is handed back to the tasks whose files or tests it names, as one more try that one of
   them leads, and then the plan is checked again. A plan's check is handed back at most `MAX_HANDBACKS` times
   (`plan_handback.rs`, find-5bcba7).
5. The run's summary says how to take the batch. `--promote <branch>` merges the batch into that branch and tags the
   run `roko/run/<run-id>`.
6. A run that dies mid-way resumes on the batch it had (bug-f6d1a3). Each plan's checkpoint names the run's batch
   (`roko.batch@1`) before the plan's work starts, and each step its delivery takes is in the checkpoint
   (`roko.delivery@1`) before the next one starts (`DeliveryJournal` in `delivery.rs`). A run that does not start
   its plans over (`--fresh`) continues that batch, and continues the delivery at its first unproved step: a check
   the crash cut short runs again, a checked merge the batch already moved to is not checked again. A run that fails
   before its close removes the batch branch it made when it left no work there, and never one it continued. The
   attempt checkouts a later run set aside are removed once nothing touched them for `[resources]
   worktree_max_age_secs`, clean ones only, each branch kept when it holds work no other branch has.

A plan without `[meta] verify` in a Cargo workspace checks formatting, lints and tests over the crates it affects:
the crates its tasks write, and every workspace crate that depends on them. That default never runs
`cargo test --workspace`. Other kinds of project get no default (`plan_verify.rs`). Without worktrees,
`check_plan_in_place` runs the same whole-plan check in the shared tree.

### 2.7 Persistence: the files under `.roko/`

**The checkpoint commit protocol** (`GraphCheckpointManifest` in `crates/roko-cli/src/graph_checkpoint.rs`,
gap-dc1d16). `checkpoint.json` is a plan's only commit point. A durable change to the Activity log first appends and
syncs its record. Then it writes the manifest, which names the next generation together with the length and BLAKE3 of
the log's committed prefix and the plan's cost (spend, reservation, holds and raised ceiling), which the manifest alone
holds (schema v5). A crash between the two leaves the change uncommitted. A resume uses exactly the committed
generation. It sets aside bytes past the committed prefix, and it fails closed when committed bytes changed. It never
rewrites committed bytes: it refuses a bad record by its line number instead. Manifests from older schema versions
resume too: v2 and v3 as generation 0 with the cost their `costs.json` holds, v4 with the raised ceiling of its
`costs.json`. Any other version fails closed.

**Crash recovery.** On resume, the budget holds of attempts that a dead process left in flight are charged as spent.
Attempts that have an open line but no verdict get an `abandoned` verdict (bug-b7f6a8). A forced exit marks running
checkpoints `interrupted` through their open commit point (bug-4641e3).

| Path | Written by | Holds |
|---|---|---|
| `.roko/state/graph/<plan>/checkpoint.json`, `activities.jsonl` | `graph_checkpoint.rs`, roko-graph's `ActivityRecorder` | The manifest with the plan's cost, and settled task outputs (a checkpoint before schema v5 also has a `costs.json`) |
| `.roko/state/graph/<plan>/retry-feedback.json` | `graph_task_dispatch/retry_feedback.rs` | Feedback and ladder standing for the next try |
| `.roko/runs/<run>/attempts.jsonl` | roko-learn `telemetry::TelemetryWriter` | One open line and one settled verdict per attempt |
| `.roko/runs/<run>/manifest.json`, `census.json` | `graph_execution/run_manifest.rs` | Harness build, redacted config fingerprint, price snapshot, invocations; which learning components the run had |
| `.roko/runs/<run>/tasks.toml` | `run.rs` | The one-task plan of `roko run` |
| `.roko/events.jsonl`, `.roko/events-by-run/` | `event_log::WorkspaceEventLog`, `roko_fs::run_index` | The run's dashboard events, and a per-run index (named by the run id's SHA-256) that serve reads |
| `.roko/state/status.json` | `runner/status_file.rs` | The live run, for `roko status` |
| `.roko/episodes.jsonl` | `runtime_feedback::EpisodeSink` | One episode per settled attempt |
| `.roko/learn/` | roko-learn stores, the feedback sinks | `cascade-router.json`, `gate-thresholds.json`, `efficiency.jsonl`, `costs.jsonl`, `run-metrics.jsonl`, `error-patterns.json`, `playbooks/`, and more |
| `.roko/neuro/knowledge.jsonl` | roko-neuro, `VerifiedKnowledgeSink` | Durable knowledge |
| `.roko/tool_audit.jsonl`, `.roko/traces/` | roko-fs `ToolAuditLog`, `FsObservabilitySinks` (attached by `attach_tool_observability`) | Scrubbed audit lines and traces of roko's own tool calls |
| `.roko/state/effect-holds/<run>/`, `.roko/state/effects.jsonl` | `safety/effects.rs`, `crates/roko-cli/src/effects_apply.rs` | Held outbound tool calls, and the decisions on them |
| `.roko/immune/tool-controls.json` | roko-agent `tool_immune.rs` | Durable per-tool controls |
| `.roko/signals.jsonl` | roko-fs `FileSubstrate`, opened by roko serve | The kernel signal log. Plan runs do not write it; `roko status` and `roko replay` read it |
| `.roko/runtime/` | `workspace_lock.rs`, `serve_lifecycle.rs`, `state_hub_ipc.rs` | `roko.lock`, `roko.runner.lock`, `serve.json`, `hub.sock` |
| `.roko/roko.log.<date>` | the binary's tracing (`main.rs`, `file_log.rs`) | Logs, one file a day, opened on the first line logged; the newest 14 are kept. They reach stderr only with `-v`, `ROKO_LOG` or `RUST_LOG` |

`RokoLayout` (`crates/roko-core/src/layout.rs`, re-exported as `roko_fs::layout`) is the catalogue of these paths. Plan state is not kept in `tasks.toml`.
`roko plan status` (its text and its `--json`) and `roko plan list` read the checkpoint, so a failed task reads as
failed whatever `tasks.toml` says (`overlay_graph_checkpoint_status` in `crates/roko-cli/src/plan.rs`,
`plan_status_view.rs`).

### 2.8 Feedback and learning

There is no single learning-loop object on a Graph run. Learning is fed in two ways.

1. **The feedback facade.** `build_graph_feedback_facade` (`plan_runner.rs`) registers `FeedbackSink`s from
   `crates/roko-cli/src/runtime_feedback/` on a `FeedbackFacade`. The facade fans every `FeedbackEvent`
   (`AttemptSettled`, `TaskVerified`, `GateOutcome`, `PlanCompleted` and the rest) out to the sinks in order, and it
   contains each sink's errors. A default run registers these sinks:
   - episodes (`.roko/episodes.jsonl`);
   - hindsight, which reads back the failed episode the episode sink just wrote, so it must come after it;
   - verified knowledge (`.roko/neuro/`);
   - verified playbooks (`.roko/learn/playbooks/`);
   - error patterns;
   - routing observations for the cascade router;
   - the self-model's outcome sink (M3) and the homeostasis sink (M1);
   - the daimon sink, when affect is on. It is the only sink that hears a plan's completion (q-6b7cca, gap-a960a1).
2. **Direct calls from dispatch.** Per-attempt code in `graph_task_dispatch/` writes some roko-learn stores itself:
   gate thresholds (`gate_learning.rs`), the decision log (`decision_log.rs`), the self-model forecast
   (`self_model.rs`), prompt experiments (`prompt_experiment.rs`), T0 reflex credit (`reflex_credit.rs`), and the
   efficiency and cost rows.

roko-learn (`crates/roko-learn/`) is a library of stores and models, not a runtime. It holds the cascade router,
provider health, playbooks, the self-model, the loop auditor, run metrics, telemetry records and more. The
`CascadeRouter` learns from the routing observations of settled attempts.

**Shared stores are merged under a lock.** roko serve and a plan run can share a workspace. So the shared
`.roko/learn/` JSON stores (the cascade router, provider health, gate thresholds, the section bandit) are written
through `roko_fs::with_locked_json_transaction` (`crates/roko-fs/src/atomic.rs`), a locked read-merge-write. A plain
load-then-save would lose the other process's update (bug-9c88ac, bug-605a8a).

**A frozen run** (`[learning] frozen`, decision 2218) registers no learning sink. It writes its episodes to its own
`.roko/runs/<run>/episodes.jsonl`, which no later run reads (gap-127263). Telemetry stays on.

**What is live, what is in shadow, and what is not wired:**

- **Live by default:** episodes, hindsight, knowledge and playbooks from gate-verified attempts, error patterns,
  cascade-router observations, gate thresholds, telemetry and run metrics.
- **Shadow by default:**
  - the self-model, M3 (`[self_model] mode`, `crates/roko-core/src/config/self_model.rs`). It forecasts and records
    every routed attempt but never changes the route;
  - the ultrastable controller, M1 (`[homeostasis] mode`, `crates/roko-core/src/config/homeostasis.rs`);
  - the loop auditor, M2, which only flags: `[learning.audit] enforce` is off
    (`crates/roko-core/src/config/learning.rs`).
- **Off or held:**
  - affect (`[daimon] enabled`), held by Will under dec-e70592;
  - dreams (offline consolidation), which run only when asked (`roko knowledge dream run`); nothing starts one when a
    plan completes. A dream writes only what its review model distilled, and prompts keep a dream's knowledge out
    until a run's lesson confirms it (L-dream's default policy, bug-7e0556); it saves no playbook (bug-d97983);
  - the conductor's `Nudge` and `ForceAdvance` interventions (gap-ebd656, held).
- **Not on the plan path:** roko-learn's `LearningRuntime` (`crates/roko-learn/src/runtime_feedback/mod.rs`),
  the capture path's recorder. Capture episodes reach it from `roko research`, `roko plan generate`, agent exec and
  `roko bench`; no check settles a capture, so it records the episode, the records derived from it and its cost, and
  trains nothing. Every other model call outside a Graph run records its call without the router too: roko's chat
  (plain `roko`), ACP prompts, the vision loop, `roko bench`'s calls and roko serve's model calls, template
  dispatches and external feedback. Learned state (the cascade router, the prompt experiments, playbooks and the
  other stores a verified attempt trains) is the Graph path's alone (find-e6f156, find-c4e0f8): an ACP prompt draws
  no prompt-experiment arm, and roko serve settles no trial. roko-learn's crate doc names each store's writer.
  Shared stores are still merged under a lock, since roko serve and a plan run can share a workspace.

The loop census (`crates/roko-learn/src/loop_audit/census.rs`, with its `loops.toml`) is roko's own description of
which loops exist and which state files they read. Keep it in step when you add or remove a loop.

## 3. Cross-cutting concerns

### 3.1 Safety, and why it fails closed

roko runs code that models write, using tools that act on the person's machine. One rule holds throughout: when a
policy is missing or unknown, or a command cannot be checked, the action is refused.

**Two enforcement worlds.**

- **In-process tool loops** send every tool call through `ToolDispatcher::dispatch`
  (`crates/roko-agent/src/dispatcher/mod.rs`). The checks run in this order:
  1. argument schema validation;
  2. registry lookup: an unregistered name is an unknown tool and is refused;
  3. the effective timeout;
  4. the role's tool policy (`EffectiveToolPolicy`, `safety/tool_policy.rs`), the one answer to whether this role
     may run this tool: the names its contract forbids or allows, the task's `allowed_tools` and `denied_tools`,
     the role's `tools` globs from `roko.toml`, and the capabilities the tool needs. A tool that is not one of
     roko-std's own, an MCP server's or a plugin's, needs what the role's profile grants;
  5. extension hooks and production hooks;
  6. the role's `SafetyLayer` (`check_pre_execution_with_def`): sandbox level, rate limits, the shell policy
     (below), network, path, budget, the contract's invariants and governance;
  7. the durable immune controls (`check_tool_control`);
  8. the outbound-effect policy;
  9. the handler itself, under its timeout;
  10. the result: bounded, scrubbed of secrets, screened by the immune boundary, and recorded in one audit line.
- **CLI agents** run their own tools. roko reaches them in two ways. One is the Claude CLI's PreToolUse hooks,
  written into `--settings` by `claude_cli_agent.rs`: each runs the roko binary that spawned the agent
  (`roko hook pre-tool-use`, `claude_cli_agent/hook.rs`) on every Bash and file-tool call, and, under a contract, on
  every MCP tool call, which it holds to the contract with the same `EffectiveToolPolicy` the dispatcher asks; it
  blocks the call unless roko lets it run. The other is each CLI's own permission settings: the Claude CLI's tool
  flags, and the Gemini CLI's allowlist of built-in tools, which roko writes into the run's own system settings
  (`provider/gemini_cli.rs`). The CLIs whose commands roko cannot check before they run are kept out of the person's
  shared checkout (decision 1214, section 2.3).

**One shell policy.** An agent's shell command gets one verdict whichever provider runs it. The rules are written
once, in `crates/roko-std/src/tool/builtin/sandbox/shell.rs` (`check_shell_command`), which walks the command's words
as the shell runs them: recursive deletes (`rm -r`, `find -delete`, `rm` run by `xargs`), git commands that discard
work, move branches or push, `sudo` and its kind, a shell running what `curl` fetched, disks, `roko safety release`,
and reads of key files, secret-holding configs and the audit vault. Every path applies it: the `SafetyLayer` and
roko-std's `bash` tool, which ACP sessions run too, the Codex broker, and the Claude CLI hook.
`crates/roko-agent/src/safety/shell_policy_cases.txt` is the table of commands each path is tested on (gap-90a7b3;
before it, a Python hook and a substring denylist each refused what the other let through).

**What fails closed, concretely:**

- `SafetyLayer::with_defaults` (`crates/roko-agent/src/safety/mod.rs`) holds the restricted contract, which denies
  every tool, until a role or a contract grants tools.
- Role contracts are compiled in: `include_str!` of `safety/contracts/<role>.yaml`, written as the JSON subset of
  YAML so they parse without a YAML dependency (`safety/contract.rs`). They name no tools: a contract takes the
  tools its role may not run from roko-std's role profile when it loads (`roko_std::denied_tools_for_role`), the one
  place a role's restrictions are written. A role with no bundled contract gets `AgentContract::restricted`: no
  tools, no network, and small token and cost caps (`SafetyLayer::contract_for_role`). The one exception: if
  `roko.toml` gives that role an explicit `tools` list, that list binds instead.
- An MCP or plugin tool on a known role runs only with the capabilities the role's profile grants, so a role that
  may not edit files may not edit them through an MCP server either (`EffectiveToolPolicy`; the table test
  `effective_tool_policy_table` pins what each role may run).
- The network is the researcher's alone on every provider (`role_network`): roko's tool loop grants it to no other
  role, the CLI adapters switch their CLI's web tools off for the rest, a model that searches the web on its
  provider's side (Perplexity's, Sonar elsewhere, OpenAI's search models) is refused for them, and the Gemini API
  grounds in Google Search for the researcher alone (`crates/roko-agent/src/provider/contract_support.rs`,
  bug-1c8d6f, bug-cf376b).
- An MCP tool that does not describe itself counts as an outbound effect (`safety/effects.rs`).
- In the engine and checkpoints: a graph registry without a dispatcher refuses to report work. A checkpoint whose
  committed bytes changed refuses to resume. An unknown checkpoint schema fails closed. A task with verify steps is
  replayed only from a passing record.

**Secrets stay out of child processes.** `crates/roko-core/src/child_env.rs` defines the environments roko gives its
children.

- *Check commands* (verify steps, rungs, whole-plan and audit checks; `apply_check_env`) start from an empty
  environment with an allowlist, and drop credential-looking names, URLs with credentials and names loaded from a
  `.env` file. They also get an empty `GH_CONFIG_DIR`, so `gh` cannot act as the person (bug-3c4600). They never
  inherit a `CARGO_TARGET_DIR` outside their own checkout (bug-be2a53). They drop cargo-llvm-cov's rustc wrapper
  (bug-62b77a).
- *Provider CLIs and MCP servers* keep their environment, minus every credential they do not own (`CredentialScrub`).
  git's environment config (`GIT_CONFIG_COUNT` and its `GIT_CONFIG_KEY_<i>`/`GIT_CONFIG_VALUE_<i>` entries) reaches
  them whole, less the entries that carry a credential, because git refuses to run on a count whose entries are not
  all there (bug-adf799).
- What looks like a credential is one rule (`is_secret_env_name`, `is_secret_env_value`, `is_secret_config_key`),
  which the log scrubber and the config loader apply too (bug-751680). A proxy variable keeps its URL: a child needs
  it to reach the network.
- *Key files* are refused by the built-in file tools (`crates/roko-std/src/tool/builtin/sandbox.rs`), the shell
  policy, and the Claude CLI hook's file check, all with the same Rust rules. The key files are `.roko/.env`,
  `~/.roko/.env`, and a config file that holds secrets. Their test corpus is
  `crates/roko-std/src/tool/builtin/sandbox/secret_read_cases.txt`.

**Immune controls.** A suspicious tool result can activate a durable control on that tool, kept in
`.roko/immune/tool-controls.json` (`crates/roko-agent/src/tool_immune.rs`). `check_tool_control` reads that ledger in
a transaction before every handler runs, and refuses the call when the ledger cannot be read. Only a person lifts a
control, with `roko safety release`. The shell policy refuses that command to agents (find-d05b5e),
and the command exits 1 under the variables roko sets on its agents and checks
(`crates/roko-cli/src/commands/safety.rs`).

**Outbound effects** (decisions 9107, 9130, 9131; `safety/effects.rs`). An effect is a tool call that sends, posts,
pays or changes a remote system. Each run's contract says whether to allow, deny or stage such calls. A staged call is
written as an `EffectHold` and applied later, once, on a person's approval (`crates/roko-cli/src/effects_apply.rs`,
`roko effects`). Runs started by a chat host stage them whatever the plan says (`outbound_floor` in `plan_runner.rs`).
This covers the in-process tool loops only: a CLI agent's own tools could be held only through an MCP proxy.

**What is not enforced.** There is no OS sandbox. `SandboxLevel` is permission filtering inside the process, and bash
has no path confinement at the policy layer (gap-8f8544). The shell policy reads the words a command shows: a script
file, a variable or an encoded command can still hide what it runs. File tools are confined to
the worktree, and the safety layer's path check (`safety/path.rs`) canonicalizes their paths, so a live symlink that
leads out of the worktree is caught.

### 3.2 Process supervision, cancellation and control

**Agent processes.** Each agent is spawned in its own process group (`crates/roko-agent/src/process/group.rs`), with
kill-on-drop, resource limits (`limits.rs`), the credential scrub (`env.rs`), and an agent marker (`ROKO_AGENT_ID`). A
disk-persisted PID registry keyed by workspace (`registry.rs`) lets roko find orphans after a crash. Stopping an agent
escalates from closing stdin to SIGTERM to SIGKILL (`kill.rs`). Kernel start fingerprints tell a live process from a
recycled PID, so roko never signals the wrong process (`identity.rs`).

**Per try.**

- The stall watchdog (`graph_task_dispatch/watchdog.rs`) warns after `[conductor] silence_timeout_secs` of silence and
  cancels the call after `task_stall_secs`. The task's `timeout_secs` stays the outer bound.
- The conductor (roko-conductor's `React` watchers, fed by `graph_task_dispatch/supervision.rs`) can restart an attempt
  or stop the run. Its ring is fed with an attempt's start, its live messages and tool calls, and its task's settled
  verify runs (gate verdict and compile diagnostic), and it keeps only watchers those signals can fire
  (`every_conductor_watcher_can_fire_on_a_graph_run`). What it finds in a task's verify runs is published as advice
  and cancels nothing. `[conductor] supervise = false` turns the conductor off.

**Signals.** A CLI plan run claims SIGINT, SIGTERM and SIGHUP for its lifetime (`install_plan_run_signal_handlers` in
`plan_runner.rs`; `cli_signals.rs`).

- The first signal cancels the graph and sends SIGTERM to in-flight agents. From then on no try launches an agent:
  it checks before it is admitted, once its checkout is ready and before each provider call
  (`GraphTaskDispatcher::stopped_before_launch`), and an agent that started just as the stop came gets its SIGTERM
  on the next tick of the drain (`AgentStops` in `plan_runner.rs`, spec-3cb55d). Running checkpoints are finalized
  as `interrupted`. Agents that ignored SIGTERM are killed once the graph has ended.
- A second signal, or `FORCED_EXIT_GRACE` after the first, forces the exit from a plain thread, so a wedged async
  runtime cannot hang it. The forced exit sends SIGKILL to every descendant and marks the checkpoints the process
  has open `interrupted` through their commit points (bug-4641e3, `mark_open_checkpoints_interrupted` in
  `graph_checkpoint/abandoned.rs`). A stop the run's time limit asks for gets the same grace (find-493ee1).
- Exit codes come from `PlanRunInterrupt::exit_code`: 130, 143 or 129.

Library callers such as serve keep their own signal handling. They stop a run through its interrupt handle
(`GraphPlanRunParams::interrupt`), or through a cancellation token for a prompt run (`PromptRun::cancel` in `run.rs`).

**Control.** These all become `ExecutionCommand`s (`crates/roko-cli/src/execution_control.rs`): TUI keys,
`roko plan pause`, `resume`, `cancel`, `retry` and `budget raise`, `roko inject`, and serve's pause and resume. All
but the TUI's reach the run through its control socket (`crates/roko-cli/src/inject/transport.rs`), which answers
each with the run's acknowledgement; serve sends its pause and resume the same way, through
`CliRuntime::send_run_control`. `route_execution_commands` (`plan_runner.rs`) applies them to the running plans. A command it cannot carry out is
rejected with its reason, never acknowledged and then dropped. Pause is a flag that every task's `CellContext`
carries. While it is set, no plan and no attempt starts, a retry included, and running attempts finish
(`operator_pause.rs`, decision 1206).

**roko-runtime** (`crates/roko-runtime/`) holds generic primitives with no domain types: the event bus, cancellation,
the StateHub (`state_hub.rs`), and the `ProcessSupervisor` (`process.rs`) that roko serve uses for the agent sidecars
it starts (`crates/roko-serve/src/state.rs`).

### 3.3 Configuration

- **One loader for every binary:** `load_config_unified` in `crates/roko-core/src/config/loader.rs`. Precedence,
  highest first:
  1. named environment overrides (`ROKO_MODEL`, `ROKO_BUDGET_USD`, and so on);
  2. the file `ROKO_CONFIG` names;
  3. the project's `roko.toml`, found by walking up from the workdir;
  4. the global `~/.roko/config.toml`, whose providers, models and agent defaults are merged in;
  5. `RokoConfig::default()`.

  `ROKO__SECTION__FIELD` variables override any key. Loading an older file runs its schema migrations in place, and
  removed keys are dropped with a diagnostic (`removed_config_key_reason`).
- **Schema.** `RokoConfig` (`crates/roko-core/src/config/schema.rs`), with one file per section in
  `crates/roko-core/src/config/`.
- **Keys.** Provider keys live in `~/.roko/.env` and `<workdir>/.roko/.env`. roko loads them into its own environment
  at startup and keeps them out of children (section 3.1). `roko config set` writes the global file unless given
  `--project`.
- **Variables.** `roko config env` prints the variable registry (`config/env_registry.rs`). The registry documents
  variables; nothing enforces that every read is in it.
- **Fingerprint.** A run manifest records the config by its fingerprint (`config/fingerprint.rs`): `b3:` plus the
  BLAKE3 of the RFC 8785 canonical JSON of the secret-redacted config. Two machines with different keys and the same
  settings share a fingerprint. Golden vectors in `config_fingerprint_golden.json` keep other implementations in step.

### 3.4 Surfaces and the contracts they keep

| Surface | Entry | Notes |
|---|---|---|
| CLI | `crates/roko-cli/src/main.rs` (`Cli`, `Command`, one dispatch `match`); handlers in `src/commands/` | A removed command or flag is a usage error (`removed_commands_and_flags_are_usage_errors`); `roko --help` lists the commands by `COMMAND_GROUPS`. Anything a user must see is printed, not logged. Bare `roko` on a terminal starts the chat REPL (`unified.rs`) |
| Run view | `crates/roko-cli/src/graph_execution/run_view.rs` | What `roko run` and `roko plan run` draw on a terminal, from the run's dashboard events. The summary goes to stdout |
| Dashboard | `roko dashboard` (`commands/dashboard.rs`, `src/tui/`) | Mirrors a running plan through `.roko/runtime/hub.sock` (`state_hub_ipc.rs`), or rebuilds state from `.roko/events.jsonl` |
| HTTP control plane | `roko serve`, `crates/roko-serve/` (`routes::build_router`) | REST, SSE and WebSocket, on :6677 by default. Embeds the portal |
| MCP for chat hosts | `POST /mcp`, `crates/roko-serve/src/routes/mcp.rs` | Streamable HTTP: one JSON reply per request, no SSE (9114) |
| ACP for editors | `roko acp`, `crates/roko-acp/` | JSON-RPC over stdio |
| Agent sidecar | `roko agent serve`, `crates/roko-agent-server/` | An HTTP sidecar for one agent |
| MCP servers | `crates/roko-mcp-code/`, `crates/roko-mcp-github/`, over `crates/roko-mcp-stdio/` | Code-intelligence and GitHub tools for agents |

**How serve is built.**

- **Router and auth.** `build_router` (`routes/mod.rs`) nests the route modules under `/api`. With auth on, each
  route gets three layers: `require_api_key` (API key, JWT, agent token or session cookie), `require_scope` (the scope
  the request's row of `ROUTE_GUARDS` names), and `require_route_permission` (the RBAC permission of the same row).
  `ROUTE_GUARDS` (`routes/route_guard.rs`) is the one table of what each route needs, and an unlisted write fails
  closed. `scrub_secrets` redacts tokens in every `/api` and `/mcp` JSON reply.
- **No dependency on the CLI.** serve defines the `CliRuntime` trait (`crates/roko-serve/src/runtime.rs`), and roko-cli
  implements it (`RokoCliRuntime`, `crates/roko-cli/src/serve_runtime.rs`). Through it serve runs and generates plans,
  reads checkpoints and decides effects with the CLI's code, while staying below the CLI in the crate graph.
- **Runs.** `POST /api/run` starts a prompt run (`run_prompt`), and `POST /api/plans/{id}/execute` starts a plan run.
  One plan run is live at a time, with up to `PLAN_RUN_QUEUE_CAPACITY` queued behind it (decision 9105,
  `crates/roko-serve/src/state.rs`). Every run route reports a `RunState`: `succeeded`, `failed`, `unverified`,
  `cancelled` or `interrupted`. Only `succeeded` is a success.
- **Events.** A plan run publishes `DashboardEvent`s on its StateHub (`crates/roko-runtime/src/state_hub.rs`). The hub
  keeps a watch channel of the folded `DashboardSnapshot` and a broadcast channel of events with a replay ring.
  `GET /api/events` streams those events as SSE (`routes/sse.rs`). serve's REST handlers publish `ServerEvent`s, and
  the two event kinds are bridged both ways. serve's hub also keeps `.roko/events.jsonl`, written by a thread of its
  own (`event_log.rs`), so a publish never waits for the disk. `/api/events` and `/ws` hand a new client the replay
  and the live stream from one point of their bus, so nothing published meanwhile is lost.
- **Run observability.** `routes/runs.rs` reads the per-run indexes in `.roko/events-by-run/`, never the global logs on
  a request path, and within explicit size bounds. Handlers that read or write files do it on tokio's blocking pool
  (`routes/blocking.rs`), not on the workers that serve every request.
- **Portal.** The portal (`apps/portal/`) is a static Next.js export that serve embeds
  (`crates/roko-serve/src/embedded.rs`). On load, `lib/bootstrap.ts` trades a `#token=` fragment for a session cookie,
  reads `GET /api/statehub/snapshot`, then follows `GET /api/events`. It folds the events in TypeScript
  (`lib/runState/`, a table from event type to reducer) the way the server folds them (`DashboardSnapshot::apply`
  in `crates/roko-core/src/dashboard_snapshot.rs`). A fix to one fold usually needs the other.
- **No inference gateway.** Agents call their providers through roko-agent's adapters. The roko-gateway library, a
  central pipeline for model calls that no run went through, lost its one host when serve's gateway routes were
  removed (find-83dd18) and was deleted (find-a84e5a); `docs/v3/20-GATEWAY.md` keeps its design.

**ACP is its own path.** roko-acp (`crates/roko-acp/`) answers an editor's prompt in `handle_session_prompt`
(`bridge_events/mod.rs`). It does not use the Graph engine. It dispatches a single agent with provider failover, or
runs its own workflow pipeline (`runner.rs`), whose checks are the workspace's required `[[gates.rungs]]` (Cargo's
compile, test and clippy gates in a Cargo workspace that declares none). It builds its own provider health registry
and rate limiter (`session.rs`), and has its own learning writes; its file, search, shell and fetch tools are
roko-std's, run by roko-std's handlers. Its system prompt comes from the same constructor as a plan task's,
`RoleSystemPromptSpec`, for the editor surface (`AcpSession::build_system_prompt`; roko's chat, plain `roko`, uses the
chat surface): the identity is the editor one for the role of the session's mode, and the sections are not capped per
role.

**Contracts that must stay compatible.** Other programs depend on these:

- **The Hermes plugin's MCP tools.** The plugin lives in a separate repository, `hermes-plugin-roko`, and calls
  `run_status`, `recall`, `run_prompt`, `plan_run`, `plan_generate`, `run_cancel`, `confirm_pending`, `confirm_answer`,
  `effects_pending` and `effect_decide`. Their names and argument schemas are documented in the module doc of
  `routes/mcp.rs` and in `docs/v3/26-HTTP-API.md`. `run_status` returns the same summary as
  `GET /api/runs/{run_id}/summary`, so that summary's shape is part of the contract too.
- **REST:** `GET /api/runs/{id}/diff` and `GET /api/events`.
- **`roko serve --detach | status | stop | restart | link`** (`crates/roko-cli/src/serve_lifecycle.rs`). A serve
  counts as running when it holds `.roko/runtime/roko.lock`, has written `.roko/runtime/serve.json`, and answers
  `GET /health` with the instance id that file records. Serves across projects are listed in `~/.roko/runtime/serves/`.
- **`roko --version`'s `git <sha>`** (`long_version` in `main.rs`).
- **Files under `.roko/`.** Older and newer binaries read them, so a format change needs a reader for the old shape.
  The code has these today:
  - checkpoint manifests v2 and v3 still resume (the schema versions in `graph_checkpoint.rs`, the reader and the
    in-memory migration in `graph_checkpoint/resume.rs`), and so does a checkpoint with the legacy graph fingerprint;
  - episodes are read from `.roko/episodes.jsonl` and two older locations (`project_episode_paths` in
    `crates/roko-learn/src/runtime_feedback/persistence.rs`);
  - the signal log falls back to the legacy `engrams.jsonl` (`RokoLayout::signals_path_with_fallback`);
  - telemetry fields added later carry `#[serde(default)]` (`crates/roko-learn/src/telemetry/records.rs`).

serve's route list is pinned by `tools/http_route_inventory.snapshot.json`, which CI compares. Refresh it with
`python3 tools/http_route_inventory.py --refresh` when you add or remove a route.

### 3.5 Crate layering and how it is enforced

Each crate declares a layer in its `Cargo.toml` (`[package.metadata.roko] layer = N`). The `roko-layer-check` crate
(`crates/roko-layer-check/`; CI's Layer Check job runs `cargo run -p roko-layer-check`) fails when a crate's normal
dependency sits in a higher layer than the crate itself. Crates without a layer are skipped. The same checker also
scans for a few named anti-patterns.
 Two examples: a literal
`Command::new("claude")` spawn, where agents should be built through roko-agent, and a stub gate in roko-gate that
reports `passed: true`.

| Layer | Crates |
|---|---|
| 0 | roko-primitives (HDC vectors, tier routing) |
| 1 | roko-core (the `Signal` type, kernel traits, the config schema and loader, DTOs shared across crates, child-environment policy), roko-runtime |
| 2 | The library crates: roko-fs, roko-graph, roko-agent, roko-std, roko-learn, roko-neuro, roko-compose, roko-index and the roko-lang-* crates, roko-plugin, roko-daimon, roko-dreams, the MCP crates, and others |
| 3 | roko-gate, roko-conductor, roko-execution |
| 4 | The surfaces: roko-cli, roko-serve, roko-acp, roko-agent-server |

The dependency directions that matter, each checked in the crates' manifests:

- **roko-graph depends only on roko-core.** The engine cannot reach agents or providers; the CLI injects
  `TaskDispatcher` (section 2.2).
- **roko-learn depends on roko-agent** (and on roko-daimon), not the other way round. roko-gate depends on roko-learn.
- **roko-serve does not depend on roko-cli.** The CLI implements serve's `CliRuntime` trait instead (section 3.4).
- **roko-fs depends on roko-core.** An I/O helper that roko-core itself needs has to live in roko-core. So the one
  atomic-write implementation (a unique staging file, file and directory fsync) is `roko_core::io::atomic_write_bytes`,
  which `roko_fs::atomic` re-exports beside its locked JSON transactions.

**roko-execution** holds two things the surfaces share: the diagnostic service behind `roko doctor` and preflight
(`diagnostics/`), and the authored-graph controller behind `roko graph run` (`authored_graph.rs`). The plan path does
not go through it. Plan runs assemble their services in `plan_runner.rs`, serve in
`crates/roko-serve/src/service_factory.rs`, and ACP in `crates/roko-acp/src/session.rs`.

**The kernel.** The protocol noun is `Signal` (`crates/roko-core/src/signal.rs`), a content-addressed datum with
provenance and lineage. `Engram` is a backward-compatible alias of it. Graph cells exchange Signals, and a verify step's
gate reads its payload from one. `crates/roko-core/src/traits.rs` defines the eight kernel traits, each with production
implementations: `Store` (roko-fs `FileSubstrate`), `ColdStore` (roko-fs `ArchiveColdSubstrate`), `Score`
(`PredictiveScorer`), `Verify` (roko-gate's gates), `React` (roko-conductor's watchers), `Compose` (roko-compose's
`PromptComposer`), `Bus` (roko-runtime `PulseBus`) and `Connect` (roko-runtime `HttpJsonConnector`). The plan path uses
these through concrete types, not through a generic loop over the traits.

`default-members` in the workspace `Cargo.toml` is roko-cli, roko-mcp-code and roko-mcp-github, so a bare
`cargo build` builds what ships. `--workspace` builds every member. The chain-only binaries (roko-demo, mirage-rs,
roko-chain-watcher), which compile alloy's "full" feature set and revm, form a workspace of their own,
`chain/Cargo.toml`, built with `--manifest-path chain/Cargo.toml`.

### 3.6 Parked features

Decision 9201 parked behind cargo features, off by default, the code that nothing on the plan path uses. A default
build neither compiles nor ships it; `benchmarks/park/` has the measurements. It is not deleted: build with the
feature to bring it back. Each feature's comment in its crate's `Cargo.toml` says why it is parked.

| Feature | Crates | Brings back |
|---|---|---|
| `chain` | roko-cli, roko-serve (and forwarded to roko-std, roko-agent, roko-agent-server) | roko-chain, the chain tools, the chain-family routes (501 without it), chain state and feeds |
| `alloy-backend` | roko-cli, roko-serve | Real EVM JSON-RPC (implies `chain`) |
| `groups` | roko-cli, roko-serve | Agent groups and their routes (9219) |
| `relay` | roko-cli, roko-serve | The relay client and bridge (9220) |
| `cognitive-clock` | roko-cli, roko-runtime | The heartbeat clock, the theta and delta consumers, the attention auction (9221, 9222) |
| `cross-cut-functors` | roko-compose (and forwarded to roko-daimon) | The cross-cut functors, `CrossCutArbitrator` with its arbitration (`auction.rs`), `ComposeError`, and roko-daimon's somatic TA (9223) |
| `spc` | roko-gate | CUSUM, EWMA and BOCPD detectors, PELT, Hotelling's T-squared (9224) |
| `active-inference` | roko-learn | The expected-free-energy tier selector (9225) |
| `knowledge-decay` | roko-cli, roko-serve (and forwarded to roko-runtime) | serve's knowledge-demurrage timer and roko-runtime's `DemurrageConsumer` that drives it (9231, gap-8752ce; Will's decision 12) |
| `channels` | roko-core, roko-runtime | The `ChatBridge` contract, the platform registry and stub adapters, and their config types (decision 12, gap-7ebc4f) |

Parked code still has to compile. CI's "Lean CLI + Alloy opt-in" job (`.github/workflows/ci.yml`) checks that the
default roko-cli has no roko-chain or Alloy provider crates in its dependency tree, then runs `cargo check` with each
parked feature on.

## 4. Why it is like this

The non-obvious decisions, with the ids that hold their full story (section 5 says how to find them).

**Execution**

- **The Graph engine is the only plan executor.** The engine-convergence merge (`15307ca59`, 2026-09-05; backlog
  #260, #276) made Graph the default and retired `WorkflowEngine`. The Runner-v2 event loop was deleted on 2026-09-06
  (`6b5da8616`), and the `runner::run()` stub went in `725f21e05`. `crates/roko-cli/src/runner/` keeps only shared
  infrastructure: plan loading, gate dispatch for the rich topology and audits, and TUI bridging. `plan run` stops on
  a flag the Graph engine does not implement, rather than ignoring it (gap-d60281, `363df94f9`).
- **A prompt is a one-task plan, and `roko run` is the one entry point.** A prompt then gets everything a plan gets.
  `roko do`, `roko develop` and the PRD pipeline were folded into `roko run` on 2026-10-02 (`0debf4769`, merge
  `bfd36512f`).
- **One plan generator** (gap-2623b2), so a planner fix lands once.
- **The engine is injected with its dispatcher and fails closed without one** (`cells/task_executor.rs`). roko-graph
  stays free of the provider stack, and a missing host can never pass synthetic output as work.
- **serve sits below the CLI** (`CliRuntime`, `crates/roko-serve/src/runtime.rs`), so the server can run plans without
  a dependency cycle.

**Isolation and delivery**

- **Tasks run in worktrees by default, and the operator's checkout is not changed** (gap-4ec59f). Worktrees make file
  exclusion unnecessary, so it is dropped (gap-19e596). The batch branch is named for the run's plans (gap-b67fdd).
- **The batch moves only after the whole-plan check passed** (bug-700d7c), so no attempt starts from unchecked work.
  A failed check is handed back to the tasks it names instead of ending the plan (find-5bcba7).
- **Unguarded CLI agents never run in the shared checkout** (decision 1214). roko cannot check their commands, and a
  `git stash` or `git clean -fdx` of theirs would destroy uncommitted work.

**Durability**

- **The checkpoint manifest is the only commit point** (gap-dc1d16). A crash at any moment leaves a state that
  resumes exactly, or fails closed.
- **An attempt opens before its prompt is assembled** (S01 §4.2). A crash then leaves an abandoned attempt that a
  resume can see and settle (bug-b7f6a8). A successful call settles only after verification, so learners learn from
  verified outcomes.
- **A forced exit still marks checkpoints `interrupted`** (bug-4641e3). A checkpoint left `running` by a process that
  died also reads `interrupted` (`overlay_graph_checkpoint_status`, bug-693bb3), so a dead run does not show as running.
- **JSONL logs stay the durable record** (gap-666a64, parked; Will's decision of 2026-10-15). The StateHub is the live
  view; episodes, events and attempts stay append-only files.

**Verification**

- **`unverified` is never a success** (bug-1410e8, bug-db89d4; serve's `RunState`). A workspace with no checks still
  runs, but it cannot report a pass it did not earn.
- **A task is checked by its own steps and the workspace rungs, not by the seven-rung ladder.** `ProductionGateService`
  serves only the rich topology and the deep audits (decision 7102).
- **Failures that predate the run do not count against an attempt** (gap-161be1, bug-5089fb), so an agent is not
  retried to exhaustion over a test it did not break.
- **Retries belong to the engine, failover to the try.** A refused provider or a 429 never costs a try (bug-4b6844).
  The model ladder climbs only on failures the agent is blamed for (gap-460230).

**Safety**

- **Missing or unknown safety contracts fail closed** (section 3.1; CLAUDE.md, "Architecture"). Unsupported tool use
  is denied, and an effect that cannot be classified counts as outbound.
- **Checks run without the person's credentials** (bug-3c4600, bug-be2a53, bug-62b77a), since they run code an agent
  wrote.
- **Only a person lifts an immune control** (find-d05b5e).
- **A chat host's runs hold outbound effects for approval** (decisions 9107 and 9131, `outbound_floor`).

**Learning**

- **Learning that can change behaviour starts in shadow** (spec-7a71d6, which turned these loops on in stages). The
  self-model forecasts and records without changing a route (shadow by default since a decision of 2026-10-15; the
  comment above `SelfModelRuntime::load` in `plan_runner.rs`). The ultrastable controller runs in shadow (8122). The
  loop auditor only flags: enforcement stays off "for the first 14 days and until C2 and C4 pass"
  (`LearningAuditConfig::enforce` in `crates/roko-core/src/config/learning.rs`).
- **Affect, dreams and conductor interventions are held, not deleted** (dec-e70592).
- **Shared learning stores are merged under a lock** (bug-9c88ac, bug-605a8a), because roko serve and a plan run can
  write the same workspace.
- **Parked, not deleted** (decision 9201, section 3.6). The knowledge-demurrage timer is the sharpest case. Every
  ~2.8 h it lowered every knowledge entry's confidence and balance, whether or not the entry was used, so a
  long-running serve forgot what plan runs had learned (gap-8752ce, bug-dd5dca, bug-429315; the `knowledge-decay`
  comment in `crates/roko-serve/Cargo.toml`).

**Build**

- **`serde_json` uses `float_roundtrip`**, because hash chains and digests are re-checked from parsed JSON, and the
  default parser can land one ulp away (gap-940e44; comment in the workspace `Cargo.toml`).
- **rusqlite is 0.41**, which bundles a SQLite without RUSTSEC-2026-0459 (comment in the workspace `Cargo.toml`).
- **The toolchain is pinned** in `rust-toolchain.toml`, and the minimum supported Rust version is set separately in
  `Cargo.toml` (`rust-version`). Because `rust-toolchain.toml` overrides rustup's default, CI names its toolchain on the
  cargo command line for the MSRV and formatting jobs (`641a030ff`, find-8cc7ac).

## 5. Reading the code's history

The code records its "why" as ids in comments. They resolve as follows:

- **Work items:** `bug-…`, `gap-…`, `find-…`, `spec-…`, `q-…`, `dec-…`, `reg-…`. One file each, in `work/items/`
  (open), `work/done/` or `work/parked/`. `python3 tools/work.py show <id>` prints one with its links.
  `work/README.md` explains the format.
- **Numbered decisions** ("decision 9201", "(1214)", "9135"). These are entries in the 2026-10-02 backlog's decision
  register, which is kept outside the repository (`tmp/backlog/2026-10-02-complete-and-wire/DECISIONS.md`, ignored by
  git). The comment beside each citation states the rule it set.
- **`#NNN`** numbers are items of the older backlog, not GitHub PRs.
- **Spec sections** ("S01 §4.2", "S05 §4.3") are sections of the cybernetic-harness specs, also kept outside the
  repository (`tmp/cybernetic-harness/specs/`).
- **For anything else,** `git log -S '<identifier>'` and `git blame` find the commit that introduced it. Commit messages
  say what was wrong and why the change was made.
