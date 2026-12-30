# roko-agent

The agents roko runs: provider adapters, roko's own tool loop, the tool dispatcher and its safety layer, the MCP
client, and supervision of agent processes.

## What it is

roko's model calls go through this crate: plan tasks, roko's chat (plain `roko`), editor sessions, serve's
dispatch, plan generation, dreams and knowledge distillation. A caller hands `create_agent_for_model` a `RokoConfig` and a model
key and gets back a `Box<dyn Agent>` that is configured, scoped to a role's safety policy and screened at its output.

It sits in layer 2 (`[package.metadata.roko] layer = 2`) and depends on roko-core, roko-fs, roko-graph (the immune
screens run as a roko-graph pipeline) and roko-std (the built-in tool handlers). Its dependents are roko-cli,
roko-serve, roko-acp, roko-agent-server, roko-gate, roko-learn, roko-neuro, roko-dreams and
roko-compose, plus roko-tests as a dev-dependency. On a plan run, roko-cli's `ProviderDispatcher`
(`crates/roko-cli/src/dispatch/provider.rs`) builds each try's agent here.

## Main types and functions

- `Agent`, `AgentResult` (`src/agent.rs`): the trait every backend implements. `run` takes a prompt `Signal` and
  returns the output signal, a trace of intermediate signals, usage and whether the run succeeded.
- `create_agent_for_model`, `AgentOptions`, `ProviderAdapter`, `adapter_for_kind` (`src/provider/mod.rs`): the one
  constructor. It resolves the model key to a provider profile, picks the static adapter for the provider's
  `ProviderKind` (`crates/roko-core/src/agent.rs`), applies the role's safety layer, timeouts and credential scrub,
  and wraps the agent in the immune boundary. Async callers use `create_agent_for_model_async`, which builds an
  agent that discovers its MCP tools on tokio's blocking pool, so discovery never holds a runtime's thread.
- The adapters come in two families:
  - **Opaque harnesses** run their own tool loop, and roko reads their event stream: `ClaudeCliAgent`
    (`src/claude_cli_agent.rs`), the Codex CLI (`ExecAgent` with `src/provider/codex_cli/`), `CursorCliAgent` and
    `CursorAgent` (`src/cursor_cli_agent.rs`, `src/cursor_agent.rs`), the Gemini CLI
    (`src/provider/gemini_cli.rs`), Hermes (`src/hermes/`) and OpenClaw (`src/openclaw/`). Shared harness pieces
    (ACP client, child-process runner, capability probes) are in `src/harness/`.
  - **HTTP model APIs** that roko drives with its own tool loop: Anthropic (`src/provider/anthropic_api.rs`),
    OpenAI-compatible (`OpenAiCompatLlmBackend` in `src/openai_compat_backend.rs`; OpenAI's reasoning models use the
    Responses API, `src/openai_responses.rs`), Cerebras (`src/provider/cerebras.rs`), Gemini (`src/gemini/`) and
    Perplexity (`src/perplexity/`). `OpenAiCompatLlmBackend` is the one OpenAI-compatible client: it calls
    `{base_url}/chat/completions`, the base naming the API's version path, and a model without tools runs the same
    loop with nothing to call.
- `ExecAgent` (`src/exec.rs`): any CLI that reads a prompt on stdin. `MockAgent` (`src/mock.rs`): scripted replies
  for tests.
- `ToolLoopAgent` and `ToolLoop` (`src/tool_loop/`): the multi-turn loop of prompt, model, tool calls and results
  for the HTTP backends. The translators in `src/translate/` turn canonical tool specs and calls into each wire
  format and back.
- `ToolDispatcher` (`src/dispatcher/mod.rs`): runs one tool call through argument and registry checks, the role's
  tool policy, the role's `SafetyLayer`, the durable immune controls and the outbound-effect policy, then the handler
  under its timeout, and bounds and scrubs the result. Handlers come from a `HandlerResolver`; roko's built-in tools
  resolve through `roko_std::tool::handler_for`.
