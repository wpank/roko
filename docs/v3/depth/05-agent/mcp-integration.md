# 05-agent/mcp-integration -- MCP Integration

> Model Context Protocol integration: the MCP config file, the Claude CLI's
> copy of it, HTTP clients and resolvers, trust tiers, tool conversion,
> multi-server dedup, DynamicToolRegistry, and the fail-closed policy.

**Parent:** [05-AGENT](../../05-AGENT.md)

**Source:** `crates/roko-agent/src/mcp/` (`config.rs`; `bridge.rs`, McpRuntime;
`handler.rs`, McpHandlerResolver), `crates/roko-agent/src/claude_cli_agent.rs`
(the Claude CLI's MCP config)

---

## 1. What Is MCP

The Model Context Protocol (MCP) is a standard for connecting LLM agents to
external tools and data sources via JSON-RPC over stdio. An MCP server exposes
tools (with JSON schema definitions), and an MCP client discovers and invokes
them at runtime. This allows dynamic tool registration without recompiling.

Roko integrates MCP at two levels: the Claude CLI gets roko's MCP servers and
runs them itself, and roko's own tool loops, the API-based providers', run them
through retained clients and resolvers.

---

## 2. Two Integration Paths

### Claude CLI

A Claude CLI run gets the servers of roko's MCP config in Claude Code's own
shape. `ClaudeCliAgent::claude_mcp_config` writes the config's `servers` as
`mcpServers` to a private file for the run, removed with it
(`McpConfig::to_claude_mcp_servers`), and passes that file with `--mcp-config`:
a stdio server as its command, arguments and `env`, an HTTP server as its `url`
with its `auth_token` as a bearer `Authorization` header, `${NAME}` placeholders
left for Claude Code to expand, and `untrusted` servers left out. A file already
in Claude Code's shape is passed as it is. Claude Code runs the servers and their
tool calls itself; under a role's contract, a PreToolUse hook (`roko hook
pre-tool-use mcp`) holds each MCP tool call to the contract's tool policy and to
its server's tier, by what each tool's annotations say it needs: roko lists the
servers' tools when it spawns the run (once per config in a process) and hands
the hook a file of them, with the file's SHA-256 on its command line
(`claude_cli_agent/mcp_grants.rs`, SR2-06). A server name may not hold `__`.
`roko agent chat`'s streaming turn passes the config file as it is (bug-ca30d6).

The Codex CLI and the Gemini CLI get no MCP servers from roko. roko has no MCP
autodiscovery.

### HTTP clients and resolvers

For HTTP-based providers (AnthropicApi, OpenAiCompat, GeminiApi, PerplexityApi,
CerebrasApi), retained live MCP clients and resolvers handle tool loops. The
`McpRuntime` in `crates/roko-agent/src/mcp/bridge.rs` keeps each server's
initialized client, and its resolver holds every call to the server's trust
tier (section 5).

---

## 3. MCP Config Discovery

roko reads MCP servers from a JSON file of its own shape, a `servers` list:

```json
{
    "servers": [
        {
            "name": "filesystem",
            "command": "mcp-server-filesystem",
            "args": ["--root", "/project"]
        },
        {
            "name": "github",
            "command": "roko-mcp-github",
            "env": { "GITHUB_TOKEN": "${GITHUB_TOKEN}" },
            "tier": "standard"
        }
    ]
}
```

An entry has a `name` (non-empty, without a `.`, unique), a `transport` (`stdio`,
the default, or `http` with an `endpoint` and an optional `auth_token`), a
`command` with its `args` and `env`, and a trust `tier` (section 5). `McpConfig`
parses only `servers`, so roko's own tool loops read a file in Claude Code's
`mcpServers` shape as no servers.

Where the file is found:

1. `[agent] mcp_config` in `roko.toml`
2. Else the workdir's own `.mcp.json`, for Claude CLI agents, serve's agent
   templates and ACP sessions: never a file above the workdir or in `$HOME`
   (`workspace_mcp_config`)

A plan run's API tool loops read `[agent] mcp_config` only.
[GitHub Integration section 5](../19-tools/github-integration.md#5-mcp-github-tools-for-agents)
lists where each consumer looks, `roko doctor` and `roko config mcp` among them.

The `roko.toml` configuration:

```toml
[agent]
mcp_config = ".mcp.json"
```

---

## 4. Tool Definitions

Roko ships 34 tool definitions by default, 51 with the parked `chain` feature:

| Category | Count | Source |
|----------|-------|--------|
| Executable local tools | 15 | `roko-std` built-in handlers |
| GitHub MCP tools | 19 | GitHub MCP server definitions |
| Typed optional-chain placeholders | 17 | With `chain`: typed but not yet executable |
| **Total** | **51** | Including placeholders |

The `roko-std` crate (`crates/roko-std/`) provides canonical built-in handlers.
The dispatcher resolves handlers through a `HandlerResolver` trait, keeping
`roko-agent` free of the `roko-std` dependency (decoupling learned from
MISTAKES-LEARNED.md M19).

---

## 5. Tool Conversion

MCP tool definitions are converted to Roko's canonical `ToolDef` format:

```rust
// crates/roko-agent/src/mcp/to_tool_def.rs
pub fn mcp_to_tool_def(mcp_tool: &McpToolDef, server_prefix: &str) -> ToolDef;
```

The tool is named `<server>.<tool>`, with category `ToolCategory::Mcp`, source
`ToolSource::Mcp { server }`, and the server's input schema (any object when the
server gives none).

### Permission assignment

An MCP tool's permission bits come from its server's annotations, the MCP spec's
defaults filling what the server leaves out (`McpToolAnnotations::effective`):
the tool writes unless it says it is read-only (`readOnlyHint`), and reaches the
network unless it says it is closed-world (`openWorldHint`); when a hint's two
spellings disagree, the dangerous reading wins; `exec` and `git`
stay off, since it runs in its server's process. The role's tool policy
(`EffectiveToolPolicy`) checks those bits as it checks any tool's.

Each server's trust `tier` in the MCP config (`untrusted`, `sandboxed`,
`standard`, `trusted`, `kernel`) also bounds what roko's own tool loops may call
on it. `McpHandlerResolver` (`crates/roko-agent/src/mcp/handler.rs`) checks the
capability a tool's name implies against its server's tier on every call, and
answers a call the tier does not permit with `PermissionDenied`. A server with no
`tier` is treated as `sandboxed`, which permits reads only
([12-SAFETY section 3.2](../../12-SAFETY.md#32-plugin-tier-enforcement)).

---

## 6. Multi-Server Deduplication

When multiple MCP servers expose tools with the same name:

1. If a tool name is unique across all servers, keep it as-is.
2. If a tool name appears in multiple servers, prefix with the server name
   (e.g., `filesystem:read_file` vs `github:read_file`).
3. If a tool name collides with a built-in Roko tool, the built-in takes
   precedence and the MCP tool is prefixed.

---

## 7. DynamicToolRegistry

The registry composes static built-in tools with dynamically discovered MCP
tools:

```rust
pub struct DynamicToolRegistry {
    static_tools: Vec<ToolDef>,
    mcp_tools: Vec<ToolDef>,
}
```

It implements the `ToolRegistry` trait, so the `ToolDispatcher` uses it
transparently -- it does not know whether a tool came from the built-in catalog
or from an MCP server:

```rust
impl ToolRegistry for DynamicToolRegistry {
    fn get(&self, name: &str) -> Option<&ToolDef> {
        self.static_tools.iter().find(|t| t.name == name)
            .or_else(|| self.mcp_tools.iter().find(|t| t.name == name))
    }
}
```

Static tools take precedence over MCP tools with the same name.

---

## 8. MCP in the ToolLoop

For HTTP-based agents using Roko's ToolLoop, the MCP integration pipeline
(`tool_registry_for_options`, `crates/roko-agent/src/provider/openai_compat.rs`):

```
1. McpConfig::load(path)            -> McpConfig (its `servers`)
2. discover_mcp_runtime(&config)    -> McpRuntime: each stdio server spawned,
                                       initialize, tools/list, mcp_to_tool_def,
                                       dedup_tools; each server's tier kept
3. DynamicToolRegistry::new()       -> merges built-in + MCP tools
4. McpRuntime::resolver(static)     -> McpHandlerResolver over the live clients
5. ToolLoop::new(translator, dispatcher, backend)
6. loop.run(system, user, all_tools, ctx)
```

A plan run discovers the runtime once, from `[agent] mcp_config`, and hands it to
its agents (`SharedAgentFactory::new`). The `ToolDispatcher` handles MCP tool
calls by routing through the resolver, which tries the built-in handlers first,
then routes `<server>.<tool>` to that server's client once the server's tier
permits the call:

```
ToolDispatcher -> McpHandlerResolver (tier check) -> McpToolHandler -> McpClient -> MCP Server
```

---

## 9. Fail-Closed Policy

**Definition-only MCP advertisements fail closed.** Servers that declare tools
but do not provide execution endpoints are rejected by the ToolDispatcher.
A tool call against a definition-only MCP server results in a
`ToolError::HandlerNotFound` rather than silent failure.

This policy ensures that:
- No tool call can be silently dropped
- The agent always receives explicit feedback about tool availability
- Partially configured MCP servers do not create confusion

---

## 10. MCP Configuration via CLI

`roko.toml` lists no MCP servers: `[agent] mcp_config` names the JSON file that
does (section 3).

```toml
# roko.toml
[agent]
mcp_config = ".roko/mcp.json"

# Or via CLI:
# roko config mcp list    -- List configured MCP servers
# roko config mcp test    -- Test MCP server connectivity
# roko config mcp add     -- Add a new MCP server
```

---

## 11. Plugin MCP Integration

Declarative-plugin tools reach an agent in one of two ways. roko's own tool
loops run them in process (`LocalToolRuntime`). A Cursor CLI agent, or a Hermes
agent run over ACP, gets them through an authenticated per-call MCP endpoint: a
loopback Streamable HTTP server (`CliPluginMcpBridge`,
`crates/roko-cli/src/dispatch/plugin_mcp.rs`) whose bearer token carries the
task's worktree and contract, and which runs every call through the
`ToolDispatcher` with a `SafetyLayer` under that contract. Any other provider,
the Claude and Codex CLIs among them, refuses a run that has plugin tools
(`AgentCreationError::LocalToolsUnsupported`). The `roko-plugin` crate holds the
plugin manifests and the capability policy; it has no MCP code.

---

## 12. Citations

1. `crates/roko-agent/src/mcp/config.rs` -- McpConfig, workspace_mcp_config,
   to_claude_mcp_servers.
2. `crates/roko-agent/src/mcp/bridge.rs` -- McpRuntime, discover_mcp_runtime.
3. `crates/roko-std/` -- 35 built-in tool definitions and handlers.
4. `crates/roko-agent/src/dispatcher/mod.rs` -- HandlerResolver, fail-closed
   tool dispatch.
5. `crates/roko-agent/src/mcp/handler.rs` -- McpHandlerResolver, the tier check.
6. `crates/roko-agent/src/claude_cli_agent.rs` -- claude_mcp_config.
7. `crates/roko-cli/src/dispatch/plugin_mcp.rs` -- the plugin tools' per-call
   MCP endpoint.
