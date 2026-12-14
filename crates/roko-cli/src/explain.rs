//! Progressive help system for `roko explain <topic>`.
//!
//! Each topic has three disclosure levels:
//! - Level 1: one-paragraph summary (always shown)
//! - Level 2: how it works in roko (shown with `--depth 2`)
//! - Level 3: internals and advanced details (shown with `--depth 3`)

use std::io::Write;
use std::process;
use std::sync::atomic::{AtomicBool, Ordering};

/// A single topic entry with three-level progressive disclosure.
#[derive(Debug, Clone)]
pub struct TopicEntry {
    /// Machine name used on the command line.
    pub name: &'static str,
    /// Human-readable title.
    pub title: &'static str,
    /// Level 1: brief summary (2-3 sentences).
    pub summary: &'static str,
    /// Level 2: how it works in roko.
    pub detail: &'static str,
    /// Level 3: internals and configuration.
    pub internals: &'static str,
}

/// All registered topics.
pub static TOPICS: &[TopicEntry] = &[
    TopicEntry {
        name: "gates",
        title: "Verify Pipeline",
        summary: "Gates validate agent output before it is accepted. Each gate is a \
                  pass/fail check (compile, test, clippy, diff-review) that ensures \
                  code quality. Tasks must pass all configured gates to advance.",
        detail: "Roko runs a 7-rung gate pipeline after every agent turn. The rungs \
                 are: syntax, compile, test, clippy, diff, review, and integration. \
                 Each rung has an adaptive threshold that tunes itself based on \
                 historical pass rates (EMA). Verify results are recorded in \
                 `.roko/episodes.jsonl` and feed back into the learning subsystem. \
                 Configure gates in `roko.toml` under `[[gates]]`.",
        internals: "Verify implementations live in `crates/roko-gate/src/`. The \
                    `GatePipeline` struct runs gates sequentially or in parallel. \
                    Adaptive thresholds persist at `.roko/learn/gate-thresholds.json` \
                    and use exponential moving averages (alpha=0.1 by default). The \
                    `HotellingDetector` uses Hotelling's T-squared statistic for \
                    multivariate anomaly detection. Verify verdicts emit \
                    `DashboardEvent::GateVerdict` for real-time TUI updates.",
    },
    TopicEntry {
        name: "routing",
        title: "Cascade Route (Model Routing)",
        summary: "The cascade router selects which LLM model handles each task. It \
                  starts with the cheapest model and escalates to more capable (and \
                  expensive) models only when gates fail.",
        detail: "The `CascadeRouter` maintains a bandit-style policy that maps task \
                 complexity tiers to model choices. When a task fails a gate at a \
                 given model tier, the router escalates to the next tier. Over time, \
                 it learns which models are cost-effective for which task types. State \
                 persists at `.roko/learn/cascade-router.json`. Configure models in \
                 `roko.toml` under `[routing]`.",
        internals: "Implementation is in `crates/roko-learn/src/cascade_router.rs`. \
                    The router uses Thompson sampling over per-tier success rates. \
                    Tier assignment is computed by `roko-primitives` HDC vectors. \
                    The router emits efficiency events to \
                    `.roko/learn/efficiency.jsonl` for offline analysis.",
    },
    TopicEntry {
        name: "cognitive",
        title: "Cognitive Architecture",
        summary: "Roko's cognitive architecture is built around one noun (Signal) and \
                  8 kernel traits: Store, ColdStore, Score, Verify, Compose, React, \
                  Bus and Connect, each implemented by a subsystem. A plan runs as a \
                  Graph of cells that call those subsystems directly.",
        detail: "The kernel traits are the contracts subsystems implement. \
                 `Store`/`ColdStore` handle hot and archival storage, `Score` evaluates \
                 quality, `Verify` validates correctness (the gates), `Compose` \
                 assembles prompts, `React` governs agent behavior (the conductor's \
                 watchers), `Bus` delivers events, and `Connect` manages external \
                 connections. Model routing is the `CascadeRouter` in `roko-learn`. \
                 The `SystemPromptBuilder` in `roko-compose` assembles 9-layer prompts \
                 from a role identity, domain context, and runtime state.",
        internals: "Trait definitions live in `crates/roko-core/src/traits.rs`. Plans \
                    run on the Graph engine (`crates/roko-graph/`) from \
                    `crates/roko-cli/src/graph_execution/`. Prompt assembly uses `RoleSystemPromptSpec` from \
                    `roko-compose`, built in `roko-cli/src/dispatch/prompt_builder.rs`. The role \
                    identities are in `crates/roko-compose/src/role_identity.rs`.",
    },
    TopicEntry {
        name: "neuro",
        title: "Durable Knowledge Store (Neuro)",
        summary: "The neuro subsystem is roko's long-term memory. It stores distilled \
                  knowledge, learned patterns, and factual summaries that persist \
                  across sessions and inform future agent decisions.",
        detail: "Knowledge entries are stored as signals in `roko-neuro`. The \
                 distillation pipeline extracts key insights from completed episodes \
                 and stores them with embeddings for retrieval. Tier progression \
                 (novice -> competent -> proficient -> expert) tracks mastery of \
                 topics. Use `roko knowledge query <query>` to query the knowledge base.",
        internals: "Implementation lives in `crates/roko-neuro/`. Signals persist as \
                    JSONL in `.roko/neuro/`. The knowledge graph uses HDC vectors \
                    from `roko-primitives` for similarity search. Distillation runs \
                    during dream cycles (see `dreams` topic). Tier progression is \
                    tracked per-domain in `.roko/neuro/tiers.json`.",
    },
    TopicEntry {
        name: "daimon",
        title: "Daimon (Behavioral Primitives)",
        summary: "Daimons are behavioral building blocks that give agents personality \
                  and adaptive behavior. They encode preferences, habits, and \
                  response patterns that emerge from experience.",
        detail: "Each daimon tracks an affect dimension (curiosity, caution, \
                 confidence, etc.) as a value that shifts based on agent outcomes. \
                 High curiosity leads to more exploration; high caution triggers \
                 extra validation. Daimons influence prompt composition, model \
                 selection, and gate thresholds through the React trait.",
        internals: "Implementation is in `crates/roko-daimon/`. Affect values are \
                    f64 in [-1, 1] with drift and decay. The `AffectMap` struct \
                    holds all dimensions. Daimon state persists at `.roko/daimon/`. \
                    The conductor watches affect changes to trigger behavioral \
                    adjustments.",
    },
    TopicEntry {
        name: "dreams",
        title: "Dream Cycles (Offline Consolidation)",
        summary: "Dreams are offline consolidation cycles that process completed \
                  episodes to extract patterns, distill knowledge, and tune \
                  parameters. They run when the system is idle, like sleep for AI.",
        detail: "A dream cycle has three phases: hypnagogia (light review of recent \
                 episodes), imagination (creative recombination of patterns), and \
                 deep sleep (parameter consolidation). Use `roko knowledge dream run` to \
                 trigger a cycle manually, or configure automatic scheduling in \
                 `roko.toml` under `[dreams]`.",
        internals: "Implementation lives in `crates/roko-dreams/`. The \
                    `DreamRunner` orchestrates the three phases. Hypnagogia reads \
                    `.roko/episodes.jsonl` and produces oneirography (dream logs). \
                    Imagination uses the knowledge store for creative connections. \
                    Deep sleep updates cascade router weights and gate thresholds. \
                    Dream artifacts persist at `.roko/dreams/`.",
    },
    TopicEntry {
        name: "signal",
        title: "Signals (Signal Storage)",
        summary: "Signals are the fundamental unit of data in roko. Every piece of \
                  information (prompts, outputs, gate results, episodes) is stored \
                  as a content-addressed signal with a blake3 hash and DAG lineage.",
        detail: "Signals form a directed acyclic graph (DAG) where each signal \
                 references its parent(s). This creates an immutable audit trail of \
                 every decision and action. Use `roko replay <hash>` to walk the \
                 lineage DAG from any signal. Signals persist in `.roko/signals.jsonl` \
                 via the `FileSubstrate` in `roko-fs`.",
        internals: "The `Signal` type in `crates/roko-core/src/engram.rs` is the base \
                    signal structure. `FileSubstrate` in `crates/roko-fs/` handles \
                    JSONL persistence with append-only semantics. GC runs periodically \
                    to compact old entries. The DAG walker in `crates/roko-cli/` \
                    reconstructs lineage chains for `roko replay`.",
    },
    TopicEntry {
        name: "cfactor",
        title: "C-Factor (Collective Intelligence)",
        summary: "The C-Factor measures how well agents collaborate. It aggregates \
                  coordination metrics (shared context usage, handoff quality, \
                  conflict rate) into a single 0-1 score that reflects collective \
                  intelligence.",
        detail: "C-Factor is computed from: (1) gate pass rate correlation between \
                 agents, (2) knowledge reuse rate from the neuro store, (3) conflict \
                 resolution speed in multi-agent plans, and (4) communication \
                 efficiency. Use `roko status --cfactor` to compute and display the \
                 latest score. History is tracked for trend analysis in the dashboard.",
        internals: "C-Factor computation lives in `crates/roko-core/`. The metric \
                    aggregates sub-scores using weighted geometric mean. Weights are \
                    adaptive based on plan complexity. History persists at \
                    `.roko/cfactor.jsonl`. The TUI dashboard renders C-Factor as a \
                    trend chart on the Health page.",
    },
    TopicEntry {
        name: "plans",
        title: "Plan Execution",
        summary: "Plans are directed acyclic graphs of tasks that roko executes to \
                  accomplish complex goals. Each task has dependencies, an agent role, \
                  and must pass gates to complete.",
        detail: "Plans are written from a prompt by `roko run --plan \"<prompt>\"` or \
                 `roko plan generate \"<prompt>\"`, or by hand. The Graph \
                 engine converts plans into DAGs of cells and executes tasks in parallel \
                 where dependencies allow. Each task is dispatched to an agent with a \
                 role (implementer, reviewer, architect), runs through gates, and \
                 persists results. Use `roko run plans/<slug>` to execute, `--resume-plan` \
                 to continue from a checkpoint.",
        internals: "Plan execution uses the Graph engine in `crates/roko-graph/` with \
                    host services in `crates/roko-cli/src/graph_execution/`. DAG \
                    scheduling is owned by the graph cell topology. Checkpoints persist \
                    at `.roko/state/graph/` for resumability. The merge queue handles \
                    concurrent task outputs. Process supervision via `roko-runtime` \
                    tracks agent lifecycles. The Graph engine is the sole executor; \
                    the legacy Runner-v2 event loop has been removed.",
    },
    TopicEntry {
        name: "env",
        title: "Environment Variables",
        summary: "Roko reads ~105 environment variables across the workspace. The most \
                  important are the CLI overrides (ROKO_MODEL, ROKO_EFFORT, ROKO_ROLE, \
                  ROKO_QUIET, ROKO_LOG_FORMAT), provider API keys (ANTHROPIC_API_KEY, \
                  OPENAI_API_KEY, GEMINI_API_KEY, PERPLEXITY_API_KEY), and the config \
                  override ROKO_CONFIG. Run `roko config env list` for the full registry.",
        detail: "Environment variables are organized into categories: \
                 (1) CLI overrides: ROKO_MODEL, ROKO_EFFORT, ROKO_ROLE, ROKO_QUIET, \
                 ROKO_LOG_FORMAT override CLI flags and config values. \
                 (2) Logging: ROKO_LOG (or RUST_LOG), ROKO_TIMING, ROKO_LOG_RAW, \
                 ROKO_VERBOSE, ROKO_DEBUG control verbosity and diagnostics. \
                 (3) TUI/accessibility: ROKO_REDUCED_MOTION, ROKO_HIGH_CONTRAST, \
                 ROKO_VIEWPORT_HEIGHT, ROKO_NO_MOUSE, NO_COLOR, CLICOLOR. \
                 (4) Config schema: ROKO_PROVIDER, ROKO_BACKEND, ROKO_BUDGET_USD, \
                 ROKO_MAX_AGENTS, ROKO_PARALLEL, ROKO_SKIP_TESTS, ROKO_CLIPPY. \
                 (5) Server: ROKO_SERVE_URL, ROKO_SERVER_AUTH_TOKEN, PORT. \
                 (6) Provider keys: ANTHROPIC_API_KEY, OPENAI_API_KEY, GEMINI_API_KEY, \
                 PERPLEXITY_API_KEY, CEREBRAS_API_KEY, and 8 more via the provider \
                 catalog. (7) Hierarchical config: ROKO__SECTION__FIELD sets any config \
                 field (lowercased, __ becomes .). Use `roko config env list --json` for \
                 machine-readable output.",
        internals: "The authoritative registry lives in \
                    `crates/roko-core/src/config/env_registry.rs`. Each variable has an \
                    `EnvVarSpec` with name, owner, purpose, value type, default, \
                    precedence, scope, sensitivity (Public/Secret), and stability \
                    (Stable/Unstable/Deprecated/TestOnly/BuildTime/DemoOnly/System). \
                    Secret-sensitivity vars are redacted in output. CLI overrides are \
                    applied in `apply_env_overrides()` in main.rs. The generic ROKO__* \
                    mechanism is in `config/loader.rs`. Provider keys are resolved \
                    dynamically via the `api_key_env` field in provider config. \
                    Build-time variables (ROKO_GIT_HASH, ROKO_RUSTC_VERSION, ROKO_TARGET) \
                    are set in `roko-cli/build.rs`.",
    },
    TopicEntry {
        name: "agents",
        title: "Agent System",
        summary: "Roko supports 12 LLM provider kinds (AnthropicApi, ClaudeCli, CodexCli, \
                  OpenAiCompat, CursorAcp, CursorCli, PerplexityApi, GeminiApi, \
                  GeminiCli, CerebrasApi, Hermes, OpenClaw) and manages agent \
                  lifecycles including spawning, health monitoring, and shutdown.",
        detail: "Agents are dispatched via the `AgentDispatcher` in `roko-agent`, which \
                 selects the appropriate backend based on configuration. Each agent runs \
                 in a supervised process with MCP tool access. The tool loop validates \
                 every tool call through the safety layer (role auth, pre/post checks). \
                 Agent output streams to the TUI in real time via WebSocket.",
        internals: "Agent dispatch is in `crates/roko-agent/src/dispatcher/mod.rs`. The \
                    tool loop is in `crates/roko-agent/src/tool_loop/`. Safety checks \
                    are integrated into `ToolDispatcher`. MCP config is passed through \
                    from `roko.toml` `[agent]` section. The per-agent HTTP sidecar in \
                    `crates/roko-agent-server/` provides `/message`, `/stream` (WS), \
                    and `/predictions` endpoints.",
    },
    TopicEntry {
        name: "cell",
        title: "Cell (Graph Computational Primitive)",
        summary: "A Cell is the fundamental computational unit in roko's graph engine. \
                  Each Cell encapsulates a single step in a plan or workflow, declaring \
                  its inputs, outputs, and execution logic. Cells are composed into DAGs \
                  that the Graph engine schedules and executes.",
        detail: "Roko ships several built-in Cell kinds: TaskCell dispatches an agent \
                 to implement a task, VerifyCell runs a gate pipeline, PlanComposeCell \
                 assembles prompts for a new plan, and StubCell acts as a no-op \
                 placeholder for wiring. Each Cell receives a typed context (inputs, \
                 workspace, config) and produces typed outputs that flow to downstream \
                 Cells. Cells are defined in TOML plan files under `[[tasks]]` and \
                 compiled into a `GraphTopology` at runtime.",
        internals: "Cell trait definitions and built-in implementations live in \
                    `crates/roko-graph/src/cells/`. `TaskCell`, `PlanGateCell`, \
                    `PlanComposeCell`, `TaskContextCell`, and stub variants are the \
                    canonical set. The `GraphTopology` struct owns the compiled DAG. \
                    The Graph engine (`crates/roko-graph/src/engine.rs`) drives cell \
                    execution; `run_graph_plan` in `crates/roko-cli/src/graph_execution/` \
                    runs plans on it. Cell outputs are typed \
                    `CellOutput` variants that gate downstream scheduling.",
    },
    TopicEntry {
        name: "store",
        title: "Store (Persistent Signal Storage)",
        summary: "The Store trait is roko's interface for persisting and retrieving \
                  Signals. Hot storage keeps recent signals accessible for fast lookup; \
                  ColdStore archives older signals to disk for long-term retention and \
                  audit. All writes are append-only and content-addressed.",
        detail: "The `FileSubstrate` in `roko-fs` is the primary Store implementation. \
                 It writes signals to `.roko/signals.jsonl` as append-only JSONL. \
                 Reads scan or index the file for hash-addressed lookups. The `GC` \
                 module compacts old generations while preserving the audit trail. \
                 ColdStore archival is triggered by the server on a configurable timer \
                 to move aged signals out of the hot file.",
        internals: "The `Store` and `ColdStore` trait definitions are in \
                    `crates/roko-core/src/traits.rs`. `FileSubstrate` is in \
                    `crates/roko-fs/src/file_substrate.rs`. Log rotation and GC live \
                    in `crates/roko-fs/src/log_rotation.rs` and `gc.rs`. The \
                    archival timer is wired in `crates/roko-serve/src/lib.rs`. \
                    Signal hashes use blake3; the DAG lineage is reconstructed by \
                    walking `parent_hash` fields in stored entries.",
    },
    TopicEntry {
        name: "bus",
        title: "Bus (Event Bus)",
        summary: "The Bus trait is roko's inter-component event delivery system. It \
                  broadcasts typed events (gate verdicts, agent turns, plan progress) \
                  to all registered subscribers. The TUI dashboard, SSE endpoints, and \
                  learning subsystem all consume bus events.",
        detail: "The runtime event bus uses Tokio broadcast channels internally. \
                 Publishers emit `DashboardEvent` variants (GateVerdict, AgentTurn, \
                 PlanProgress, CostUpdate, etc.) without knowing who is listening. \
                 Subscribers register at startup and drain events in their own tasks. \
                 The SSE subscription relay in `roko-serve` bridges bus events to \
                 HTTP clients. MCP tools publish tool-call results through the bus \
                 for audit logging.",
        internals: "The `Bus` trait is in `crates/roko-core/src/traits.rs`. The \
                    runtime implementation is in `crates/roko-runtime/src/`. \
                    `DashboardEvent` variants are defined in `crates/roko-core/`. \
                    The SSE bridge lives in `crates/roko-serve/src/subscription_relay.rs`. \
                    The TUI bridges bus events via `TuiBridge` in \
                    `crates/roko-cli/src/tui/`. Backpressure is handled by dropping \
                    lagged receivers rather than blocking publishers.",
    },
    TopicEntry {
        name: "compose",
        title: "Compose (Prompt Assembly Pipeline)",
        summary: "The Compose subsystem assembles the multi-layer system prompts that \
                  govern agent behavior. It combines a role identity, domain context, \
                  runtime state (daimon affect, neuro knowledge, playbook rules), and \
                  task specifics into a coherent instruction set for each LLM call.",
        detail: "The `SystemPromptBuilder` in `roko-compose` assembles 9-layer prompts \
                 from a `RoleSystemPromptSpec`. The layers are: identity, role \
                 (implementer/reviewer/architect/researcher etc.), domain context, \
                 workspace state, neuro knowledge snippets, daimon affect modulation, \
                 playbook rules (top when/then matches), task description, and \
                 tool/safety policy. Each layer is optional and can be overridden. \
                 Use `roko show prompt` to inspect the assembled prompt for the \
                 current workspace.",
        internals: "Implementation is in `crates/roko-compose/src/system_prompt_builder.rs` \
                    and `crates/roko-compose/src/role_prompts.rs` (`RoleSystemPromptSpec`); \
                    the 12 role identities are in `crates/roko-compose/src/role_identity.rs`. \
                    A plan task's prompt is assembled by \
                    `PromptAssembler::assemble` in `crates/roko-cli/src/dispatch/prompt_builder.rs`, \
                    which reads knowledge from the roko-neuro store, orders context \
                    sources with `MultiPatchForager`, and lets `PromptComposer` drop \
                    the lowest-priority sections that exceed the token budget.",
    },
    TopicEntry {
        name: "trigger",
        title: "Trigger (Declarative Trigger Runtime)",
        summary: "Triggers let you fire roko actions automatically in response to \
                  external events — cron schedules, file changes, webhooks, chain \
                  events, and more. A trigger binding maps a source event to a \
                  Graph execution with a typed payload.",
        detail: "Roko supports seven trigger sources: cron (IANA/DST-aware), \
                 file-watch, webhook, chain events (ABI/finality/reorg), \
                 signal patterns, feed thresholds, and manual `roko trigger fire`. \
                 Each trigger binding declares its source, a filter predicate, \
                 and the graph or plan to execute. Trigger history is durable and \
                 queryable via `roko trigger list`. Capability enforcement ensures \
                 triggers only execute graphs within their declared Space.",
        internals: "The trigger runtime is in `crates/roko-core/src/trigger/` and \
                    wired into `crates/roko-serve/` for live execution. The `Trigger` \
                    trait is in `crates/roko-core/src/traits.rs`. Bindings persist \
                    in `.roko/triggers/`. The cron source uses the `cron` crate with \
                    IANA timezone data. Chain event handling integrates with the \
                    `roko-chain` watcher adapter. CA-verified mTLS is required for \
                    webhook sources.",
    },
    TopicEntry {
        name: "connect",
        title: "Connect (Relay and Connectivity)",
        summary: "The Connect subsystem manages agent-to-agent and agent-to-external \
                  relay messaging. It provides bounded canonical-envelope delivery, \
                  atomic cursor restore, and ACK-after-durable subscription semantics \
                  for reliable inter-agent communication.",
        detail: "The `Connect` trait defines a five-method async contract: send, \
                 receive, subscribe, unsubscribe, and ack. The primary runtime \
                 adapter is an HTTP JSON relay. `roko-serve` provides bounded \
                 canonical-envelope delivery with atomic cursor restore and \
                 fail-closed reconciliation. Agents subscribe to named rooms; \
                 messages are durable until ACKed. The relay client and supervisor \
                 are in `crates/roko-agent/src/`.",
        internals: "The `Connect` trait is in `crates/roko-core/src/traits.rs`. \
                    The supervised HTTP JSON adapter is in \
                    `crates/roko-agent/src/hermes/`. Room subscription and ACK \
                    logic live in `crates/roko-serve/src/routes/`. Additional \
                    transports (WebSocket, MCP, A2A, x402 finality execution) and \
                    startup discovery remain product work. See `.roko/GAPS.md` for \
                    current connectivity boundaries.",
    },
];

