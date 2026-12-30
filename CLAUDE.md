# Roko

Roko is a Rust toolkit for building agents that build themselves. How it works and why: `docs/ARCHITECTURE.md`.
How to build, test and change it: `CONTRIBUTING.md`. The docs map: `docs/README.md` (`docs/v3` is the canonical
reference tree; `docs/archive/` is historical). Every crate has a README.

**Goal**: roko is a cybernetic multi-agent orchestration harness. it turns requests into plans, executes their tasks
via Claude agents, validates with gates, and persists results. The core loop is wired. Your job
is to use it and improve it.

**Status is not tracked in this file.** What to work on next: `work/NOW.md` (generated from the goals in
`work/goals.toml`). All open work: `work/STATUS.md`; p0/p1 only: `work/CLAUDE-OPEN.md`; history: `work/history/`. Item format and rules are in
`work/README.md`. The old status table, programme rollup and priority list are frozen, along with
a list of their known-stale claims, in `work/history/claude-md-status-2026-09-28.md`.

## Components

What each subsystem is and where it lives. The table makes no maturity or status claims.

| Component | What it is | Where |
|---|---|---|
| Kernel | `Signal` (`Engram` is its legacy alias) and the 8 kernel traits | `crates/roko-core/` (`src/signal.rs`, `src/traits.rs`) |
| Graph engine | The only plan executor: a DAG of Cells with topology, cost state and checkpoints | `crates/roko-graph/` (`src/engine.rs`) |
| Graph plan execution (host side) | Plan runner, control, delivery, feedback, workspaces and per-task dispatch for Graph runs | `crates/roko-cli/src/graph_execution/`, `crates/roko-cli/src/graph_task_dispatch.rs` |
| Runner support modules | Gate dispatch, persistence (record paths, event log writers, gate thresholds), event line formatting, merge, plan loading/DAG, queue manifests. The Runner-v2 event loop was deleted on 2026-09-06, the `runner::run()` stub was removed in `725f21e05`, and its run-state, resume, output-sink and preflight modules in December 2026 | `crates/roko-cli/src/runner/` |
| Agent dispatch | Provider-neutral dispatch, prompt building, model routing; provider adapters | `crates/roko-cli/src/dispatch/`, `crates/roko-agent/` (`src/dispatcher/mod.rs`) |
| Gates | Gate implementations and the rung pipeline; a Graph run checks a task through its authored verify steps and then `[[gates.rungs]]` in `graph_task_dispatch/verification.rs`; `run_gate_once` is kept only for its own tests until gap-c42c8e removes it; `ProductionGateService` runs the rich-topology plan-gate cells and the audit re-run | `crates/roko-gate/`, `crates/roko-cli/src/graph_task_dispatch/verification.rs`, `crates/roko-cli/src/runner/gate_dispatch.rs` |
| Prompt assembly | Layered system prompt builder; each role's identity text; `RoleSystemPromptSpec`, the one constructor of plan, editor and chat system prompts | `crates/roko-compose/` (`src/system_prompt_builder.rs`, `src/role_identity.rs`, `src/role_prompts.rs`), `crates/roko-cli/src/dispatch/prompt_builder.rs` |
| Safety | Role authorization, pre/post checks; `EffectiveToolPolicy`, the one per-call tool check (role profiles, contracts, MCP server tiers read from tool annotations); one shell-command policy (`check_shell_command`) on every agent path, which the Claude CLI hook applies by running `roko hook pre-tool-use` | `crates/roko-agent/src/safety/`, `crates/roko-std/src/tool/builtin/sandbox/shell.rs` |
| Diagnostics and authored graphs | The diagnostic service and the controller behind `roko graph run` (the `RuntimeServices` facade was deleted on 2026-12-10, find-2ebc2a: nothing built it in production) | `crates/roko-execution/` (`src/diagnostics/`, `src/authored_graph.rs`) |
| Process supervision | ProcessSupervisor, event bus, cancellation | `crates/roko-runtime/` |
| Execution state | Per-plan Graph checkpoint and activity log; since checkpoint schema v5 the checkpoint's committed generation holds spend, holds and the raised ceiling (find-b6a2af) | `.roko/state/graph/<plan>/` (`checkpoint.json`, `activities.jsonl`; checkpoints older than v5 also have `costs.json`) |
| Episodes | Per-turn episode records. `hdc_fingerprint`, written only when `[learning] episode_hdc_fingerprint = true` (off by default), is `HdcVector::from_seed` of the serialized prompt and outcome, i.e. one 64-bit FNV-1a hash expanded into a vector. It identifies exact inputs; it does not measure semantic similarity | `crates/roko-cli/src/runtime_feedback/episodes.rs`, `crates/roko-primitives/src/hdc.rs`, `.roko/episodes.jsonl` |
| Learning | Model routing (CascadeRouter), bandits, playbooks, prompt experiments, efficiency events | `crates/roko-learn/`; state in `.roko/learn/` (`cascade-router.json`, `gate-thresholds.json`, `efficiency.jsonl`) |
| Knowledge and dreams | Durable knowledge store, distillation, tiers; offline Dream consolidation | `crates/roko-neuro/`, `crates/roko-dreams/` |
| Affect | Daimon affect engine and dispatch modulation | `crates/roko-daimon/` |
| Plan authoring and research | `roko run --plan` / `roko plan generate` (prompt -> plan; the one plan generator) and `roko research` | `crates/roko-cli/src/plan_generate/`, `crates/roko-cli/src/plan_authoring.rs`, `crates/roko-cli/src/commands/run_cmd.rs`, `crates/roko-cli/src/research.rs`; data in `plans/`, `.roko/research/` |
| HTTP control plane | REST, SSE and WebSocket API on :6677 | `crates/roko-serve/` (`src/routes/`) |
| Per-agent sidecar | HTTP sidecar for a single agent | `crates/roko-agent-server/` |
| ACP server | Agent Client Protocol server for editors | `crates/roko-acp/` |
| MCP | MCP client plus roko's own MCP servers | `crates/roko-agent/src/mcp/`, `crates/roko-mcp-*/` |
| TUI and chat | ratatui dashboard (`roko dashboard`) with a file watcher; one chat front end, with one set of slash commands, for bare `roko` on a terminal and `roko agent chat` (one agent, over HTTP, or in process with `--provider`) | `crates/roko-cli/src/tui/` (`fs_watch.rs`), `crates/roko-cli/src/chat_inline/`, `crates/roko-cli/src/chat_session.rs` (in-process turns), `crates/roko-cli/src/serve_client.rs` (the HTTP chat client), `crates/roko-cli/src/unified.rs` |
| GitHub integration | `roko github status`; `GitHubOps` trait with no-op and live adapters; `[github]` config | `crates/roko-cli/src/commands/github.rs`, `crates/roko-cli/src/github_ops.rs`, `crates/roko-cli/src/github_ops_impl.rs`, `roko.toml` |
| Plugins | Plugin manifests, declarative tools, capability policy, dependency resolution | `crates/roko-plugin/` |
| Chain primitives | Chain client plus local registry, marketplace, arena and DeFi state machines; parked (see below) | `crates/roko-chain/` |
| Signal log | The kernel substrate's log (`FileSubstrate`; a legacy `engrams.jsonl` is read only as a fallback). `roko serve` writes it; plan runs do not. `roko status` and `roko replay` read it | `.roko/signals.jsonl` (path logic in `crates/roko-core/src/layout.rs`) |
| Plan run records | What a plan run writes: per run, an attempt-open line and one settled verdict per attempt (`attempts.jsonl`) and the run manifest (`manifest.json`); for the workspace, the run's dashboard events (`events.jsonl`); per plan, the execution state above | `.roko/runs/<run>/` (`attempts.jsonl`, `manifest.json`), `.roko/events.jsonl` |

