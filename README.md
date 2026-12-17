# Roko

**Run any mix of AI agents on real work, and know how far to trust the result.**

Roko is a cybernetic multi-agent orchestration harness, written in Rust. Work runs as a plan: a
graph of small tasks, each carrying a check that proves it is done. Roko runs the plan with a team
of agents from any vendor: your Claude Code or Codex subscription, Gemini, Cursor, or API models,
mixed freely. Independent tasks run in parallel, each in its own git worktree. Nothing counts until
its checks pass, and the merged result is checked again as a whole. Every verdict feeds back: Roko
learns which agent to trust with which kind of task, keeps what worked in memory, and re-checks a
sample of its own passes to measure how often a green result is wrong.

*Cybernetic* means it steers by feedback. Roko senses what happened, compares it with what should
have happened, corrects course, and audits its own corrections.

```mermaid
flowchart LR
    plan["Plan: small tasks,<br/>each with a check"]
    run["Agents from any vendor<br/>run the tasks in parallel"]
    plan --> run
    run --> check{"Checks<br/>pass?"}
    check -->|no| retry["Retry with the errors,<br/>then a stronger model"]
    retry --> run
    check -->|yes| merge["Merge, then check<br/>the whole plan"]
    merge --> done["Verified result"]
    done -.->|random sample| audit["Audit against<br/>hidden tests"]
    run -.->|every attempt| learn[("Memory and<br/>learning")]
    audit -.->|false-pass rate| learn
    learn -.->|routing and context| run
```

## Why Roko

- **Use the agents you already pay for.** Roko is vendor-neutral. It drives the Claude Code, Codex,
  Cursor and Gemini CLIs as workers, and calls Anthropic, Gemini, Cerebras, Perplexity or any
  OpenAI-compatible API, local models included. One plan can mix all of them.
- **Learns which agent to trust with what.** A forecaster learns from your own verified results
  which model and vendor pass which kinds of task. Each task starts on the cheapest model on your
  ladder that its size calls for and moves up only when it fails; once the forecaster proves
  calibrated and you switch it on, it starts each task on the cheapest model likely to pass.
- **Done means checked.** A task is finished when its checks pass, not when an agent says so. The
  checks are fixed before the agent starts, an attempt that weakens or edits them is turned down,
  and the plan's own check runs again on the merged result.
- **Knows how often it's wrong.** Roko re-checks a random sample of its own passes against hidden
  tests and reports a false-pass rate, so you know how far to trust a green result.
- **Learning you can audit.** Every attempt feeds playbooks, a durable knowledge store and the
  router. Each learning loop is measured against a held-out control and switched off if it doesn't
  help, and Roko changes its own configuration only after regression checks, with rollback.
- **Parallel without the mess.** Tasks run as a dependency graph, each in its own worktree. Tasks
  that touch the same files never overlap, and finished plans merge into one run branch, which
  keeps a plan only if the whole-plan check passes on the merge.
- **Built to run unattended.** Plans checkpoint after every task, resume after any interruption, and
  stay inside the budgets you set per turn, task, plan and day.

## Roko and Claude Code

Roko doesn't replace your coding agent; it runs a team of them. Use Claude Code to pair on a
problem. Use Roko when the work is big enough to plan, long enough to run unattended and important
enough to verify, with Claude Code as one of its workers.

| | Claude Code alone | Roko |
|---|---|---|
| Unit of work | A session | A plan: a versioned graph of tasks, each with its own check |
| Models | Claude | Any vendor, per task: the cheapest suitable model first, a stronger one after failures |
| "Done" means | The agent, a hook or you decide | The task's checks pass, then the whole plan's |
| How far to trust it | Your own review | A false-pass rate measured by random audits |
| Parallel work | Subagents within a session | A scheduled graph across isolated worktrees, merged into one run branch and checked as a whole |
| Interruptions | Resume the conversation | Resume the plan from its last checkpoint |
| Over time | Memory files | Routing, playbooks and knowledge learned from verified results |

## Features

### Plan

- **Plans are files.** A plan is a `tasks.toml`: tasks, dependencies, the files each task may touch,
  the context it needs and the commands that prove it is done. Read it, edit it, lint it, commit it.
- **Specs are checked first.** Before any agent starts, a spec-quality lint scores every task and
  turns back a plan whose check can never fail, or already passes before any change.
- **Focused context.** Each prompt layers a role template, the task's declared files and symbols,
  relevant playbooks and knowledge, and the errors from any earlier attempt.
- **From prompt to plan.** Write a plan by hand, or have an agent write one from a prompt with
  `roko run --plan` or `roko plan generate`. Review and edit it, then run it.

### Execute

- **Parallel scheduling.** A task starts as soon as its dependencies finish, and tasks that write
  the same files never run together.
