# 27 -- Agent Client Protocol (ACP)

> ACP is Roko's JSON-RPC 2.0 stdio protocol for editor integration. It turns
> any ACP-compatible editor (Cursor, Zed, JetBrains, Neovim, VS Code) into a
> Roko front-end: the editor owns the UI, Roko owns the cognition. Every
> interaction is mediated by mutation consent, budget enforcement, safety
> pre/post-dispatch checks, and truthful capability advertisement.

> **Implementation status (2026-09):** E17 8/8 WIRED. Fail-closed mutation
> consent, Anthropic session-MCP parity, consent-derived tool ceilings, model-aware image advertisement/enforcement,
> audio rejection, persisted/enforced USD budgets, shared health/rate-aware
> provider selection, configured sandboxing, opaque-phase worktree inspection,
> and a conformance capstone are live. 215 ACP tests pass (180 inline + 35
> integration). **Known P0: ACP stability** -- 7 crash-path panics and 12 race
> conditions were addressed by commit `815d96c90` (channel capacity 64->256,
> TOCTOU race -> atomic compare_exchange, blocking experiment IO ->
> spawn_blocking, reviewer no longer silently approves). Broader P1 hardening
> (spec upgrade v0.12->v0.13, bridge_events refactor) remains open backlog.

### Implementation sources

| Surface | Authority | Shipped boundary |
|---------|-----------|-----------------|
| ACP server entry point | `crates/roko-acp/src/handler.rs` | `run_acp_server`, JSON-RPC dispatch loop, config hot-reload |
| Session management | `crates/roko-acp/src/session.rs` | `SessionManager`, `AcpSession`, GC, persistence, budget tracking |
| Transport layer | `crates/roko-acp/src/transport.rs` | `StdioTransport<R, W>`, request/response correlation, pending request registry |
| Protocol types | `crates/roko-acp/src/types.rs` | JSON-RPC messages, ACP spec v0.12.2 types, error codes, capabilities |
| Bridge events | `crates/roko-acp/src/bridge_events/` | Cognitive event streaming, dispatch, cost, model routing, permissions, provenance, slash commands |
| Pipeline runner | `crates/roko-acp/src/runner.rs` | Workflow state machine execution, safety-layer-per-dispatch, worktree change detection |
| Pipeline state machine | `crates/roko-acp/src/pipeline.rs` | Pure `PipelinePhase`/`PipelineEvent`/`PipelineAction` state machine (side-effect-free) |
| Builtin tools | `crates/roko-acp/src/builtin_tools.rs`, `src/bridge_events/tools.rs` | roko-std's eight file, search, shell and fetch tools, run by roko-std's handlers, and ACP's `retrieve`; editor approval and tool-call notifications |
| Workflow run state | `crates/roko-acp/src/workflow.rs` | `WorkflowRun` with cost, tokens, timing, template |
| Server config | `crates/roko-acp/src/config.rs` | `AcpConfig`, config source prefixes, multi-layer config loading |
| Config watcher | `crates/roko-acp/src/config_watch.rs` | `ConfigWatcher`, hot-reload on roko.toml changes |
| Knowledge injection | `crates/roko-acp/src/knowledge.rs` | Dispatch knowledge query, context prepend |
| ACP adapter (roko-agent) | `crates/roko-acp/src/acp_adapter.rs` | Agent adapter for ACP dispatch |

---

## 1. Protocol Overview

ACP communicates over **stdio** using newline-delimited JSON-RPC 2.0 messages. The
editor is the JSON-RPC client; Roko is the server. There is no HTTP, no WebSocket,
no shared memory -- just stdin/stdout. This design eliminates port conflicts, firewall
issues, and cross-process state, at the cost of requiring the editor to manage the
server process lifecycle.

```
Editor                                  Roko ACP Server
  |                                           |
  |--- initialize --------------------------->|
  |<-- InitializeResult (capabilities) -------|
  |                                           |
  |--- session/new --------------------------->|
  |<-- SessionNewResult (session_id) ----------|
  |                                           |
  |--- session/prompt (user message) --------->|
  |<~~ session/update (streaming tokens) ~~~~~~|
  |<~~ session/update (tool calls) ~~~~~~~~~~~~|
  |<~~ session/request_permission ------------->|  (mutation consent)
  |--- permission response ------------------->|
  |<~~ session/update (more tokens) ~~~~~~~~~~~|
  |<-- SessionPromptResult (stop_reason) ------|
  |                                           |
  |--- session/close ------------------------->|
```