- `SafetyLayer` and the role contracts (`src/safety/`, bundled contracts in `src/safety/contracts/`): the policy the
  dispatcher enforces for each role. `EffectiveToolPolicy` (`src/safety/tool_policy.rs`) is the one answer to whether
  a role may run a tool: the names its contract (from roko-std's role profile) and its task deny or allow, and the
  capabilities the tool needs; a tool outside roko-std's own, such as an MCP server's, needs what the role's profile
  grants.
- MCP client (`src/mcp/`): `McpClient` over stdio, `McpRuntime`, and `workspace_mcp_config`, which reads only the
  workspace's own `.mcp.json`. MCP tools are named `<server>.<tool>` (`MCP_TOOL_SEPARATOR`).
- `ModelCallService` (`src/model_call_service.rs`): roko-core's `ModelCaller` for single model calls, with cost
  tracking and runtime events. roko-serve, roko-acp, roko's chat and the learning helpers call models through it.
- Process supervision (`src/process/`): a process group per agent, kill escalation from closing stdin to SIGTERM to
  SIGKILL, resource limits, the provider-credential scrub, and a PID registry that finds orphans after a crash.
- Immune screening: `ImmuneScreenedAgent` (`src/immune_boundary.rs`) screens a provider's final output, and
  `src/tool_immune.rs` screens tool results and keeps durable per-tool controls.
- `ProviderRateLimiter` (`src/rate_limit.rs`): per-provider requests and tokens a minute, which a plan run builds
  from `[providers.<id>.limits]` and passes to its agents (`AgentOptions::rate_limiter`), and the calls at once each
  endpoint's rate limits showed it takes, which every OpenAI-compatible call learns on one process-wide limiter
  (`openai_compat_backend::shared_rate_limiter`). A call held back while the endpoint is at that limit waits in a
  first-come queue per endpoint, and each slot that frees goes to the call that has waited longest. It consults
  provider health.

## Invariants and files

- Missing policy fails closed. A model key that no provider resolves is an error, never a fallback agent. An adapter
  runs tools in process only if it says so (`ProviderAdapter::supports_local_tool_runtime` defaults to `false`).
  `SafetyLayer::with_defaults` denies every tool, and a role without a bundled contract gets none unless `roko.toml`
  lists its tools.
- Only the in-process tool loops send tool calls through `ToolDispatcher`. A harness runs its own tools; for the
  Claude CLI, roko's `--settings` install PreToolUse hooks that run `roko hook pre-tool-use`
  (`src/claude_cli_agent/hook.rs`), which applies the same shell policy (`check_shell_command`) and key-file rules,
  and, under a contract, holds each MCP tool call to it with the dispatcher's `EffectiveToolPolicy` and to its
  server's tier, by the annotations roko lists from the run's MCP servers when it spawns the run
  (`src/claude_cli_agent/mcp_grants.rs`). A Gemini CLI run
  under a contract that restricts its tools, or whose role may not reach the network, gets them as the CLI's own
  `tools.core` allowlist, with MCP servers shut out, in a system settings file of its own
  (`src/provider/gemini_cli.rs`). Under a contract every CLI adapter keeps the network the researcher's, as roko's
  tool loop does (`safety::role_network`): the Claude CLI denies WebFetch and WebSearch, Codex runs with its sandbox
  network and web search off, and Codex's broker (`src/exec.rs`) stops a web search and every MCP call.
- An adapter says which of a contract's restrictions (its tool allowlist, its forbidden tools, the network) it holds
  its agent to (`ProviderAdapter::contract_enforcement`, `src/provider/contract_support.rs`), and a contract with a
  restriction it cannot enforce is refused before the agent exists, by the agent factory and by the adapter itself:
  Codex takes no allowlist, and the Cursor CLI, Cursor's ACP fallback, Hermes and an OpenClaw ACP session take no
  contract that restricts anything. The default is none for an adapter whose agent runs its own tools. A model that
  searches the web on its provider's side (`searches_the_web`: Perplexity's, Sonar elsewhere, OpenAI's search models,
  OpenRouter's `:online` ones) is held to no network ban whatever its adapter says, so it runs for the researcher
  alone, and the Gemini API asks for Google Search grounding only for that role (`src/gemini/native.rs`).
- Every agent process carries `ROKO_AGENT_ID` and runs in its own process group. `roko safety release` refuses to run
  under that variable.
- Files, all under the workspace root the caller passes:
  - `.roko/immune/`: `tool-controls.json` (per-tool controls, read in a transaction before every handler runs; a
    ledger that cannot be read refuses the call), `agent-controls.json`, the `quarantine/` store and
    `quarantine-vault.json` (withheld outputs), and the release audits `tool-control-releases.jsonl` and
    `agent-control-releases.jsonl`. `roko safety` (`crates/roko-cli/src/commands/safety.rs`) lists and releases
    controls, and roko-serve's safety routes list and release agent controls.
  - `.roko/runtime/agent-pids/<owner_pid>-<owner_start>.json`: one PID record file per roko process
    (`src/process/registry.rs`). roko-cli keys the registry to the workspace and cleans up orphans at startup.
  - `.roko/state/tool-loop-<task>.json` in the agent's worktree: the tool loop's resumable checkpoint.

## Cargo features

- `chain` (off by default): forwarded from roko-cli's parked `chain` feature (decision 9201). It turns on
  `roko-std/chain`, so the chain tool handlers join the tool catalog.
- `integration` (off by default): the live provider tests in `tests/provider_integration.rs`. They need real API
  keys.

## Testing

```bash
cargo test -p roko-agent
cargo test -p roko-agent --test provider_parity
cargo test -p roko-agent --features integration   # live provider calls; needs API keys
```

- `tests/provider_parity.rs`: each provider family's tool-definition translation, tool-call parsing and result
  formatting.
- `tests/provider_proof_matrix.rs`: hermetic capability evidence for each `ProviderKind`.
- `tests/safety_integration.rs`, `tests/contracts.rs`, `tests/role_tools.rs`: the dispatcher never reaches a handler
  that the safety layer, a contract or a role's tool list denies.
- `tests/sse_replay.rs`: a recorded GLM-4.7 agent turn replayed through the SSE parser.
- `tests/anthropic_integration.rs`, `tests/gemini_integration.rs`, `tests/cerebras_integration.rs` and the other
  per-provider files: adapters against scripted stand-in servers, so they need no keys.
- `tests/process_integration.rs`: a killed process group takes its children with it.

## Why it looks like this

- **One constructor.** Provider wiring lives in `create_agent_for_model` and the adapters, not at call sites. A model
  key that nothing resolves used to fall back to running `cat`, which echoed the prompt back as a successful answer
  (gap-fd44df).
- **Only a person lifts an immune control.** The bash policy and the Claude CLI guard refuse `roko safety release`,
  and every agent process is marked so the command can tell it runs under an agent (find-d05b5e, gap-31e8a7).
- **Outbound effects follow the run's contract.** A tool call that sends, posts, pays or changes a remote system is
  allowed, denied or staged for a person's approval (decisions 9107, 9130, 9131).
- **No OS sandbox.** Sandbox levels filter permissions inside the process; nothing confines an agent's processes at
  the OS level (gap-8f8544).
- **OpenAI reasoning models use the Responses API.** Chat completions refuses `reasoning_effort` beside function
  tools for those models, so no agentic call to them could reason (gap-1ba0ac, bug-29014c).
- **Cached prompt tokens are priced once**, at the cache-read rate (bug-b72a37).
- **Code nothing calls is deleted**, not kept for later (find-17a9b7; find-9e9448 holds the rest of that sweep).