- **Isolation.** Every task works in its own git worktree. A git guard blocks destructive commands,
  agents can't read your key files, and checks run in a clean environment.
- **Self-correction.** A failed check comes back to the agent as parsed errors. Repeated failures
  move the task up to a stronger model, and a task that still fails at the top of its ladder goes to
  a person, who decides whether to split or replan it.
- **Durability.** Checkpoints after every task, resume after any interruption, a stall watchdog,
  automatic provider failover, and spending limits per turn, task, plan and day.

### Verify

- **Per-task checks.** Any command with an exit code: `cargo test`, `npm test`, `pytest`, a script.
  Code, docs, data or ops: if a command can check it, Roko can run it.
- **Tamper evidence.** Acceptance tests are pinned outside the agent's reach, and every attempt is
  diffed: deleted tests, weakened asserts or edits to the checks fail it.
- **Checks that deepen where needed.** A kind of task that has let wrong results through is checked
  more deeply on later runs: its checks run three times, a hidden test suite is written from its
  spec, and in Rust, clippy and mutations of the functions it changed.
- **Whole-plan checks.** Each plan's verified tasks land on the plan's own branch. Finished plans
  merge into the run branch one at a time, each merge is checked as a whole in a separate checkout,
  and the run branch keeps a plan only if that check passes. You take the result with one merge.
- **Random audits.** A random sample of passed tasks is re-verified against hidden tests, which
  gives a measured false-pass rate.

### Learn

- **Everything recorded.** Every try's model, tokens, cost, checks and verdict go into the project's
  run records, so a run can resume, and be explained, later. `roko serve` also keeps a
  content-addressed signal log you can walk with `roko replay <hash>`.
- **Memory.** Verified lessons, error patterns and playbooks go into a durable knowledge store and
  come back in future prompts.
- **Learned routing.** A router and an outcome forecaster learn from settled verdicts which model
  and vendor to trust with which kind of task. The forecaster predicts each model's chance of a
  verified pass, its cost and its latency, and is scored against the results; once you switch it
  on, it starts each task on the cheapest model likely to pass, for as long as its forecasts stay
  calibrated.
- **Prompt experiments.** Prompt variants compete on real task outcomes.
- **Self-regulation.** Roko tracks pass rate, cost per verified task, false-pass rate and latency
  against the bounds in its policy file and works out which setting change would bring one back
  inside them. Once you switch the controller on, it makes that change one notch at a time and
  keeps it only if it helps. It commits a change to itself only after regression checks, with
  rollback, and it switches off any learning loop that doesn't beat a held-out control.

### Connect

- **12 provider kinds.** CLI agents (Claude Code, Codex, Cursor, Gemini), APIs (Anthropic, Gemini,
  Cerebras, Perplexity), any OpenAI-compatible endpoint (OpenRouter, Ollama, LM Studio, GLM, Kimi),
  and the Hermes and OpenClaw runtimes.
- **ACP, both ways.** `roko acp` puts Roko inside ACP editors such as Zed and JetBrains IDEs, with
  permission prompts in the editor, and Roko drives ACP agents such as Cursor as workers.
- **MCP.** Every agent gets Roko's built-in tools plus your MCP servers, and Roko ships its own MCP
  servers for code intelligence and GitHub.
- **See and steer.** A ten-tab terminal dashboard, a web portal, and an HTTP API with SSE and
  WebSocket streams. Watch each task's model, cost, gate output and transcript live; pause, resume,
  retry or cancel from any of them.
- **Runs where you do.** One binary. Run it as a daemon (launchd or systemd) or a remote worker,
  deploy it to Railway, Fly or Docker in one command, and let GitHub webhooks start plans from
  labelled issues.

### Also in the box

Offline knowledge consolidation between runs · affect-modulated dispatch · plugins with a capability
policy · feeds, recipes and cron, webhook and file-watch triggers · per-agent HTTP sidecars · a
code-intelligence index for Rust, TypeScript and Go · optional chain primitives (agent registry, job
marketplace, arena), left out of the default build.

## What it looks like

```bash
roko init                                          # set up a workspace in your repo
roko run "add a unit test for the config parser"   # one change, checked
roko run --plan "Add OAuth2 login"                 # bigger work: write a plan, review it, run it

roko plan generate "Add OAuth2 login"              # or in steps: write plans/add-oauth2-login/
roko run plans/add-oauth2-login                    # run it: parallel, isolated, checked, merged
roko dashboard                                     # watch it live
```

A small change, from request to merge command (recorded against a stand-in model, so its times and
costs are only an example):