**Wire format:** each message is a single JSON object terminated by `\n`. The server
reads from stdin via `BufReader`, writes to stdout. All stderr output goes to file
logging (`.roko/acp.log`).

**Source:** `crates/roko-acp/src/transport.rs` -- `StdioTransport<R, W>`

### 1.1 Protocol Versioning

```rust
// crates/roko-acp/src/types.rs

pub const ACP_PROTOCOL_VERSION: u32 = 1;
pub const ACP_SPEC_VERSION: &str = "0.12.2";
```

The `initialize` handshake negotiates the protocol version and exchanges
capabilities. The server reports its agent info, active config sources, and any
startup warnings (missing providers, parse errors, credential problems).

### 1.2 Error Codes

| Code | Constant | Meaning |
|------|----------|---------|
| -32700 | `PARSE_ERROR` | Malformed JSON-RPC message |
| -32600 | `INVALID_REQUEST` | Invalid JSON-RPC structure |
| -32601 | `METHOD_NOT_FOUND` | Unknown method |
| -32602 | `INVALID_PARAMS` | Parameter validation failed |
| -32603 | `INTERNAL_ERROR` | Server-side failure |
| -32000 | `SESSION_NOT_FOUND` | Session ID does not exist |
| -32001 | `SESSION_BUSY` | Session already has an active prompt |
| -32002 | `SESSION_BUDGET_EXCEEDED` | Session USD budget exhausted |

---

## 2. Session Management

An ACP session is a server-side conversation state identified by a UUID. Sessions
are created, used, persisted, loaded, and garbage-collected.

### 2.1 Session Lifecycle

```mermaid
stateDiagram-v2
    [*] --> Initializing : initialize (JSON-RPC)
    Initializing --> Ready : InitializeResult (capabilities)

    Ready --> Active : session/new
    Active --> Active : session/prompt (tool loop)
    Active --> Active : session/config/update
    Active --> Persisted : persist to .roko/sessions/
    Persisted --> Active : session/load / session/resume
    Active --> Closed : session/close
    Active --> Cancelled : session/cancel
    Active --> BudgetExceeded : cost >= ceiling

    Closed --> [*]
    Cancelled --> [*]
    BudgetExceeded --> [*] : SESSION_BUDGET_EXCEEDED (-32002)

    note right of Active
        GC removes sessions
        older than 7 days
    end note
```

**Source:** `crates/roko-acp/src/session.rs`

### 2.2 AcpSession State

Each session carries:

| Field | Type | Purpose |
|-------|------|---------|
| `session_id` | `String` | Server-generated UUID (`sess_<uuid>`) |
| `session_name` | `Option<String>` | Auto-set from first user message (truncated to 60 chars) |
| `config_state` | `SessionConfigState` | Model, provider, effort, gates, workflow, review strictness |
| `client_capabilities` | `ClientCapabilities` | Filesystem, terminal, MCP support declared by the editor |
| `cancel_token` | `CancelToken` | Cooperative cancellation (atomic flag + notify) |
| `conversation_history` | `Vec<ConversationTurn>` | Bounded multi-turn history (max 40 turns, 64K chars) |
| `mcp_servers` | `Vec<McpServerConfig>` | Session-scoped MCP server attachments |
| `always_allowed` | `HashSet<PermissionAction>` | Actions pre-granted via "always allow" for this session |
| `pinned_context` | `Vec<PinnedFile>` | Files pinned into every turn's system prompt (max 32 KiB each) |
| `cost_budget_usd` | `Option<f64>` | Session cost ceiling; `None` means unlimited |
| `accumulated_cost_usd` | `f64` | Spend accumulated from completed efficiency events |
| `provider_health_registry` | `Arc<ProviderHealthRegistry>` | Shared runtime health tracking |
| `provider_rate_limiter` | `Arc<ProviderRateLimiter>` | Configured RPM/TPM pool shared across sessions |

### 2.3 Session Configuration State

The `SessionConfigState` maps directly to the editor's dropdown controls:

```rust
// crates/roko-acp/src/session.rs

pub struct SessionConfigState {
    pub agent_mode: AcpMode,       // code, plan or research
    pub provider: String,          // maps to [providers.*] in roko.toml
    pub model: String,             // maps to [models.*] in roko.toml
    pub model_selection_explicit: bool, // true if user picked it
    pub effort: String,            // low, medium, high, max
    pub clippy_enabled: bool,      // gate toggle
    pub tests_enabled: bool,       // gate toggle
    pub workflow: String,          // none, express, standard, full, auto
    pub review_strictness: String, // none, quick, standard, thorough
    pub max_iterations: u32,       // pipeline retry limit (1-3)
}
```

Config updates flow through `session/config/update` (or the alias
`session/set_config_option`) and trigger a `config_option_update` notification
back to the editor so dropdowns reflect the new state.

The mode is `AcpMode` (`crates/roko-acp/src/mode.rs`), read once from the id the
editor sends: `session/set_mode` takes the ids `session/new` lists (`code`,
`plan`, `research`) and refuses any other with `INVALID_PARAMS`, leaving the mode
as it was. Everything a mode decides follows from its role (`AcpMode::role`):
the system prompt's identity, and the `AgentContract` that gates the session's
tools and its pre- and post-dispatch checks (`AcpMode::contract_role`).

### 2.4 Garbage Collection

At server startup, `SessionManager::gc_old_sessions` removes persisted sessions
older than 7 days. This prevents unbounded disk growth from abandoned sessions.

---

## 3. Mutation Consent Protocol

This is the ACP's central safety mechanism. Every side-effecting action requires
explicit editor approval before execution. The agent cannot modify files, run
commands, or access the network without the user's consent.

### 3.1 Flow

1. During prompt execution, the provider's tool loop emits a
   `CognitiveEvent::PermissionRequest` containing the action type, title, and detail.
2. The ACP event streamer intercepts this event and sends a
   `session/request_permission` JSON-RPC **request** to the editor.
3. The editor displays a permission dialog with standard options.
4. The user selects an option; the editor sends a JSON-RPC **response**.
5. The ACP server parses the response and returns the decision to the tool loop.

```mermaid
sequenceDiagram
    participant Agent as Agent / Tool Loop
    participant ACP as ACP Server
    participant Editor as Editor UI

    Agent->>ACP: CognitiveEvent::PermissionRequest<br/>(action, title, detail)
    ACP->>Editor: session/request_permission<br/>(JSON-RPC request)

    Note over Editor: User sees permission dialog:<br/>Allow / Always Allow / Reject

    alt User selects Allow
        Editor->>ACP: response {decision: "allow"}
        ACP->>Agent: Permit (single action)
        Agent->>Agent: Execute tool call
    else User selects Always Allow
        Editor->>ACP: response {decision: "always_allow"}
        ACP->>ACP: Persist to workspace trust
        ACP->>Agent: Permit (this + future same-action)
        Agent->>Agent: Execute tool call
    else User selects Reject
        Editor->>ACP: response {decision: "reject"}
        ACP->>Agent: Deny (tool returns error to model)
    else 30s timeout / disconnect
        ACP->>Agent: Deny (fail-closed default)
    end
```

**Source:** `crates/roko-acp/src/bridge_events/permissions.rs`

### 3.2 Permission Actions

An ACP session's built-in tools are roko-std's `read_file`, `write_file`,
`edit_file`, `glob`, `grep`, `bash`, `ls` and `web_fetch`, run by roko-std's own
handlers, and ACP's `retrieve` (`crates/roko-acp/src/builtin_tools.rs`). Each
declares the permission it needs in its definition. The tool loop's dispatcher
holds every call to the session role's contract, the call's tool lists and the
session's capabilities (`EffectiveToolPolicy`) before a handler runs; a tool
nothing grants is denied. Of the built-in tools, three ask the editor first
(`tool_permission_request`): `write_file` (`file_create`), `edit_file`
(`file_edit`) and `bash` (`terminal_command`).

### 3.3 Decision Outcomes

| Decision | Effect |
|----------|--------|
| Allow | Permit this single action |
| Always Allow | Permit this action for the remainder of the session; persisted to workspace trust |
| Reject | Block the action; the tool call returns an error to the model |