// `roko explain` is still dispatched through a caller that returns success.
// We mark the follow-up topic-list render so the CLI can exit nonzero for
// unknown topics without changing the existing command wiring.
static UNKNOWN_TOPIC_EXIT_PENDING: AtomicBool = AtomicBool::new(false);

fn request_unknown_topic_exit_if_cli_explain() {
    if current_invocation_is_cli_explain() {
        UNKNOWN_TOPIC_EXIT_PENDING.store(true, Ordering::Relaxed);
    }
}

fn take_unknown_topic_exit_pending() -> bool {
    UNKNOWN_TOPIC_EXIT_PENDING.swap(false, Ordering::Relaxed)
}

fn current_invocation_is_cli_explain() -> bool {
    let mut args = std::env::args_os();
    let exe_name = args
        .next()
        .and_then(|path| {
            std::path::Path::new(&path)
                .file_name()
                .and_then(|name| name.to_str())
                .map(|name| name.to_string())
        })
        .unwrap_or_default();
    if !matches!(exe_name.as_str(), "roko" | "roko.exe") {
        return false;
    }
    let args: Vec<String> = args.map(|arg| arg.to_string_lossy().into_owned()).collect();
    invocation_looks_like_cli_explain(&exe_name, args.iter().map(|s| s.as_str()))
}