## Parked (off the default build)

Decision 9201 parked what the plan path never uses behind cargo features that are off by default
(the conductor stays on). A default `roko` build leaves these out; build with
`cargo build -p roko-cli --features <feature>` (or `-p <crate>` for a crate feature) to bring one
back. Line counts are in `benchmarks/park/`.

| Feature | Crates | Brings back |
|---|---|---|
| `chain` | roko-cli, roko-serve | roko-chain, the 17 `chain.*` tools, the chain-family routes (501 without it), chain state and feed agents, x402 paid feeds, chain jobs |
| `alloy-backend` | roko-cli, roko-serve | Real EVM JSON-RPC (implies `chain`) |
| `groups` | roko-cli, roko-serve | Agent groups and pheromone state, and their routes |
| `relay` | roko-cli, roko-serve | Relay registration, the subscription and feed relay bridge, the `/relay` proxy |
| `cognitive-clock` | roko-cli, roko-runtime | The heartbeat clock, `CorticalState`, the theta and delta consumers and sinks, the attention auction, heartbeat probes |
| `cross-cut-functors` | roko-compose, roko-daimon | The cross-cut functors and `CrossCutArbitrator`, and the daimon's somatic TA (`somatic_ta.rs`), which only the daimon functor uses |
| `spc` | roko-gate | CUSUM, EWMA and BOCPD detectors, PELT, Hotelling's T-squared |
| `active-inference` | roko-learn | The expected-free-energy tier selector |
| `knowledge-decay` | roko-cli, roko-serve, roko-runtime | `roko serve`'s knowledge-demurrage timer and roko-runtime's demurrage consumer, which every ~2.8 h lowered every knowledge entry's confidence and balance whatever its use (bug-dd5dca, bug-429315; backlog 9231, Will's decision 12) |
| `channels` | roko-core, roko-runtime | The `ChatBridge` contract and `PlatformRegistry`, the six stub platform adapters (Discord, Slack, Matrix, Mattermost, Telegram, WhatsApp), `ChannelBindingRouter`, and the `[[platforms]]` and `[[channels]]` config types (decision 12) |

## Critical rules

### 1. NEVER reimplement what already exists
Search before writing: `grep -rn 'FunctionName\|StructName' crates/ --include='*.rs' | grep -v target/`
This codebase has duplicate implementations from parallel development. CHECK FIRST.