The 30-second timeout defaults to Reject. Cancellation during the permission wait
also defaults to Reject. A disconnected editor defaults to Reject. The pattern is
fail-closed at every edge.

### 3.4 Pre-Grant and Always-Allow

The `always_allowed` set is loaded from workspace trust at session creation and
updated dynamically when the user selects "Always Allow." Trust state is persisted
to disk so it survives session restarts:

```rust
// crates/roko-acp/src/session.rs

if matches!(decision, PermissionDecision::AlwaysAllow) {
    session.grant_always_allow(action.clone());
    AcpSession::save_workspace_trust(workdir, &session.always_allowed);
}
```

---

## 4. Prompt Experiments (A/B Testing)

An ACP prompt draws no prompt-experiment arm and neither reads nor writes
`.roko/learn/experiments.json`. A prompt is a capture: no check settles it, so its
outcome is no trial of an arm (find-e6f156, find-c4e0f8). Prompt experiments run on
Graph tasks, which draw an arm per attempt and settle its trial from the attempt's
verdict (`crates/roko-cli/src/graph_task_dispatch/prompt_experiment.rs`; managed with
`roko learn experiments`).

---

## 5. Truthful Capabilities

ACP advertises only capabilities the selected model actually supports. This prevents
the editor from offering features that will fail at dispatch time.

### 5.1 Capability Advertisement

During `initialize`, the server resolves the default model and constructs
capabilities that reflect reality:

```rust
// crates/roko-acp/src/handler.rs

let prompt_capabilities = advertised_prompt_capabilities_for_model(
    resolved.provider_kind,
    resolved.profile.is_some_and(|profile| profile.supports_vision),
);
```

The function checks:
- **Provider kind** -- certain providers support richer prompt formats
- **Vision support** -- images are only advertised if the model profile declares
  `supports_vision = true`
- **Audio** -- always rejected (not supported in any current provider path)

### 5.2 Per-Prompt Validation

Before dispatch, `unsupported_prompt_content` validates the prompt blocks against
the resolved model's capabilities. If a user submits an image to a non-vision model,
the request is rejected with `INVALID_PARAMS` before any API call is made. If the
prompt contains audio blocks, they are rejected unconditionally.

### 5.3 Content Block Validation

For prompts containing images, `validate_model_input_messages` performs structural
validation before dispatch. Multi-part content arrays are assembled per-provider
via `inject_image_parts`, which translates between the wire format and each
provider's native image encoding.

---

## 6. Persisted and Enforced USD Budgets

Each ACP session has an optional cost ceiling in USD, and every prompt is held to the
workspace's daily ceiling too. When either is spent, the session refuses further prompts.

### 6.1 Budget Lifecycle

1. **Configuration**: `budget.max_session_usd` in `roko.toml` sets the per-session
   ceiling, and `budget.max_daily_usd` the workspace's per-day one. Zero means
   unlimited. `budget.max_plan_usd` caps plan runs only; a session whose config sets
   it without `max_session_usd` gets a warning that says so at its start.