fn invocation_looks_like_cli_explain<I, S>(exe_name: &str, args: I) -> bool
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    if !matches!(exe_name, "roko" | "roko.exe") {
        return false;
    }

    let mut expect_value_for_global_flag = false;
    for raw_arg in args {
        let arg = raw_arg.as_ref();

        if expect_value_for_global_flag {
            expect_value_for_global_flag = false;
            continue;
        }

        if arg == "--" {
            break;
        }

        if arg == "explain" {
            return true;
        }

        if arg.starts_with("--") {
            if let Some((flag, _value)) = arg.split_once('=') {
                if global_flag_takes_value(flag) || global_flag_is_bool(flag) {
                    continue;
                }
            } else if global_flag_takes_value(arg) {
                expect_value_for_global_flag = true;
                continue;
            } else if global_flag_is_bool(arg) {
                continue;
            }
            continue;
        }

        if arg.starts_with('-') {
            continue;
        }

        return false;
    }

    false
}

// Keep these lists in sync with the top-level `roko` flags in `main.rs`.
fn global_flag_takes_value(flag: &str) -> bool {
    matches!(
        flag,
        "--config"
            | "--role"
            | "--model"
            | "--repo"
            | "--resume"
            | "--effort"
            | "--log-format"
            | "--color"
    )
}