### 2. WIRE, don't build
The pattern in this codebase is "built but never connected." Before building anything new,
check if existing code just needs to be called from the runtime. If your change isn't visible
via `cargo run -p roko-cli -- <subcommand>`, it's probably wrong.

### 3. Verify before marking done
Run the actual code path. "Code exists" != "feature works". Test via CLI, not just unit tests.

### 4. Track work in the work graph, and close what you finish
Open work lives in `work/items/`, one file per item; the rules are in `work/README.md`. A new gap or bug
becomes a new item (anchors, a body that follows the template, a verify command). When your change
finishes an item, close it in the same flow: end the commit message with `Closes: <id>` and run
`python3 tools/work.py close <id> --commit HEAD --evidence "…"`. Items that nobody closes go stale, which
is what happened to the old backlog. `.roko/GAPS.md` and `tmp/backlog/` are frozen.

## Architecture

The primary protocol noun is `Signal` (`roko-core/src/signal.rs`); `Engram` is its legacy
alias. The kernel exposes 8 traits, each with production implementations (Store, ColdStore,
Score, Verify, Compose, React, Bus, Connect; `roko-core/src/traits.rs`). Missing or unknown
safety contracts fail closed: unsupported tool use is denied.
The conceptual workflow is query -> score -> route -> compose -> act -> verify -> write ->
react. Production ownership is explicit: `roko run` sizes a prompt and runs it as a one-task plan,
or as a plan it writes first, with `run_graph_plan` (backlog #276 retired `WorkflowEngine`); plans
use the Graph engine,
which is the only plan executor and calls the subsystems through their concrete types, not
through a generic loop over the traits. Backlog #260 made Graph the default. The
Runner-v2 event loop was deleted on 2026-09-06 (`6b5da8616`), and the `--engine` flag that
selected it is gone (find-8b5295).
`#NNN` numbers in this file are backlog items, not GitHub PRs.

## Self-hosting workflow

This is how roko develops itself. Plans are the unit of work: a request (a prompt, or a written
spec passed with `--from-file`) becomes a plan, a person can review and edit it, and then it runs.
Each step is a CLI command that exists today:

```bash
# 1. Write a plan from a request: plans/<slug>/tasks.toml + plan.md (nothing runs yet)
cargo run -p roko-cli -- run --plan --dry-run "Wire SystemPromptBuilder into runner"
#    (the same as: cargo run -p roko-cli -- plan generate "Wire SystemPromptBuilder into runner")

# 2. Optional: improve the plan with research-backed decomposition
cargo run -p roko-cli -- research enhance-plan wire-systempromptbuilder-into-runner

# 3. Review or edit plans/<slug>/, then lint it
cargo run -p roko-cli -- plan validate plans/wire-systempromptbuilder-into-runner

# 4. Execute the plan (agents run tasks, gates validate, state persists)
cargo run -p roko-cli -- run plans/wire-systempromptbuilder-into-runner

# 5. Resume if interrupted
cargo run -p roko-cli -- run plans/wire-systempromptbuilder-into-runner --resume-plan

# 6. Watch progress
cargo run -p roko-cli -- dashboard

# 7. Check status
cargo run -p roko-cli -- status
```

`roko run --plan "<prompt>"` does steps 1 and 4 in one go: it writes the plan, shows it, and asks
before running it. Only `--yes` runs it without asking (`--json` does not): with no terminal to ask
on, as for an agent, a pipe or CI, it keeps the plan, prints the command that runs it
(`roko run plans/<slug>`) and exits 2 without running anything. A small change needs no plan:
`roko run "<prompt>"` sizes the prompt and runs a small one as one checked task. `roko run` refuses
(exit 1) an option that the run it takes would not use, rather than drop it: `--effort` on a plan
directory, `--context` on a prompt that runs as one task. The PRD pipeline
(`roko prd`) and `roko do` were removed on 2026-10-02 (`tmp/workflow-audit/`), and their
parse-and-exit stubs went on 2026-12-10 with `roko develop`, `dev`, `up`, `tune` and `layer-check`
(find-8b5295). Every command takes the global `--workdir <dir>`, which wins over `--repo`.

### Opt-in FAST self-development

For an eligible small/local plan with a prebuilt `target/debug/roko`, prefer the bounded wrapper:

```bash
./dev.sh fast plans/<plan-directory>
```

Each FAST task must define exactly one authored `verify` command. On the Graph engine FAST bounds
prompt context, stops the run at `ROKO_FAST_PLAN_DEADLINE_SECS` (exit 143, reported as
`deadline`), caps each task attempt at `ROKO_FAST_MAX_AGENT_TURNS` turns (default 6) and 90 s,
tells the agent to patch and hand off without running Cargo, builds simple cargo verify commands
in the `dev-fast` profile, and never runs `cargo fix` after a failed verify
(`crates/roko-cli/src/graph_execution/fast_lane.rs`); `./dev.sh fast` also captures a private
evidence bundle in `.roko/evidence/<run>/` (`scripts/run_evidence.py`). It is not appropriate for
safety, auth, persistence, migration, payment, or other high-risk changes. FAST evidence does
**not** replace the mandatory pre-commit checks in the Building section.

## CLI commands reference

### Core workflow
| Command | What it does |
|---|---|
| `roko init` | Create `.roko/` directory and `roko.toml` |
| `roko setup` | Interactive setup wizard: detect providers, init workspace, verify; `--global` writes the global config |
| `roko run "<prompt>"` | Size the prompt: one checked task, or a plan written first and then run (`commands/run_cmd.rs`) |
| `roko run --plan "<prompt>"` | Always write a plan first, shown like a run: a live line while it writes, then the plan's tasks (`--dry-run`: write it and stop; on a terminal it asks before running) |
| `roko run plans/<dir>` | Run an existing plan directory, as `roko plan run` does (`--fresh`, `--resume-plan`, `--tui`) |
| `roko show [subject]` | Inspect workspace state: costs, agents, knowledge, plans, learning, history; `--follow` streams the live events of this workspace's roko serve (`--serve-url` names another; `--json`: one JSON line per event) |
| `roko status` | What is running, how the last runs ended, what they spent, and one Next command; `--details` adds signal counts, efficiency and thresholds |
| `roko doctor` | Diagnose workspace bootstrap state |
| `roko doctor disk/network/clean` | Report free space, stale targets, worktrees, or network reachability; `clean` deletes orphaned temp, `.corrupted` and stale lock files from `.roko/learn/` and the directories beside it |
| `roko diagnose <plan-id>` | Diagnose why a plan failed, in the run view's style: each task as the run left it; for one that failed, its check, a line per try and what the check printed, once; then Next, the command that runs it again (`--json` for JSON, `--verbose` adds the tries of the tasks that passed) |
| `roko resume [run-id]` | Resume a plan execution from its last checkpoint |
| `roko github status` | Inspect GitHub config, authentication, the PR/CI state of plan and run branches, and failure issues |
| `roko think "<question>"` | Research a question without executing agents or changing files |
| `roko note "<text>"` | Capture a quick note (no LLM, instant, with optional tags) |
| `roko login [url]` | Authenticate with a roko-serve instance (browser or API key) |
| `roko logout` | Remove stored credentials |
| `roko whoami` | Show current authentication status |
| `roko vision-loop <file>` | Iterative vision-guided UI refinement loop; exits 0 only when the score held at the target (`--json`: the whole result) |
| `roko history [id]` | List or show past chat session summaries |
| `roko cache status/prune` | Inspect and safely prune workspace-local build/evidence caches |

### Planning
| Command | What it does |
|---|---|
| `roko plan list/show/create` | Manage plans |
| `roko plan run <dir>` | Execute plans through the Graph engine (the only engine). On a terminal it shows the live view: a line per task and a footer of tasks, time and spend, then a summary ending in one Next command; `--tui` opens the dashboard instead. `--no-holdout` runs it in maximize mode (decision 4115) |
| `roko plan generate/regenerate` | Generate a plan from a prompt, file or notes (runs nothing), or regenerate one in place |
| `roko plan revise <dir>` | Revise a plan from feedback with the planner model, which also sees how its last run failed, and print what changed task by task; written only when it validates |
| `roko plan prepare <dir>` | Write a plan's companion documents beside its `tasks.toml` (`brief.md`: artifacts, task map, risks), which dispatch adds to each task prompt; no model runs unless `--full` |
| `roko plan import --mori <dir>` | Import mori plan directories (`.mori/plans/<plan>/`) as roko plans, their checks included; no model runs |
| `roko plan index` | Rebuild or verify the deterministic plans index |
| `roko plan pause/resume/cancel` | Pause, resume, or cancel a running plan |
| `roko plan retry <dir>` | Retry failed tasks in a plan |
| `roko plan budget raise <plan> --to <usd>` | Raise a running plan's budget ceiling for the rest of its run; its checkpoint keeps it, so a resume does too |
| `roko plan review <plan> <task> --approve/--reject` | Approve or reject a task held for review (`[meta] approval = "per_task"`); a rejection's `--note` is the next attempt's feedback |
| `roko plan status <dir>` | Show a plan's last run in the run view's style: each task as the run left it, the plan check, where the work went, and Next |
| `roko plan queue show/validate/init` | Queue manifest operations |
| `roko plan validate <dir>` | Lint tasks.toml without executing: each problem once under its task, then `Ready to run` or what stops it, and Next |
| `roko plan audit` | Reconcile each plan's `tasks.toml` statuses with the Graph runs on record; exits 1 on an error finding |

### Agents
| Command | What it does |
|---|---|
| `roko agent create --name X --domain Y` | Create agent from manifest |
| `roko agent delete --name X` | Delete an agent and clean up its state (ordered 8-step shutdown) |
| `roko agent start --name X` | Start a long-running agent |
| `roko agent stop --name X` | Stop a running agent |
| `roko agent list` | List agents with status |
| `roko agent status --name X` | Detailed agent health |
| `roko agent serve` | Start per-agent HTTP sidecar |
| `roko agent chat --agent X` | Interactive chat REPL with an agent |

### Research
| Command | What it does |
|---|---|
| `roko research topic "<topic>"` | Deep research with citations |
| `roko research search "<query>"` | Direct web search (Perplexity) |
| `roko research enhance-plan/enhance-tasks` | Improve a plan (or its tasks) with research; rewrites the plan in place |
| `roko research analyze` | Analyze execution data |
| `roko research list` | List all research artifacts |

### Knowledge (neuro + dreams + custody + archive)
| Command | What it does |
|---|---|
| `roko knowledge query "<topic>"` | Search durable knowledge store |
| `roko knowledge stats/gc` | Store statistics (retired entries and how often their lessons were learned again), garbage collection |
| `roko knowledge retire <id> --reason "…"` | Retire one entry: retrieval skips it, and `.roko/neuro/knowledge-retired.jsonl` keeps it retired through restores, imports and rollbacks |
| `roko knowledge backup/restore` | Backup with genomic bottleneck, restore with decay |
| `roko knowledge sync <peer>` | Mesh knowledge sync |
| `roko knowledge dream run/report/schedule` | Dream consolidation cycle |
| `roko knowledge dream journal` | Dream journal entries |
| `roko knowledge export/import` | Export or import knowledge entries |
| `roko knowledge backfill-hdc` | Backfill HDC fingerprints for existing entries |
| `roko knowledge custody list/show/verify` | Custody audit chain |
| `roko knowledge archive` | Cold storage archival |

### Learning & feedback
| Command | What it does |
|---|---|
| `roko learn all/router/efficiency/episodes` | Inspect learning state |
| `roko learn experiments list/create/conclude/report` | Prompt A/B experiments |
| `roko learn playbooks/sections/tools/role-costs/graduation` | Show the playbook store, per-section prompt pass rates, tool usage, per-role cost profiles, or the graduation policies' state |
| `roko learn feedback-proof` | Trace one feedback loop end to end: knowledge ingested, injected, gate pass, confirmation |
| `roko learn rungs` | How each rung of the model ladder did over the runs: tries, verified passes, time and cost per pass, and whether a higher rung beats a lower one |
| `roko learn sizing` | First-try verified pass rate by task tier and size, with the size limits it supports |
| `roko learn reflexes` | Show T0 reflex rules (count, top five by hits, recent demotions) |
| `roko learn patterns` | Show failure patterns, most frequent first (`--graduate`: the ones ready to become a lint or verify step) |
| `roko learn probes list/clear` | List the ladder's rung probe verdicts; `clear <model>` (or `--all`) has the next run probe those rungs again |
| `roko learn self-model fit/replay` | Fit the M3 self-model over the run logs, or replay routing policies over a run-record matrix |
| `roko learn loops` | The M2 loop census, read-only: each learning loop's state, reason and evidence, and its exposure, influence and benefit |
| `roko learn loops canary/clear/fault` | Trace a loop's canary (dry, in process); clear a tripped loop audit, which a person does, with a reason; or break a loop to see where its canary finds the break (fault-injection builds) |
| `roko learn telemetry check/route-report` | Check a run's attempt records (exits non-zero when a check fails), or report routing outcomes per decision source |
| `roko learn homeostasis status/replay` | M1, the ultrastable controller: its saved state, or a replay over a stream (read-only, except what `replay --out` writes) |
| `roko learn commits` | What the guarded stores (router, knowledge, harness) committed, rolled back and restored, newest first (read-only) |
| `roko learn rollback <store> --to <N>` | Restore a guarded store to a version it keeps, recorded as a person's restore; refused while a plan run holds the workspace |
| `roko learn econ prices` | Show the price snapshot's rows with their source URLs |
| `roko learn gates` | Show adaptive gate threshold state |
| `roko learn knowledge-stats` | Show durable knowledge entry counts |
| `roko learn inspect gates/routing/budget` | Read-only subsystem inspection (thresholds, routing, budget) |
| `roko audit status/replay/reveal/incidents` | What the random deep audits of green attempts found, read-only: window estimates, the strictness ladder, routing trust, a lottery replay, a run's draws recomputed from its revealed key, incidents |

### Jobs
| Command | What it does |
|---|---|
| `roko job list/create/show/execute/cancel/recover` | Manage marketplace jobs; `recover` completes an interrupted job's durable submission, or opens the job again |
| `roko job match` | Find matching jobs for an agent's capabilities |

### Configuration
| Command | What it does |
|---|---|
| `roko config show/path/edit/set` | Core config management (the global-config wizard is `roko setup --global`) |
| `roko config validate [--quick]` | The one config health check: syntax, schema, invariants, references, unset key variables, settings `plan run` ignores, and (without `--quick`) each provider's base URL |
| `roko config migrate` | Legacy config migration |
| `roko config export` | Export config as environment variables for a deployment target |
| `roko config env` | List all recognized environment variables with descriptions |
| `roko config providers list/health/test/reset-health` | LLM provider inspection; `reset-health` clears a provider's persisted circuit once its cause is fixed, so runs route to it again |
| `roko config providers available/discover/add/catalog` | Provider discovery and setup |
| `roko config models list/route` | Model inspection and routing |
| `roko config subscriptions list/add/remove/enable/disable` | Event subscriptions |
| `roko config events` | Configured event sources |
| `roko config plugins list/install/remove/audit/publish` | Plugin management |
| `roko config secrets set/get/list/rotate/check` | Provider keys in `~/.roko/.env` (`--project`: a workspace's `namespace.key` secrets in `.roko/secrets.toml`); `check` checks the config's `${VAR}` references |
| `roko config mcp list/test/add` | MCP server configuration |
| `roko config preset gates/routing/budget/model/chat-host` | Apply validated config presets (with --dry-run, --yes); `chat-host` gives `roko.toml` the data-model boundary the runs a chat host starts over `/mcp` need |

### Server & deployment
| Command | What it does |
|---|---|
| `roko serve` | Start HTTP control plane on :6677 (count routes with `python3 tools/http_route_inventory.py`); `--detach [--json] [--idle-exit SECS] [--wait SECS]` starts it in the background and returns once it answers (idempotent; configured port if free, else one the OS picks); `roko serve status\|stop\|restart [--workdir W \| --all] [--json] [--force]` report, stop or restart project serves (`~/.roko/runtime/serves` registry; busy ones need `--force`); `roko serve link [--workdir W] [--open]` prints the portal's sign-in link of a project's running serve |
| `roko acp` | Start ACP (Agent Client Protocol) server for editor integration |
| `roko daemon start/stop/restart/reload/status/logs/install/uninstall` | Daemon lifecycle; `install` keeps this project's daemon running (a launchd login item, a systemd user service), `uninstall` removes it |
| `roko deploy railway/fly/docker` | Cloud deployment |
| `roko showcase passphrase new/hash` | Make the public showcase's login passphrase, or hash one read from stdin, and print its Argon2id PHC string (the `ROKO_SHOWCASE_PASSPHRASE_HASH` deploy secret) |
| `roko worker` | Run as a deployed worker, on `--port`, else `PORT`, else 8080. `POST /task` and `GET /status` need its `ROKO_WORKER_TOKEN` as a bearer token, and it refuses to listen off loopback (`--bind`, default `0.0.0.0`) without one; a task names no command or path |

### Graph, feeds, recipes, and triggers
| Command | What it does |
|---|---|
| `roko graph run/validate/show` | Execute, validate, and inspect graph definitions (DAGs of cells) |
| `roko feed list/status/start/stop/health/discover/search` | Inspect and manage runtime data feeds: their health, the feed types that can start, a search over them |
| `roko recipe list/show/validate/run` | Manage and evaluate pure-data feed recipes |
| `roko trigger list/show/create/fire/history` | Manage trigger bindings; `history` shows the durable firing history |

### Utilities
| Command | What it does |
|---|---|
| `roko dashboard` | Interactive ratatui TUI (F1–F10 tabs) |
| `roko screenshot` | Capture the TUI's screens as text files, for headless inspection |
| `roko replay <hash>` | Walk signal DAG by hash |
| `roko inject <session> <payload>` | Signal injection |
| `roko index build/rebuild/search/stats` | Code intelligence index |
| `roko impact` | Which crates the current changes affect, and their reverse dependents (`--base <ref>`, `--files …`) |
| `roko run-index repair` | Inspect or rebuild derived per-run event indexes |
| `roko bench demo/swe/viability` | Run benchmark evaluations and write learning telemetry; `viability` runs the ViabilityBench driver with the arguments after `--` |
| `roko demo setup/warm` | `setup` builds the release binary, runs `roko init` where `.roko/` is missing and prints how to run the demo; `warm` sends five fixed demo prompts, one live model call each, then counts the files in `.roko/demo-cache/` |
| `roko new <type> <name>` | Scaffold boilerplate |
| `roko safety controls` | List the immune controls in force: agents denied before dispatch, tools refused in the workspace |
| `roko safety release <agent> --reason <why>` | Release an agent's control, or a tool's (`--tool`, `--scope`), with an audit line (`by`, `reason`, `via`). Only a person releases one: the default bash policy refuses the command, and it exits 1 under the variables roko sets on its agents and checks |
| `roko effects list/show/approve/reject` | List, inspect and approve or reject a staged (held) tool call |
| `roko explain <topic>` | Concept explainer (3 depth levels) |
| `roko completions <shell>` | Shell completion scripts |

## Key crates

| Crate | Path | What |
|---|---|---|
| roko-core | `crates/roko-core/` | Signal + 8 kernel traits, types, config, tools, errors |
| roko-agent | `crates/roko-agent/` | 12 LLM provider kinds (AnthropicApi, ClaudeCli, CodexCli, OpenAiCompat, CursorAcp, CursorCli, PerplexityApi, GeminiApi, GeminiCli, CerebrasApi, Hermes, OpenClaw), pools, MCP, tool loop, safety |
| roko-agent-server | `crates/roko-agent-server/` | Per-agent HTTP sidecar: `/message` (real LLM dispatch), `/stream` WS, `/predictions`, `/research`, `/tasks` |
| roko-serve | `crates/roko-serve/` | HTTP control plane: REST routes + SSE + WebSocket on :6677 |
| roko-gate | `crates/roko-gate/` | Gates, the 7-rung pipeline, adaptive thresholds; its README says which gates run where |
| roko-compose | `crates/roko-compose/` | Prompt assembly: system prompt builder, role identities, `RoleSystemPromptSpec` |
| roko-conductor | `crates/roko-conductor/` | The four watchers a Graph run feeds (ghost-turn, iteration-loop, test-failure-budget, compile-fail-repeat), circuit breaker, diagnosis |
| roko-learn | `crates/roko-learn/` | Episodes, playbooks, bandits, model routing, experiments, efficiency |
| roko-cli | `crates/roko-cli/` | CLI, plan DAG/runner, merge queue, worktree manager, ratatui TUI |
| roko-fs | `crates/roko-fs/` | FileSubstrate (JSONL), GC, layout |
| roko-std | `crates/roko-std/` | Tool definitions (the local executable tools and the GitHub MCP tools; the chain tools with `--features chain`), the role tool profiles, the one shell-command policy |
| roko-execution | `crates/roko-execution/` | Diagnostic service and the authored-graph controller |
| roko-runtime | `crates/roko-runtime/` | ProcessSupervisor, event bus, cancellation, the run report |
| roko-primitives | `crates/roko-primitives/` | HDC vectors, tier routing |
| roko-neuro | `crates/roko-neuro/` | Durable knowledge store, distillation, tier progression |
| roko-mcp-code | `crates/roko-mcp-code/` | Code-intelligence MCP server |
| roko-mcp-github / stdio | `crates/roko-mcp-*/` | Additional MCP integrations |
| roko-index | `crates/roko-index/` | Parser + graph + HDC indexing |
| roko-lang-rust / typescript / go | `crates/roko-lang-*/` | Language support |
| roko-dreams | `crates/roko-dreams/` | Offline consolidation (hypnagogia, imagination, cycle) |
| roko-daimon | `crates/roko-daimon/` | Affect engine, somatic markers, dispatch modulation |
| roko-acp | `crates/roko-acp/` | ACP (Agent Client Protocol) server for Cursor/external agent integration |
| roko-plugin | `crates/roko-plugin/` | Plugin manifests, executable declarative tools, canonical tier/capability policy, semantic-version/dependency resolution |
| roko-graph | `crates/roko-graph/` | Graph engine, DAG cells, topology, cost state |
| roko-demo, mirage-rs, roko-chain-watcher | `crates/roko-demo/`, `apps/mirage-rs/`, `apps/roko-chain-watcher/` | The chain demo, its local EVM stand-in and watcher: their own workspace (`chain/Cargo.toml`), outside default builds (find-0a8cdb) |
| roko-chain | `crates/roko-chain/` | Parked (`--features chain`): chain client/runtime primitives plus tested local registry, marketplace, arena, and DeFi state machines. daeji owns node/BFT/precompiles in a separate repo. |

## Absolute paths

| What | Path |
|---|---|
| **Workspace root** | `/Users/will/dev/nunchi/roko/roko/` |
| **All crates** | `/Users/will/dev/nunchi/roko/roko/crates/` |
| **CLI source** | `/Users/will/dev/nunchi/roko/roko/crates/roko-cli/src/` |
| **Graph engine** | `/Users/will/dev/nunchi/roko/roko/crates/roko-graph/src/engine.rs` |
| **Graph plan execution (host side)** | `/Users/will/dev/nunchi/roko/roko/crates/roko-cli/src/graph_execution/` |
| **Agent dispatcher** | `/Users/will/dev/nunchi/roko/roko/crates/roko-agent/src/dispatcher/mod.rs` |
| **Safety layer** | `/Users/will/dev/nunchi/roko/roko/crates/roko-agent/src/safety/` |
| **System prompt builder** | `/Users/will/dev/nunchi/roko/roko/crates/roko-compose/src/system_prompt_builder.rs` |
| **Role identities and prompt specs** | `/Users/will/dev/nunchi/roko/roko/crates/roko-compose/src/role_identity.rs`, `role_prompts.rs` |
| **Work graph (status, open work)** | `/Users/will/dev/nunchi/roko/roko/work/` |
| **Frozen gap log** | `/Users/will/dev/nunchi/roko/roko/.roko/GAPS.md` |
| **Roko data dir** | `/Users/will/dev/nunchi/roko/roko/.roko/` |
| **Graph checkpoints** | `/Users/will/dev/nunchi/roko/roko/.roko/state/graph/` |
| **Plans** | `/Users/will/dev/nunchi/roko/roko/plans/` |
| **Research artifacts** | `/Users/will/dev/nunchi/roko/roko/.roko/research/` |
| **Signal log (kernel substrate; plan runs do not write it)** | `/Users/will/dev/nunchi/roko/roko/.roko/signals.jsonl` |
| **Plan run records** | `/Users/will/dev/nunchi/roko/roko/.roko/runs/<run>/` (`attempts.jsonl`, `manifest.json`), `/Users/will/dev/nunchi/roko/roko/.roko/events.jsonl` |
| **Episode log** | `/Users/will/dev/nunchi/roko/roko/.roko/episodes.jsonl` |

## Reference material (read-only, do not modify)

| What | Path | Notes |
|---|---|---|
| Mori (original orchestrator) | `/Users/will/dev/uniswap/bardo/apps/mori/` | 108K LOC, the reference for what roko replaces |
| Mori agent connection | `/Users/will/dev/uniswap/bardo/apps/mori/src/agent/connection.rs` | Lines 2444-2620 = reference agent spawn |
| Original 36 crates | `/Users/will/dev/uniswap/bardo/crates/` | 137K LOC |
| Mori plans | `/Users/will/dev/uniswap/bardo/.mori/plans/` | 171 plans with TOML tasks |
| PRD documents | `/Users/will/dev/nunchi/roko/bardo-backup/prd/` | 359 files, 26 sections |
| Roko progress docs | `/Users/will/dev/nunchi/roko/bardo-backup/tmp/roko-progress/` | 140+ files, parity checklist (stale paths) |
| Mori parity checklist | `/Users/will/dev/nunchi/roko/bardo-backup/tmp/roko-progress/MORI-PARITY-CHECKLIST.md` | 1,253 items, ~33% done |
| Mistakes learned | `/Users/will/dev/nunchi/roko/bardo-backup/tmp/roko-progress/MISTAKES-LEARNED.md` | 30+ catalogued mistakes |
| Component specs | `/Users/will/dev/nunchi/roko/bardo-backup/tmp/roko-progress/COMPONENTS/` | 140+ per-component specs |
| Mori agent docs | `/Users/will/dev/nunchi/roko/bardo-backup/tmp/mori-agents/` | Backend arch, tool system |
| Research docs | `/Users/will/dev/nunchi/roko/bardo-backup/tmp/mori-refactor/` | Layer theory, design patterns |
| Agent chain docs | `/Users/will/dev/nunchi/roko/bardo-backup/tmp/agent-chain/` | Phase 2+ chain architecture |

## Building

```bash
cd /Users/will/dev/nunchi/roko/roko
rustup show                   # installs the toolchain rust-toolchain.toml pins
cargo build --workspace
cargo test --workspace
cargo clippy --workspace --no-deps -- -D warnings
# The chain workspace (roko-demo, mirage-rs, roko-chain-watcher) builds apart:
cargo test --manifest-path chain/Cargo.toml --target-dir target --workspace --all-features
```

### Pre-commit checks (MANDATORY before any commit)

**Always run these before committing. CI will reject code that fails any of these.**

```bash
cargo +nightly fmt --all                              # Format (nightly, matches CI)
cargo clippy --workspace --no-deps -- -D warnings     # Lint (must pass clean)
cargo test --workspace                                # Tests (must pass)
```

Do NOT push without running all three. The CI uses the latest stable rustc which may have
stricter lints than your local toolchain.

## What to work on

Open work lives in the work graph, not in this file. Start with `work/NOW.md` (generated: the top
items of each goal in `work/goals.toml`); the full list, grouped by subsystem, is in `work/STATUS.md`. The old numbered priority list is
frozen in `work/history/claude-md-status-2026-09-28.md`.

To pick up a task, alone or in parallel with other agents, follow `work/README.md`, "For agents":
`python3 tools/work.py next` picks the top unclaimed item that doesn't touch files others are working on,
`claim` reserves it, and you work in your own worktree on branch `work/<id>`. The `/work-next`,
`/work-batch` and `/work-sweep` skills in `.claude/skills/` run that procedure.

Long-term priorities that still hold:

1. **Fresh self-hosting proof**: rerun the complete self-hosting workflow above, live and end to
   end. The blockers from the first dogfood run have regression fixes, but no live rerun has been
   recorded.
2. **Learning loops on the Graph path**: several feedback paths were attached to the deleted
   Runner-v2 event loop and have not been re-attached to Graph runs. Graph runs emit
   `FeedbackEvent::PlanCompleted` once per plan again, now for the daimon sink alone (q-6b7cca
   option 2). Each `.roko/learn` store has one owner now: Graph runs own the learned state and a
   capture writes only its episode and costs (find-e6f156, find-c4e0f8; the table is in
   roko-learn's README), so nothing outside a Graph run trains the router.
3. **roko tracks its own work**: a `roko work` CLI over `work/items/` (today `tools/work.py`, per
   `work/README.md`) plus plan-task `closes = [...]` links, so that roko itself maintains the work
   graph.
4. **Chain and economic runtime integration**: local witness, x402, marketplace, registry, arena
   and DeFi primitives exist. Production work still spans several adapter classes:
   daeji-backed contracts/consensus, network transport and indexing, durable services, caller
   authorization, market data, risk admission, and venue execution.