2. **Per-prompt accounting**: After each prompt completes, `acp_efficiency_event`
   prices it ([6.2](#62-cost-calculation)). The session's `accumulated_cost_usd`
   is incremented, and the prompt's cost row (role `acp`) is written to
   `.roko/learn/costs.jsonl`, where the daily ceiling reads it. A prompt on a model
   roko has no price for counts at the fallback rate, an estimate its row names in
   `priced_as`, so a cap binds on it as on a plan run (gap-b8291a). A prompt whose
   cost nothing prices is unknown: it counts in `unpriced_prompts`, which refuses
   the next prompt under a cap.

3. **Pre-prompt and per-call checks**: Before each non-slash-command prompt, the
   session's `SpendGuard` (roko-learn's `spend_ceilings`) checks the session cap and
   reads the day's spend again. If either admits no more, the server returns
   `SESSION_BUDGET_EXCEEDED` (-32002) without making an API call. During the prompt
   the guard is asked again before each model call: roko's tool loops ask it as a
   `TurnBudget`, the plain model-call path asks before its call, and a workflow
   pipeline before each step. A call it refuses ends the prompt with the reason.

4. **Budget status notification**: After each efficiency event, a
   `session_info_update` is pushed to the editor whose `_meta.roko.budget` holds the
   ceiling, accumulated spend, and remaining budget. The editor can display this in a
   status bar; spec clients that do not know the extension ignore it.

**Source:** `crates/roko-acp/src/bridge_events/cost.rs`,
`crates/roko-acp/src/bridge_events/protocol.rs`

### 6.2 Cost Calculation

`AcpPricing` (`crates/roko-acp/src/bridge_events/cost.rs`) prices a prompt's calls by
the rule a plan run counts by (SL-02, gap-b8291a): what a call's usage reports it
cost, else its tokens at the workspace's `[models.*]` rates and the built-in ones
(`roko_agent::CostTable::price`), else at the price snapshot's row for the model,
else, for a model with no rate anywhere, at the snapshot's fallback rate: the rates
of its priciest model, an estimate whose model the cost row names (`priced_as`).
A prompt's cost counts its input, output and cache reads. A workflow pipeline's
prompt costs what its phases' Claude CLI reported.

---

## 7. Shared Health and Rate-Aware Selection

ACP sessions share provider health state and rate-limit pools so that one session's
provider failure informs routing decisions across all concurrent sessions.

### 7.1 Provider Health Registry

A shared `Arc<ProviderHealthRegistry>` tracks per-provider health. Providers that
return errors are marked unhealthy and filtered from routing. The registry is
initialized lazily on the first prompt (`ensure_provider_runtime`) and shared across
all sessions via the `SessionManager`.

### 7.2 Rate Limiter

A shared `Arc<ProviderRateLimiter>` enforces configured RPM and TPM limits from
provider definitions in `roko.toml`. The limiter integrates with the health registry
so that rate-limited providers are treated as temporarily unavailable.

```rust
// crates/roko-acp/src/session.rs

fn build_provider_rate_limiter(
    roko_config: &RokoConfig,
    health: &Arc<ProviderHealthRegistry>,
) -> Arc<ProviderRateLimiter> {
    let providers = roko_config.effective_providers();
    let health_checker: Arc<dyn ProviderHealthChecker> = Arc::clone(health) as Arc<_>;
    Arc::new(
        ProviderRateLimiter::from_provider_configs(
            DEFAULT_PROVIDER_RPM,
            providers.iter(),
        )
        .with_health_registry(health_checker),
    )
}
```

### 7.3 Cascade Router Integration

When the user has not explicitly selected a model, `cascade_select_model` consults
the cascade router with the current health and rate state. The router considers
prompt complexity, effort level, provider availability, and historical performance
to choose the optimal model.

A prompt reads the router and trains none: a prompt is a capture, and Graph runs own
the router (find-e6f156).

---

## 8. Configured Sandboxing

The ACP pipeline runner applies the configured sandbox level from `roko.toml` to
every agent dispatch within a workflow. This uses the same sandbox infrastructure
as the CLI plan runner.

### 8.1 Sandbox Levels

The `RunnerSandboxLevel` enum (from `roko-core`) defines the isolation tiers:

| Level | Enforcement |
|-------|-------------|
| `None` | No additional restrictions beyond path policy |
| `Restricted` | Filesystem access limited to the workspace |
| `Quarantine` | Network access denied, exec restricted |
| `Container` | Full container isolation (when available) |

### 8.2 Pipeline Safety Layer

Each pipeline phase gets its own `SafetyLayer` instance, constructed with the
configured sandbox level:

```rust
// crates/roko-acp/src/runner.rs

fn safety_layer_for_pipeline_role_with_sandbox(
    role: &str,
    sandbox_level: RunnerSandboxLevel,
) -> SafetyLayer {
    safety_layer_for_pipeline_role(role).with_sandbox_level(sandbox_level.into())
}
```

The sandbox level propagates to every agent spawned by the pipeline -- strategist,
implementer, auto-fixer, reviewer. There is no per-phase override; the workspace
configuration is authoritative.

The layer's contract (the phase role's bundled one) is also the contract the phase's Claude CLI
runs under: `run_claude_cli_via_agent` builds the agent as every Claude CLI agent is built
(`ClaudeCliAdapter::create_agent`), so the role's forbidden tools, and the web tools for any role
but the researcher, go to `--disallowed-tools`, and the `--settings` hold every MCP call to the
contract (the `mcp__.*` PreToolUse hook). A strategist, reviewer, architect or auditor phase
gets none of Claude Code's file editors, and no phase calls an MCP tool its contract does not
let it (bug-1295b1).