fn global_flag_is_bool(flag: &str) -> bool {
    matches!(
        flag,
        "--json" | "--quiet" | "--headless" | "--timing" | "--no-serve" | "--help" | "--version"
    )
}

/// Resolve user-facing aliases to canonical topic names.
///
/// Maps common aliases so that, for example, `roko explain engram` finds
/// the topic stored under the canonical name `"signal"`.
#[must_use]
pub fn resolve_topic_alias(name: &str) -> &str {
    match name {
        "signals" | "engram" | "engrams" => "signal",
        "environment-variables" | "env-vars" | "envvars" | "environment" => "env",
        "cells" => "cell",
        "storage" | "substrate" | "coldstore" => "store",
        "eventbus" | "event-bus" | "events" => "bus",
        "composition" | "prompt" | "prompts" | "system-prompt" => "compose",
        "triggers" => "trigger",
        "relay" | "connectivity" | "connection" => "connect",
        other => other,
    }
}

/// Look up a topic by name (case-insensitive).
///
/// Aliases are resolved before searching; see [`resolve_topic_alias`].
#[must_use]
pub fn find_topic(name: &str) -> Option<&'static TopicEntry> {
    let lower = name.to_ascii_lowercase();
    let lower = resolve_topic_alias(&lower);
    let topic = TOPICS.iter().find(|t| t.name == lower);
    if topic.is_none() {
        request_unknown_topic_exit_if_cli_explain();
    }
    topic
}