```
◆ roko  run “Add a farewell command”
  writing a plan first · glm-4.7 · cap $2.00

  ✓ Plan written  plans/add-a-farewell-command · 2 tasks · 2 checks · a plan check · 2.7s · <$0.01

  ○ task 1  Add farewell to the greeting module
  ○ task 2  Say goodbye from the command line    after task 1

  Task 1 and task 2 name no files to read first, so their agents start without that context.

  Run it now? [Y/n] y

◆ roko  run add-a-farewell-command
  2 tasks · cap $3.00

  ✓ task 1  Add farewell to the greeting module  1 try       4.2s  $0.10
  ✓ task 2  Say goodbye from the command line    1 try       4.3s  $0.10
  ✓ plan check  python3 cli.py --bye world | grep -qx '…     0.0s

  ✓ Done  2/2 tasks · 5 checks passed · 9.6s · $0.20 of $3.00
  The work is on its own branch: +15 −0 in 2 files. Your checkout is unchanged.

  Next  git merge --ff-only roko/work/add-a-farewell-command
```

Roko ran most of the build of its own web portal: 16 plans and 173 tasks.

Agents from any vendor · a check on every task · a measured false-pass rate · Rust, MIT OR Apache-2.0

The design is described in the whitepaper, [Roko: A Cybernetic Harness for Multi-Agent Orchestration](https://github.com/wpank/roko/releases/tag/whitepaper-v1) (PDF; source in [docs/whitepaper](docs/whitepaper/)).

---

**The guide:** [Quick start](#quick-start) · [Use roko from Hermes](#use-roko-from-hermes) ·
[How it works](#how-it-works) · [Dashboard](#dashboard) · [Providers](#providers) ·
[Architecture](#architecture) · [Checks](#checks) · [Learning](#learning) · [Deployment](#deployment) ·
[Configuration](#configuration) · [CLI reference](#cli-quick-reference) ·
[Building](#building-and-testing) · [Contributing](#contributing)

## Quick start

You need Rust 1.91 or newer, `git`, and one LLM provider: the `claude` CLI on your `PATH`, or an
API key for a supported provider.

### 1. Install

From a clone of this repository:

```bash
cargo install --path crates/roko-cli
```

The web portal is embedded only if it was exported before the build (`npm ci && npm run build:export`
in `apps/portal`). Without it, `roko serve` shows a placeholder page at `/`, and the API works as
usual. The build watches the export only once it exists, so if you export the portal after a build
without it, force one rebuild with `touch crates/roko-serve/build.rs`.

### 2. Set up a workspace

Put your API keys in `~/.roko/.env` first (`roko config secrets set ANTHROPIC_API_KEY` asks for
one and keeps it there), then run `roko init` at the root of your project:

```bash
cd path/to/your-project
roko init
roko config providers list
```

`roko init` writes `roko.toml` and a `.roko/` state directory. Its model ladder climbs only the
models this machine runs, cheapest first: Cerebras gpt-oss-120b (`CEREBRAS_API_KEY`), Z.ai GLM-4.7
(`ZAI_API_KEY`) or Moonshot Kimi K2.6 (`MOONSHOT_API_KEY`), OpenAI gpt-5.4-mini (`OPENAI_API_KEY`) or
Claude Haiku 4.5 (`ANTHROPIC_API_KEY`), then Claude Sonnet through the `claude` CLI or the Anthropic
API. `OPENROUTER_API_KEY` fills every rung. A run a chat host such as Hermes starts needs an API
model, so a key gets one on the ladder even next to the `claude` CLI. `roko init --model <model>`
runs every task on one model instead. For any other provider, `roko config providers available`
lists each kind and the credentials it needs; add it under `[providers.<name>]` in `roko.toml` and
point the `[models.*]` entries and ladder rungs at it (see [Configuration](#configuration)).
`roko doctor` names any ladder rung that cannot run on this machine, and why.

`roko init` also writes gate rungs for the project it finds: `cargo check`, `cargo test` and an
optional clippy rung for a Cargo project; `go build`, `go test` and `go vet` for Go; the package's
`typecheck`, `test` and `lint` scripts for a Node project; pytest, or unittest when pytest is not
installed and the tests use only unittest, for Python; `forge build` and `forge test` for Foundry.
`--profile <name>` picks another profile's rungs.

### 3. Run a prompt

```bash
roko run "add a unit test for the config parser"
```

`roko run` sizes the prompt first:

- A small change runs as one agent task. The workspace's `[[gates.rungs]]` check it; when there
  are none, `cargo check --workspace` (next to a `Cargo.toml`) or `go build ./...` (next to a
  `go.mod`) does.
- A larger prompt first has the agent write a plan, then runs that plan the way `roko plan run`
  does.

In a project `roko init` wrote no rung for, add one to `roko.toml` before running a prompt, or
the run ends `unverified`:

```toml
[[gates.rungs]]
name = "test"
command = "make test"
timeout_secs = 300
required = true
```

### 4. Run a plan

A plan is a directory holding a `tasks.toml` (the task graph) and a `plan.md`.
[`plans/demos/`](plans/demos/README.md) has small example plans. This one asks an agent for a
hello-world program and checks it with `rustc`, and it works in an empty directory:

```bash
mkdir -p roko-demo/plans && cd roko-demo
git init && roko init
cp -R <path-to-roko>/plans/demos/parallel-plans/demo-hello-world plans/
roko plan run plans/demo-hello-world
```

On a terminal, `roko plan run` shows the live view: a line per task, what each one is doing, and a
footer of tasks done, time and spend (`--tui` opens the full-screen dashboard instead; in a pipe it
prints one line per event). It also starts the HTTP control plane in the background (`--no-serve`
skips it). Progress is checkpointed under `.roko/state/graph/<plan>/`. `roko plan status
plans/demo-hello-world` shows the plan's last run, and `roko plan run plans/ --resume-plan` resumes an
interrupted run.

### 5. Start the control plane

```bash
roko serve
```

`roko serve` listens on `127.0.0.1:6677` and prints a `portal:` link that carries a one-time token.
`GET /health` and `GET /ready` are open. The `/api/` routes need that token or an API key.

## Use roko from Hermes

[Hermes Agent](https://github.com/NousResearch/hermes-agent) hands coding work to roko through the
roko plugin, [hermes-plugin-roko](https://github.com/wpank/hermes-plugin-roko) (0.9.0). Ask in any
Hermes chat, for example "Use roko to add a `--json` flag to the report command, with a test. Cap it
at $0.50.", and roko runs the work as checked tasks while Hermes shows the run live. The result waits
on its own branch until you review and merge it.

With roko installed (step 1 above):

```bash
hermes plugins install https://github.com/wpank/hermes-plugin-roko --enable
cd path/to/your-project
hermes roko init        # checks the project and roko, and asks before each change it makes
```

A run started from a chat needs a model roko calls over an API (an OpenAI, Anthropic, OpenRouter,
Cerebras, Z.ai or Moonshot key), because only roko's own tool loop can hold a tool call for your
approval. The plugin's [getting started](https://github.com/wpank/hermes-plugin-roko/blob/HEAD/docs/getting-started.md)
covers the rest.

**A real build:** [Undertow](https://github.com/wpank/undertow), a sub-bass synthesizer plug-in, was
built by roko from a Hermes chat: 11 phases and 34 tasks for $12.66 in roko, with every line of the
synth written by roko's agents.

## How it works

The conceptual loop is:

```
query -> score -> route -> compose -> act -> verify -> write -> react
```

A plan run loads `tasks.toml` into the Graph engine (`crates/roko-graph`), the only plan executor.
For each task, roko assembles a prompt from the role template and the task's declared context
(`crates/roko-compose`). It dispatches the prompt to the task's model: a `--model` pin or the
task's model hint, else its rung on the model ladder, else the learned router's pick
(`crates/roko-agent`, `crates/roko-learn`). It accepts the result only when the gates and the
task's own `verify` commands pass (`crates/roko-gate`). Checkpoints, activity logs and costs go to
`.roko/state/graph/<plan>/`. Each agent turn is recorded as an episode in `.roko/episodes.jsonl`.

### Full planning pipeline

For larger work that spans several tasks, a plan comes straight from a prompt:

```bash
# 1. Write a plan: plans/add-oauth2-login/ with tasks.toml and plan.md (runs nothing)
roko plan generate "Add OAuth2 login"

# 2. Optional: have an agent make research-backed improvements to the plan, in place
roko research enhance-plan add-oauth2-login

# 3. Review it: edit tasks.toml and plan.md as you like, then lint the result
roko plan validate plans/add-oauth2-login

# 4. Run it through the Graph engine
roko run plans/add-oauth2-login

# 5. Resume if interrupted
roko plan run plans/add-oauth2-login --resume-plan

# 6. Watch progress
roko dashboard
```

`roko run --plan "<prompt>"` does steps 1 and 4 in one command: it writes the plan, shows it, and
asks before running it (`--yes` skips the question). `roko run --plan --dry-run "<prompt>"` writes
the plan and stops, and `roko run plans/` runs every plan under `plans/`.

`roko plan run plans/<plan> --dry-run` lists a plan's tasks and their order. `roko doctor disk`
reports free space, stale Rust targets, orphaned worktrees and oversized logs without changing
anything.

### Watching a run

While a plan runs, the terminal shows each task's state and what its agent is doing, over a footer
of tasks done, time and spend (the example above, part way through):

```
◆ roko  run add-a-farewell-command
  2 tasks · cap $3.00

  ✓ task 1  Add farewell to the greeting module  1 try       4.2s  $0.10
  ⠧ task 2  Say goodbye from the command line    reading cli.py

   1/2   0:05   $0.13  of $3.00
```

`roko plan status <plan>` shows a plan's last run the same way, from any terminal, while it runs or
after it ends. Here is a real one, from the Undertow build:

```
◆ roko  plan p7-3-the-playing-step-row-as-designed
  plans/p7-3-the-playing-step-row-as-designed · done 13 Nov
  3/3 tasks · 4m 59s · $0.17 of $2.00 · 10/10 checks

  ✓ task 1  Rework the step cells and trace bands        1 try     2m 10s  $0.13
  ✓ task 2  Rework knob glow and zero-arc behavior       1 try     1m 08s  $0.04
  ✓ task 3  Regenerate the review images and strict log  1 try        57s <$0.01
  ✓ plan check  tools/check.sh --plugin                            1m 16s

  The work was delivered on roko/work/p7-3-the-playing-step-row-as-designed.
```

`roko status` lists what is running and how the last runs ended, with what they spent:

```
◆ roko  status undertow
  13 plans · $0.00 today · $12.66 this month

  ✓ p7-4-the-step-cell-outlines   done yesterday 11:37  2/2 tasks   $0.01
  ✓ p7-3-the-playing-step-row-a…  done 13 Nov           3/3 tasks   $0.17
  ✓ p7-2-the-window-as-designed…  done 13 Nov           5/5 tasks   $1.32
  ✓ p7-1-silent-until-played      done 13 Nov           2/2 tasks   $0.11
  ✓ p7-ship                       done 13 Nov           2/2 tasks   $0.01
  and 6 earlier
```

### One-shot prompts

With no subcommand, roko sends a single turn to the agent, with its tools, and prints the reply:

```bash
roko "explain what src/auth.rs does"
```

This mode runs no gates, so use `roko run` for a change you want checked. Plain `roko` in a
terminal opens an interactive chat.

## Dashboard

`roko dashboard` opens a terminal UI built on ratatui. `F1`–`F10` (or the number keys) switch
tabs, and `?` shows the key bindings.

| Key | Tab | What it shows |
|-----|-----|---------------|
| F1 | Dashboard | Health gauges, plan progress, cost tracking, system metrics |
| F2 | Plans | Plan tree, task progress bars, wave overview |
| F3 | Agents | Live agent output, diffs, token burn, parallel pool status |
| F4 | Git | Branch tree, commit graph, worktree list |
| F5 | Logs | Scrollable log viewer with level filtering |
| F6 | Config | Effective config view with source annotations |
| F7 | Inspect | Signal DAG inspector, episode replay |
| F8 | Marketplace | Job browser, creation, and assignment |
| F9 | Learning | Cascade routing, model health, and efficiency |
| F10 | Providers | Provider health, cost, latency, and circuit-breaker state |

## Providers

roko supports 12 provider kinds:

| Kind | Transport | What it is |
|------|-----------|------------|
| AnthropicApi | HTTP API | Anthropic Messages API |
| ClaudeCli | CLI subprocess | `claude` CLI with the stream-json protocol |
| CodexCli | CLI subprocess | OpenAI `codex` CLI (`codex exec --json`) |
| OpenAiCompat | HTTP API | Any OpenAI chat-completions-compatible API |
| CursorAcp | ACP | Cursor Agent Client Protocol |
| CursorCli | CLI subprocess | Cursor `agent` CLI |
| PerplexityApi | HTTP API | Perplexity Sonar API (web-grounded research) |
| GeminiApi | HTTP API | Google Gemini API |
| GeminiCli | CLI subprocess | `gemini` CLI |
| CerebrasApi | HTTP API | Cerebras inference |
| Hermes | HTTP / CLI / ACP | Hermes gateway |
| OpenClaw | CLI / ACP | OpenClaw inference runtime |

`roko config providers available` lists the credentials each kind needs, and
`roko config models list` shows the configured models. The model ladder (`[routing.ladder]`) picks
each plan task's starting model from its tier, and the cascade router learns from recorded outcomes
and picks when no ladder rung applies. `roko config models route <model> --explain` shows the
router's reasoning for one model, and `roko learn route` shows its learned state.
[`examples/`](examples/) has sample `roko-*.toml` provider configurations (Gemini, GLM, Kimi,
LM Studio, Ollama, OpenRouter, Perplexity, and a multi-provider setup).

## Architecture

[`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) follows a run through the code one step at a time, naming the file
each step lives in. The design documentation, chapter by chapter, is [`docs/v3`](docs/v3/00-INDEX.md), the canonical
docs tree; [`docs/README.md`](docs/README.md) says what the other trees are.

### Signals and kernel traits

The primary noun is the **Signal**: a content-addressed (BLAKE3), timestamped, scored record of
something that happened. Signals form a DAG through parent pointers, so you can trace a decision
back through its lineage (`roko replay <hash>`). The kernel in `crates/roko-core` defines 8 traits, each with production
implementations: Store, ColdStore, Score, Verify, Compose, React, Bus and Connect. Missing or
unknown safety contracts fail closed, so an unsupported tool use is denied.

### Crate map

| Crate | What it does |
|-------|-------------|
| `roko-core` | Signal type, kernel traits, config schema, tool system, errors |
| `roko-graph` | Graph engine: the DAG of Cells that executes plans, with checkpoints and cost state |
| `roko-cli` | CLI binary, plan loading and Graph plan execution, plan delivery, worktree manager, ratatui TUI |
| `roko-agent` | Provider adapters, dispatcher, pools, tool loop, MCP client, safety layer |
| `roko-gate` | Gate implementations, the 7-rung pipeline, adaptive thresholds |
| `roko-compose` | Prompt assembly, role templates, token budgeting |
| `roko-learn` | Episodes, playbooks, bandits, model routing, prompt experiments, efficiency tracking |
| `roko-neuro` | Durable knowledge store, distillation, tier progression |
| `roko-dreams` | Offline consolidation of episodes into knowledge and playbooks |
| `roko-daimon` | Affect engine and dispatch modulation |
| `roko-conductor` | Watchers, circuit breaker, diagnosis |
| `roko-execution` | Workspace diagnostics (`roko doctor`, plan preflight) and the authored-graph controller (`roko graph run`) |
| `roko-runtime` | Process supervisor, event bus, cancellation |
| `roko-serve` | HTTP control plane: REST, SSE and WebSocket on port 6677 |
| `roko-agent-server` | Per-agent HTTP sidecar |
| `roko-acp` | Agent Client Protocol server for editors |
| `roko-gateway` | Inference gateway: provider routing and fallback, caching, cost accounting |
| `roko-fs` | Append-only JSONL substrate, garbage collection, `.roko/` layout |
| `roko-std` | Standard tool definitions and MCP resolvers |
| `roko-plugin` | Plugin manifests, declarative tools, capability policy, dependency resolution |
| `roko-primitives` | Hyperdimensional vectors, tier routing |
| `roko-index` | Code parser, symbol graph, HDC fingerprints |
| `roko-mcp-*` | roko's own MCP servers (code intelligence, GitHub, stdio and others) |
| `roko-lang-*` | Language support for Rust, TypeScript and Go |
| `roko-chain` | Optional chain primitives (see below) |

### Optional chain primitives

`crates/roko-chain` holds an optional chain client plus local state machines for a registry, a job
marketplace, an arena and DeFi primitives. A default build leaves it out; `cargo build -p roko-cli
--features chain` brings it back. Nodes, consensus and on-chain contracts live in a separate
repository.

## Checks

A plan task passes when its checks pass. A run checks each try in this order:

1. **What the try changed.** A try that deletes, empties or skips a test, takes out asserts, or edits
   a file the checks depend on (a script they run, the plan, a test runner's settings or roko's own
   check settings) without the plan giving it that file is turned down before anything runs, and
   the next try is told why. Adding tests is fine. Code that could pass its tests without doing the
   work is flagged, and such a try reads unverified even when its checks pass.
2. **The task's own `verify` commands**, written in the plan.
3. **The workspace's rungs**, `[[gates.rungs]]` in `roko.toml` (`roko init` writes them for the
   project it finds), except a rung whose command one of the task's steps already runs. A plan opts
   out with `workspace_rungs = false` in its `[meta]`. Task prompts list the rungs, and
   `roko plan validate` shows which will run.
4. **Deeper checks where they are due.** Random audits re-check a sample of passed tries; a kind of
   task that lets wrong results through is checked more deeply on later runs: its checks run three
   times, a hidden suite is written from its spec, and in Rust, clippy and mutations of the functions
   it changed.

A failed check goes back to the task, named, with the lines it failed on. After two failed tries on
one model, the task moves up to a stronger model, at most two steps. When every task in a plan has
passed, roko merges the work and runs the plan's own check (`[meta] verify`) on the result; a Rust
project without one gets a default (formatting, lints, and the tests of the crates the plan
changed). The work stays off the run's branch until that check passes.

`roko plan run --rich-topology` adds a gate step to each task that runs roko-gate's full pipeline:
up to seven rungs, depending on the task (compile, lint, test, public API, generated tests, property
tests and integration). Gate thresholds adapt from recorded outcomes and persist to
`.roko/learn/gate-thresholds.json`, and `roko learn gates` shows them.

## Learning

roko records its own performance and feeds it back into routing, prompts and knowledge. The `roko
learn` views read those records:

```bash
roko learn all                       # everything at once: routing, reuse, knowledge and more
roko learn router                    # how roko picks a model
roko learn rungs                     # how each rung of the model ladder did
roko learn patterns                  # failure patterns, most frequent first
roko learn efficiency                # tokens, latency, cost and gate results per turn
roko knowledge query "authentication patterns"
roko knowledge stats
roko knowledge dream run             # offline consolidation of recent episodes
```

The router's view, from the Undertow build:

```
◆ roko  learn router
  how roko picks a model

  Routing  42 observations · static (it moves to confidence at 50 observations and to UCB at 200)
           Graph tasks start on the model ladder's rung; the router's pick is recorded beside it
           49 outcomes: gpt-5.4 10 tries, 9 passed · gpt-5.4-mini 39 tries, 35 passed
           no outcomes yet: claude-sonnet-4-6, glm-4.7 (unavailable), gpt-5.6-luna, gpt-oss-120b

  Read from .roko/learn/cascade-router.json.
```

## Deployment

### HTTP control plane

```bash
roko serve                                    # 127.0.0.1:6677, in the foreground
roko serve --port 9090
roko serve --detach --workdir ~/code/app      # in the background; returns once it answers
roko serve --detach --json --idle-exit 3600   # one JSON object; exits after an idle hour
roko serve status --all                       # every serve on this machine
roko serve stop --workdir ~/code/app          # --force stops one with runs going
roko serve restart --all                      # move idle serves to this roko binary
```

Besides the portal and the `/api/` routes, it serves SSE and WebSocket streams, `GET /ready`, and
`GET /health`, the probe that the `Dockerfile` and `fly.toml` use.
`python3 tools/http_route_inventory.py` lists the routes.

Each project runs its own serve. `--detach` starts it in its own session, so it outlives the
terminal or app that started it, and writes its output to `.roko/logs/serve.log`. Without `--port`
it takes the configured port when that is free, else one the OS picks. It is idempotent: a serve
that runs for the project already is reported, not started again. A serve records who it is in
`.roko/runtime/serve.json` and in `~/.roko/runtime/serves/`, and on a loopback bind `GET /health`
answers with the same `instance_id`, so a client can tell it from another project's serve.
SIGINT, SIGTERM and SIGHUP shut it down gracefully and remove those files. `./dev.sh install`
puts a release build at `~/.cargo/bin/roko` and runs `roko serve restart --all`.

### Agents and editors

```bash
roko agent create --name X --domain Y    # create an agent from a manifest
roko agent serve --agent-id X            # per-agent HTTP sidecar
roko agent chat --agent X                # interactive chat with a running agent
roko acp                                 # Agent Client Protocol server for editors
```

The sidecar's endpoints are described in [`crates/roko-agent-server/README.md`](crates/roko-agent-server/README.md).

### Daemon, worker and cloud

```bash
roko daemon start --port 9090    # start in the background
roko daemon status
roko daemon logs --follow
roko daemon stop
roko daemon install              # install as a launchd or systemd service
roko worker --port 8080          # run as a deployed worker
roko deploy railway              # also: fly, docker
```

## Configuration

roko reads the nearest `roko.toml` at or above the working directory and layers it over the
provider, model and agent defaults in the global `~/.roko/config.toml`. `ROKO_CONFIG=<file>` replaces the project file, and a few named environment
variables such as `ROKO_MODEL` override single fields (`roko config env` lists them).
`roko config path` prints the files in use.

### Minimal config

```toml
config_version = 2

[providers.claude_cli]
kind = "claude_cli"
command = "claude"

[models.claude-sonnet-4-6]
provider = "claude_cli"
slug = "claude-sonnet-4-6"

[agent]
default_model = "claude-sonnet-4-6"

[[gates.rungs]]
name = "compile"
command = "cargo check --workspace"
timeout_secs = 120
required = true

[[gates.rungs]]
name = "test"
command = "cargo test --workspace"
timeout_secs = 300
required = true

[budget]
max_plan_usd = 10.0
max_task_usd = 1.0
max_turn_usd = 0.5
```

`roko init` writes a full `roko.toml` with the defaults spelled out.

### Config management

```bash
roko setup --global                         # interactive wizard for the global config
roko config show                            # effective merged config
roko config validate                        # check keys, providers and models
roko config migrate                         # upgrade a legacy config
```

### GitHub workflow automation

The GitHub integration is configured under `[github]` in `roko.toml`, with `GITHUB_TOKEN` exported.
Inspect the effective setup without starting the server:

```bash
roko github status
roko --json github status
```

Inbound webhooks are verified with `[webhooks.github] secret`, given as a `${VAR}` reference such as
`${GITHUB_WEBHOOK_SECRET}`. The
[GitHub integration guide](docs/v3/depth/19-tools/github-integration.md) covers what the integration does and
what it does not, credentials, MCP configuration, branch naming, webhooks, CI validation, and troubleshooting.

### Fast self-development lane (opt-in)

For a small, well-scoped local plan in this repository, the bounded FAST wrapper runs the existing
debug binary instead of `cargo run`:

```bash
./dev.sh fast plans/my-plan
```

Every FAST task must author exactly one `verify` command. The patching agent is told not to build
or test, and each attempt is capped at 6 turns and 90 s; the runner owns that one check, builds it
in the `dev-fast` profile, never runs `cargo fix`, and writes a private evidence bundle under
`.roko/evidence/`.

```bash
./dev.sh feedback --run-id <run-id>             # deterministic factual debrief
./dev.sh evidence-validate .roko/evidence/<run-id>  # strict terminal/JSONL/secret/size checks
./dev.sh score --bundle-root .roko/evidence         # p50/p95 across captured runs
./dev.sh cache status                           # inspect caches without mutation
python3 scripts/dev_benchmark.py list           # inspect fixed-SHA benchmark lanes
```

FAST is an interactive feedback lane, not release proof. Do not use it for migrations, auth,
safety, persistence, payment, or other high-risk changes, and still run the contribution checks
below before merging. See [FAST development](docs/v3/depth/31-self-hosting/07-fast-development.md) for the
contract and its boundaries, and [run evidence bundles](docs/v3/depth/31-self-hosting/08-evidence-bundles.md)
for what a run's bundle holds and how it is checked.

## CLI quick reference

| Command | What it does |
|---------|-------------|
| `roko init [path]` | Create `.roko/` and `roko.toml` |
| `roko run "<prompt>"` | Run a prompt as a checked task, or as a generated plan |
| `roko run --plan "<prompt>"` | Write a plan for the prompt, show it, and run it once you confirm |
| `roko plan generate "<prompt>"` | Write a plan to `plans/<slug>/` without running it |
| `roko run plans/<dir>` | Execute a plan directory through the Graph engine (also `roko plan run <dir>`) |
| `roko plan status <dir>` | Show a plan's last run: each task, the plan check, where the work went, and the next step |
| `roko research topic "<topic>"` | Research with citations |
| `roko status` | What is running, how the last runs ended and what they spent (`--details` adds roko's internals) |
| `roko github status` | GitHub config, auth, plan PR, CI, and failure-issue status |
| `roko dashboard` | Interactive terminal dashboard |
| `roko knowledge query "<topic>"` | Search durable knowledge |
| `roko knowledge dream run` | Run offline knowledge consolidation |
| `roko config providers list` | Show the configured providers |
| `roko serve` | Start the HTTP control plane and portal |
| `roko daemon start` | Start the background daemon |
| `roko deploy railway` | Deploy to Railway |

`roko help <command>` documents every command. The full reference, with flags and examples, is
[docs/v3/28-CLI.md](docs/v3/28-CLI.md).

## Building and testing

```bash
cargo build                                         # the roko binary and the MCP servers
cargo +nightly fmt --all                            # format
cargo clippy --workspace --no-deps -- -D warnings   # lint
cargo test --workspace                              # test
```

The Rust toolchain comes from `rust-toolchain.toml`, and rustup installs it on first use.
[`CONTRIBUTING.md`](CONTRIBUTING.md) lists the other prerequisites, says what each check proves, and shows how to
run the tests the way CI does.

### Running a single crate

```bash
cargo test -p roko-core
cargo test -p roko-agent
cargo test -p roko-gate
```

## Roadmap and open work

Roko is under active development. Plans and open work live in the work graph under
[`work/`](work/README.md):

- [`work/NOW.md`](work/NOW.md): what to work on next, goal by goal.
- [`work/STATUS.md`](work/STATUS.md): every open item, grouped by subsystem.

The component table in [`CLAUDE.md`](CLAUDE.md) says where each subsystem lives.

## Contributing

Contributions are welcome. [`CONTRIBUTING.md`](CONTRIBUTING.md) covers building and checking roko, the
repository layout, how work is tracked and committed, the test rules, where to add a provider, a gate, a command
or a route, and what CI checks. [`docs/README.md`](docs/README.md) maps the rest of the documentation, with
[`docs/v3`](docs/v3/00-INDEX.md) as the canonical design tree, and [`CLAUDE.md`](CLAUDE.md) has the component map.

## License

MIT OR Apache-2.0 (dual-licensed).