---

## 9. Opaque-Phase Worktree Inspection

The ACP server tracks filesystem changes made during each prompt dispatch, enabling
post-dispatch safety verification without exposing the internals of the provider's
execution to the consent protocol.

### 9.1 WorktreeChangeSnapshot

Before dispatch, the server captures a snapshot of the git worktree state:

```rust
// crates/roko-acp/src/runner.rs

pub(crate) struct WorktreeChangeSnapshot { /* git status/ls-files state */ }

impl WorktreeChangeSnapshot {
    pub fn capture(workdir: &Path) -> Self { /* ... */ }
    pub fn changed_files(&self, workdir: &Path) -> Vec<PathBuf> { /* ... */ }
}
```

After dispatch, `changed_files` diffs the before/after state to identify exactly
which files were created, modified, or deleted. This list feeds the post-dispatch
safety check, which runs the `SafetyLayer::post_dispatch_check` against the actual
filesystem mutations.

### 9.2 Post-Dispatch Safety

The post-dispatch check runs the full safety layer (including taint, path policy,
and content scrubbing) against the changed files and the assistant's text output.
Blocking violations cause the entire prompt result to be replaced with a pipeline
error. Warning violations are logged but do not block the response.

### 9.3 Pre-Dispatch Safety

Before the cognitive task spawns, a pre-dispatch safety check validates the prompt
against the configured role and workspace context. The check evaluates:
- Role authorization for the action
- Network requirement declarations
- Workspace boundary constraints

Blocking violations prevent dispatch entirely. The agent never runs; the user sees
a "Safety check blocked this action" message.

---

## 10. MCP Servers

An editor session runs the stdio MCP servers its editor attaches and skips the
HTTP ones.

### 10.1 Session MCP Servers

Editors pass MCP server configurations at session creation, in the `mcpServers`
field of `session/new` (`SessionNewParams::mcp_servers`). The ACP server:

1. Runs each stdio server in the session's own tool loops (section 10.2), and
   reports each HTTP server as `TransportUnsupported` without starting it
2. For its Claude CLI dispatches, writes the stdio servers to
   `.roko/session-mcp.json` in Claude Code's `mcpServers` shape
   (`write_session_mcp_config`), leaving out the HTTP ones, and passes that file
   with `--mcp-config`
3. For a Claude CLI dispatch without a stdio server from the editor, passes the
   workspace's MCP config instead: a single-agent dispatch the one resolved when
   the session is created, `[agent] mcp_config`, else the workdir's own
   `.mcp.json`, never a file above it or in `$HOME` (`resolve_mcp_config_path`
   in `crates/roko-acp/src/session.rs`), and a workflow pipeline's phases the
   workdir's own `.mcp.json`. The Claude CLI gets a config in roko's `servers`
   shape rewritten in its own ([05-AGENT section 7](05-AGENT.md))

**Source:** `crates/roko-acp/src/bridge_events/tools.rs`

### 10.2 Tool Resolution

MCP tools are resolved at dispatch time by `setup_session_mcp_tools`, which
launches each stdio server, runs `initialize` and `tools/list`, and names each
tool `<server>_<tool>`. The Anthropic API tool loop registers them with the
`ToolDispatcher` beside the built-in tools the session allows (section 3.2); the
OpenAI-compatible MCP tool loop registers them alone.

Each MCP tool goes through the dispatcher's tool policy, as the builtin tools do,
and the `sandboxed` plugin tier, which every editor-attached server is held to; a
server's tool whose own name the session role's contract forbids is refused as
well. A tool that nothing grants is denied (fail-closed).

---

## 11. Pipeline Workflows

Beyond single-agent chat, ACP supports structured workflow pipelines that chain
multiple agent phases with gates and review.

### 11.1 Pipeline State Machine

The pipeline is a pure state machine: events in, actions out. No side effects.

```rust
// crates/roko-acp/src/pipeline.rs

pub enum PipelinePhase {
    Pending, Strategizing, Implementing, AutoFixing,
    Gating, Reviewing, Committing, Complete,
    Halted { reason: String }, Cancelled,
}
```

