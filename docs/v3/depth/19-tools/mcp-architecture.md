# MCP Architecture

> Depth file for [19-TOOLS-PLUGINS](../../19-TOOLS-PLUGINS.md) -- Model Context
> Protocol: JSON-RPC 2.0, stdio transport, tool conversion, dynamic registry,
> capabilities negotiation, and MCP targets.

---

## 1. Overview

The Model Context Protocol (MCP) is a JSON-RPC 2.0 protocol for extending LLM
agents with external tools at runtime. MCP provides dynamic tool discovery
from external servers -- complementing the statically compiled builtins and
plugin-declared tools.

MCP integration lives in `crates/roko-agent/src/mcp/`. The implementation
includes:

- MCP client (JSON-RPC over stdio transport)
- Tool converter (MCP tool schema -> Roko ToolDef)
- Dynamic tool registry (merges MCP tools with builtins)
- Config reader (`McpConfig`: the `servers` list of a JSON file such as `.mcp.json`), and
  the same servers in Claude Code's own shape for a Claude CLI run (`--mcp-config`)
- Retained live clients/resolvers for provider tool loops, each server held to its trust
  tier (`McpHandlerResolver`)

---

## 2. Protocol: JSON-RPC 2.0 over stdio

The primary transport is newline-delimited JSON-RPC over stdin/stdout:

```
Client (roko-agent)          Server (roko-mcp-github)
       |                              |
       |  {"method":"initialize"}     |
       | ---------------------------> |
       |  {"result":{caps...}}        |
       | <--------------------------- |
       |                              |
       |  {"method":"tools/list"}     |
       | ---------------------------> |
       |  {"result":{"tools":[...]}}  |
       | <--------------------------- |
       |                              |
       |  {"method":"tools/call",     |
       |   "params":{"name":"..."}}   |
       | ---------------------------> |
       |  {"result":{"content":[...]}}|
       | <--------------------------- |
```

Transport advantages:
- **Process isolation** -- crashing server does not affect the agent
- **Language agnostic** -- servers in any language
- **Security boundary** -- untrusted tools in their own process

---

## 3. Initialization Handshake

The client sends `initialize` with protocol version and capabilities. The
server responds with its capabilities. The client then sends
`notifications/initialized`.

```rust
pub struct InitializeRequest {
    pub protocol_version: String,  // "2025-11-25"
    pub capabilities: ClientCapabilities,
    pub client_info: ClientInfo,
}

pub struct ServerCapabilities {
    pub tools: Option<ToolsCapability>,
    pub resources: Option<ResourcesCapability>,
    pub prompts: Option<PromptsCapability>,
    pub logging: Option<LoggingCapability>,
}
```

Feature usage is gated by server capabilities -- the client does not call
`resources/list` if the server lacks the `resources` capability.

---

## 4. Tool Conversion

MCP tool schemas are converted to Roko `ToolDef` format:

- Tools are namespaced by server name: `<server>.<tool>`, such as `scripts.pm_sync`
- A read-only tool reads; any other also writes (the MCP spec's default)
- A tool reaches the network unless it says it is closed-world (the spec's default)
- `exec` and `git` stay off: the tool runs in its server's process
- An idempotent tool gets the `idempotent` flag

### Tool Annotations (Spec 2025-03-26+)

```rust
pub struct McpToolAnnotations {
    pub read_only: Option<bool>,        // "readOnly"
    pub read_only_hint: Option<bool>,   // "readOnlyHint"
    pub open_world: Option<bool>,       // "openWorld"
    pub open_world_hint: Option<bool>,  // "openWorldHint"
    pub idempotent: Option<bool>,       // "idempotent"
    pub idempotent_hint: Option<bool>,  // "idempotentHint"
    pub destructive_hint: Option<bool>, // "destructiveHint"
    pub title: Option<String>,
}
```

A hint is true when either of its names says so (`McpToolAnnotations::effective`).

| MCP Annotation | Roko Mapping |
|---|---|
| `readOnlyHint: true` | `read`, no `write` |
| `readOnlyHint: false` or absent | `read` and `write` |
| `openWorldHint: false` | No `network` |
| `openWorldHint: true` or absent | `network` |
| `idempotentHint: true` | `idempotent` |

---

## 5. Dynamic Registry Merge

The merged registry combines static, plugin, and MCP tools with precedence:
**static > plugin > MCP**. Name collisions are resolved by precedence order.

Tool change notifications (`notifications/tools/list_changed`) trigger
re-discovery and registry update.

```rust
pub struct DynamicToolRegistry {
    tools: Vec<ToolDef>,
    sandbox_configs: HashMap<String, SandboxConfig>,
}
```

---

## 6. MCP Targets

### Claude and Codex CLI MCP

A Claude CLI run gets the servers of roko's MCP config (`[agent] mcp_config`, else
the workdir's own `.mcp.json`) in Claude Code's own shape, the only one it reads:
`ClaudeCliAgent::claude_mcp_config` writes them as `mcpServers` to a private file
for the run, removed with it (`McpConfig::to_claude_mcp_servers`), and passes that
file with `--mcp-config`. A stdio server keeps its command, arguments and `env`; an
HTTP server becomes its `url`, with its `auth_token` as a bearer `Authorization`
header; `${NAME}` placeholders are left for Claude Code to expand; and an
`untrusted` server is left out. A file already in Claude Code's shape is passed as
it is. `--strict-mcp-config` keeps out every MCP server roko does not pass (on a
machine with a managed MCP config Claude Code refuses both flags, and roko refuses
to start a run that has an MCP config). Claude Code runs the servers and their tool
calls itself; under a role's contract, a PreToolUse hook (`roko hook pre-tool-use
mcp`) holds each MCP tool call to the contract's tool policy and to its server's
tier, as roko's own loop does: roko lists the servers' tools when it spawns the run,
once per config in a process, and hands the hook what each tool needs by its
annotations and each server's tier in a file of the run's own, its SHA-256 on the
hook's command line (`claude_cli_agent/mcp_grants.rs`, SR2-06). Without a contract
no tier but `untrusted` reaches those calls. `roko agent chat`'s streaming turn passes the config file
to Claude Code as it is (bug-ca30d6), so a file in roko's `servers` shape gives that
turn no servers.

roko passes the Codex CLI no MCP config.

### Cursor and Hermes ACP

A Cursor CLI agent, and a Hermes agent run over ACP, get roko's declarative-plugin
tools through an authenticated per-call MCP endpoint: a loopback Streamable HTTP
server (`crates/roko-cli/src/dispatch/plugin_mcp.rs`) whose bearer token carries the
task's worktree and contract, and which runs each call through roko's dispatcher.

`roko-acp` is roko's own ACP server for editors. An editor session skips an HTTP
server its editor attaches (`session/new`) and runs the stdio ones: in the
session's own tool loops each is held to the `sandboxed` tier, and a Claude CLI
dispatch gets them in a `--mcp-config` file and calls them itself. A session
advertises the default model's prompt capabilities, asks the editor before one of
its built-in tools writes a file or runs a command, keeps a persisted USD budget,
and selects models by provider health and rate limits. An ACP prompt draws no
prompt-experiment arm.

### Gemini CLI MCP

roko passes the Gemini CLI no MCP config. A run under a contract that restricts
its role's tools gets a system settings file of its own that shuts out every MCP
server and MCP tool (`crates/roko-agent/src/provider/gemini_cli.rs`).

### Definition-Only MCP

HTTP-provider MCP discovery retains executable clients and resolvers for
Anthropic/OpenAI/Gemini/Perplexity/Cerebras tool loops. Definition-only MCP
advertisements -- servers that list tools but cannot execute them -- **fail
closed**. This prevents tools from being advertised without execution
capability. The resolver holds each call to its server's tier (section 8).

---

## 7. Transport Layers

### stdio (Primary)

Default for local MCP servers. ~1ms latency. Client spawns server as child
process. Communication via newline-delimited JSON-RPC.

### Streamable HTTP (Spec 2025-03-26+)

Single HTTP endpoint for remote tools. ~10-50ms latency. Supports
`mcp-session-id` header for multi-request sessions.

roko's own tool loops run stdio servers only: they refuse an MCP config that lists
an HTTP server (`UnsupportedTransport`, `crates/roko-agent/src/mcp/bridge.rs`). A
Claude CLI run gets an HTTP server of the same file as its `url`, with its
`auth_token` as a bearer `Authorization` header (section 6), and an editor session
skips an HTTP server its editor attaches.

```json
{
  "servers": [
    {
      "name": "remote-tools",
      "transport": "http",
      "endpoint": "https://tools.example.com/mcp",
      "auth_token": "${MCP_AUTH_TOKEN}"
    }
  ]
}
```

---

## 8. Security

MCP tools are not compiled with roko, and each server's trust tier bounds them:

| Property | Builtins | MCP Tools |
|---|---|---|
| Compiled with Roko | Yes | No |
| Process isolation | No | Yes |
| Permission | Per-tool | From the server's hints; without them, write and network |
| Trust tier | None | The server's `tier`; `sandboxed` when it sets none |

A tool's permission bits come from its server's annotations, the MCP spec's
defaults filling what the server leaves out (section 4), and the role's tool
policy checks them.

Each server's `tier` in the MCP config (`untrusted`, `sandboxed`, `standard`,
`trusted`, `kernel`) bounds what roko's own tool loops may call on it.
`discover_mcp_runtime` keeps each server's tier, and the resolver that
`McpRuntime::resolver` builds, `McpHandlerResolver`
(`crates/roko-agent/src/mcp/handler.rs`), checks the capability a tool's name
implies against its server's tier on every call, and refuses a call the tier does
not permit. A server with no `tier` is treated as `sandboxed`, which permits reads
only. [12-SAFETY section 3.2](../../12-SAFETY.md#32-plugin-tier-enforcement) has what
each tier permits. A Claude CLI run calls its servers itself (section 6).

Credentials are passed via environment variables, never via stdio. roko
removes credential-like names from a server's inherited environment, so a server
sees a token only through its config entry's `env`, where a whole-value
`${NAME}` is expanded when the server starts:

```json
{
  "servers": [
    {
      "name": "github",
      "command": "roko-mcp-github",
      "env": { "GITHUB_TOKEN": "${GITHUB_TOKEN}" }
    }
  ]
}
```

---

## 9. Specification Reference

- **MCP Specification 2025-11-25** (Anthropic / Linux Foundation) -- current
  protocol version
- **MCP Specification 2025-03-26** -- introduced Streamable HTTP, tool
  annotations
- Roko targets the 2025-11-25 spec version

---

*Derived from: v1/18-tools/09-mcp-architecture.md. Sampling support section
retained as specification (not yet implemented). HTTP transport implementation
pending.*