/// List all available topic names.
#[must_use]
pub fn topic_names() -> Vec<&'static str> {
    let names: Vec<_> = TOPICS.iter().map(|t| t.name).collect();
    if take_unknown_topic_exit_pending() {
        let mut stderr = std::io::stderr().lock();
        let _ = writeln!(stderr, "available topics: {}", names.join(", "));
        let _ = writeln!(
            stderr,
            "run `roko explain topics` to see all topics with descriptions"
        );
        let _ = stderr.flush();
        process::exit(1);
    }
    names
}

/// Render a topic at the given depth level (1, 2, or 3).
pub fn render_topic(topic: &TopicEntry, depth: u8) -> String {
    let mut out = String::new();
    out.push_str(&format!("== {} ==\n\n", topic.title));
    out.push_str(topic.summary);
    out.push('\n');

    if depth >= 2 {
        out.push_str("\n--- How it works ---\n\n");
        out.push_str(topic.detail);
        out.push('\n');
    }

    if depth >= 3 {
        out.push_str("\n--- Internals ---\n\n");
        out.push_str(topic.internals);
        out.push('\n');
    }

    if depth < 3 {
        out.push_str(&format!("\n(use --depth {} for more detail)\n", depth + 1));
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find_known_topic() {
        let t = find_topic("gates").unwrap();
        assert_eq!(t.name, "gates");
        assert!(!t.summary.is_empty());
    }

    #[test]
    fn find_topic_case_insensitive() {
        assert!(find_topic("Gates").is_some());
        assert!(find_topic("ROUTING").is_some());
    }

    #[test]
    fn find_unknown_topic_returns_none() {
        assert!(find_topic("nonexistent").is_none());
    }

    #[test]
    fn cli_explain_detection_handles_global_flags_with_values() {
        assert!(invocation_looks_like_cli_explain(
            "roko",
            [
                "--config",
                "/tmp/roko.toml",
                "--model",
                "gpt-4o",
                "explain",
                "gates"
            ]
        ));
        assert!(invocation_looks_like_cli_explain(
            "roko",
            ["--model=gpt-4o", "--quiet", "explain", "gates"]
        ));
        assert!(!invocation_looks_like_cli_explain(
            "roko",
            ["--model", "explain", "repl"]
        ));
        assert!(!invocation_looks_like_cli_explain(
            "roko_cli-123",
            ["explain", "gates"]
        ));
    }

    #[test]
    fn all_topics_have_content() {
        for t in TOPICS {
            assert!(!t.name.is_empty(), "topic name empty");
            assert!(!t.title.is_empty(), "topic {} title empty", t.name);
            assert!(!t.summary.is_empty(), "topic {} summary empty", t.name);
            assert!(!t.detail.is_empty(), "topic {} detail empty", t.name);
            assert!(!t.internals.is_empty(), "topic {} internals empty", t.name);
        }
    }

    #[test]
    fn at_least_8_topics() {
        assert!(
            TOPICS.len() >= 14,
            "expected at least 14 topics, got {}",
            TOPICS.len()
        );
    }

    #[test]
    fn required_topics_present() {
        let required = [
            "gates",
            "routing",
            "cognitive",
            "neuro",
            "daimon",
            "dreams",
            "signal",
            "cfactor",
        ];
        for name in &required {
            assert!(find_topic(name).is_some(), "missing required topic: {name}");
        }
    }

    #[test]
    fn render_depth_1_shows_summary_only() {
        let t = find_topic("gates").unwrap();
        let out = render_topic(t, 1);
        assert!(out.contains("Verify Pipeline"));
        assert!(out.contains(t.summary));
        assert!(!out.contains("How it works"));
        assert!(!out.contains("Internals"));
        assert!(out.contains("--depth 2"));
    }

    #[test]
    fn render_depth_2_shows_detail() {
        let t = find_topic("gates").unwrap();
        let out = render_topic(t, 2);
        assert!(out.contains("How it works"));
        assert!(!out.contains("Internals"));
        assert!(out.contains("--depth 3"));
    }

    #[test]
    fn render_depth_3_shows_all() {
        let t = find_topic("gates").unwrap();
        let out = render_topic(t, 3);
        assert!(out.contains("How it works"));
        assert!(out.contains("Internals"));
        assert!(!out.contains("--depth 4"));
    }

    #[test]
    fn topic_names_returns_all() {
        let names = topic_names();
        assert!(names.len() >= 14);
        assert!(names.contains(&"gates"));
        assert!(names.contains(&"cfactor"));
        assert!(names.contains(&"cell"));
        assert!(names.contains(&"store"));
        assert!(names.contains(&"bus"));
        assert!(names.contains(&"compose"));
        assert!(names.contains(&"trigger"));
        assert!(names.contains(&"connect"));
    }
}