### 11.2 Workflow Templates

| Template | Phases | Use case |
|----------|--------|----------|
| `Express` | Implement -> Gate -> Commit | Fast changes, no review |
| `Standard` | Implement -> Gate -> Review -> Commit | Default for code changes |
| `Full` | Strategize -> Implement -> Gate -> Review -> Commit | Complex tasks |
| `auto` | Auto-selected based on prompt analysis | IDE dropdown option |
| `none` | Single-agent direct dispatch | Chat mode |

### 11.3 Pipeline Path

When a pipeline template is selected, ACP runs the prompt through
`run_workflow_pipeline` (`crates/roko-acp/src/runner.rs`) rather than a single
agent dispatch. It drives the state machine, spawns an agent for each phase,
and runs the check phase: the workspace's required `[[gates.rungs]]`, the checks
`roko run` makes its task's verify steps, each run as a plan's verify step runs.
The session's `clippy` and `tests` options leave out the rungs that lint or
test. A Cargo workspace that declares no rungs gets roko-gate's compile, test
and clippy gates; any other workspace gets no check.

The shared `WorkflowRun` handle is accessible to slash commands (e.g., `/workflow status`)
via the session's `shared_run: SharedWorkflowRun` field, which is an
`Arc<Mutex<Option<WorkflowRun>>>` updated by the runner in real time.

---

## 12. Config Management

ACP supports multi-layer configuration with hot-reload and provenance tracking.

### 12.1 Config Sources

Configuration is loaded in priority order, with each source tagged by its origin:

| Prefix | Source | Priority |
|--------|--------|----------|
| `global:` | Explicit `--global-config` path | 1 (highest global) |
| `project:` | Workspace `roko.toml` or explicit `--config` | 2 |
| `env:` | `ROKO_CONFIG` environment variable | 3 |
| `default:` | Implicit `~/.roko/config.toml` | 4 (lowest) |

The `initialize` response includes `configSources` so the editor can display
which config files are active.

### 12.2 Hot Reload

The `ConfigWatcher` monitors roko.toml for changes. On each inbound request, if
the watcher signals a change, the server:

1. Reloads the config file
2. Updates the `SessionManager`'s shared config
3. Pushes `config_option_update` notifications to all active sessions
4. Pushes `server/config_sources_update` if the source list changed

### 12.3 Global Config Inheritance

When an explicit `--global-config` is provided (common in editor ACP settings),
the global config provides provider registries, model definitions, and default
model/backend/effort settings. Project-level config values take precedence; global
values fill gaps. The merge uses first-wins semantics for providers and models
(`entry().or_insert()`), and only inherits `default_model` when the project config
uses the built-in default.

---

## 13. Cognitive Event Streaming

The bridge between Roko's provider system and ACP's `session/update` notification
stream.

### 13.1 Event Flow

```
Provider / Tool Loop
    |
    v
CognitiveEvent (mpsc channel, capacity 256)
    |
    v
stream_events_to_editor()
    |
    +-- TokenChunk(text) --> session/update { text_delta }
    +-- ToolCallStart   --> session/update { tool_call }
    +-- ToolCallResult  --> session/update { tool_result }
    +-- PermissionRequest --> session/request_permission
    +-- Complete        --> return SessionPromptResult
    +-- Failure         --> session/update { dispatch_failure }
    +-- MaxTokens       --> return stop_reason: MaxTokens
```

### 13.2 Concurrent Message Handling

While streaming events, the server simultaneously reads inbound messages to handle:
- `session/cancel` notifications (cancel the active prompt)
- JSON-RPC responses to outbound requests (permission responses)
- Client disconnection (treated as cancellation)

This is implemented via `tokio::select!` with biased cancellation priority.

---

## 14. Slash Commands

ACP sessions support slash commands (prefixed with `/`) that bypass model dispatch
and execute local operations. Slash commands are not counted against the session
budget.

Available commands are sent to the editor via `available_commands_update` after
session creation and resume, adapting to bare mode configuration.

**Source:** `crates/roko-acp/src/bridge_events/slash_commands.rs`

---

## 15. Known Stability Issues

ACP stability was identified as a P0 issue and partially addressed:

### 15.1 Fixed (commit `815d96c90`)

| Issue | Fix |
|-------|-----|
| 7 crash-path panics | Defensive error handling, Option/Result propagation |
| Event channel overflow | Channel capacity increased from 64 to 256 |
| TOCTOU race on session busy flag | Replaced flag check+set with `AtomicBool::compare_exchange` |
| Blocking experiment I/O on tokio runtime | Moved to `tokio::task::spawn_blocking` |
| Reviewer silent approval on error | Reviewer now reports failure instead of silently approving |

### 15.2 Open

| Item | Backlog ID | Size |
|------|-----------|------|
| ACP spec upgrade v0.12 -> v0.13 + bridge_events refactor | 18 | XL |
| ACP tool permission gate (plugin tier + command ceiling) | 45 | M |
| ACP single-agent chat tools require client capability declaration | 56 | M |
| ACP test coverage (MCP crash + tool matrix) | 46 | S |

---

## 16. Verification

### 16.1 Start the ACP Server

```bash
cargo run -p roko-cli -- acp
```

The server starts on stdio, logs to `.roko/acp.log`, and waits for an `initialize`
request. In practice, the editor launches this process automatically when the
Roko agent is selected.

### 16.2 Manual Protocol Test

```bash
# Send initialize and read the response:
echo '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":1}}' \
  | cargo run -p roko-cli -- acp 2>/dev/null | head -1 | jq .
```

### 16.3 Run Tests

```bash
cargo test -p roko-acp
```

### 16.4 Integration Tests

| Test file | Coverage |
|-----------|----------|
| `crates/roko-acp/tests/protocol_conformance.rs` | JSON-RPC framing, initialize, session lifecycle |
| `crates/roko-acp/tests/telemetry_integration.rs` | Efficiency events, episode logging |
| `crates/roko-acp/tests/helpers.rs` | Test utilities for mock transport |

---

## 17. Depth Files

| File | Topic |
|------|-------|
| [depth/27-acp/01-acp-protocol.md](depth/27-acp/01-acp-protocol.md) | Wire format, protocol constants, error codes, request and notification methods, transport, dispatch loop |
| [depth/27-acp/02-cursor-integration.md](depth/27-acp/02-cursor-integration.md) | Editor launch, workspace detection, config layering and hot reload, bare mode, slash commands |
| [depth/27-acp/03-budget-enforcement.md](depth/27-acp/03-budget-enforcement.md) | Session cost state, budget configuration, enforcement points, budget status in responses |
| [depth/27-acp/04-mutation-consent-experiments.md](depth/27-acp/04-mutation-consent-experiments.md) | Mutation consent protocol, prompt experiments (A/B testing), session modes and config options |
| [docs/v2 ACP Integration Guide](../v2/ACP-INTEGRATION-GUIDE.md) (superseded) | The full method and notification reference, the [pipeline](../v2/ACP-INTEGRATION-GUIDE.md#7-the-pipeline-multi-phase-workflow), knowledge integration and troubleshooting, last updated 2026-10-02 |

---

## 18. Cross-References

| Topic | Chapter | Relationship |
|-------|---------|-------------|
| Agent dispatch and provider kinds | [05-AGENT](05-AGENT.md) | ACP dispatches through the same provider factory |
| Safety layer and tool policy | [12-SAFETY](12-SAFETY.md) | ACP pre/post-dispatch checks use SafetyLayer |
| Cascade routing and model selection | [08-LEARNING](08-LEARNING.md) | ACP cascade selection uses the shared CascadeRouter |
| Prompt experiments | [08-LEARNING](08-LEARNING.md) | Graph tasks run them; an ACP prompt draws no arm (§4) |
| Gate pipeline | [07-GATES](07-GATES.md) | ACP's workflow check phase runs the workspace's required `[[gates.rungs]]`, and roko-gate's compile, test and clippy gates only in a Cargo workspace that declares none (section 11.3) |
| System prompt builder | [06-COMPOSITION](06-COMPOSITION.md) | ACP sessions build system prompts via SystemPromptBuilder |
| Graph engine | [03-GRAPH](03-GRAPH.md) | ACP workflow engine path uses the Graph engine |
| Execution | [04-EXECUTION](04-EXECUTION.md) | ACP assembles its services in `crates/roko-acp/src/session.rs` (section 2 there) |
