# roko-mcp-code

A stdio MCP server that answers code-intelligence queries (search, symbols, references, callers, assembled context)
from a roko-index `WorkspaceIndex`.

## What it is

A library and the `roko-mcp-code` binary, layer 2. It depends on roko-core,
[roko-index](../roko-index/README.md) and [roko-mcp-stdio](../roko-mcp-stdio/README.md), whose `serve_stdio` loop
runs the protocol; no crate depends on it. It is a default workspace member, so a bare `cargo build` builds it, and
the release workflow (`.github/workflows/release.yml`) packages its binary beside `roko`.

No roko code starts the server: an MCP client does, when its config names the binary. On a plan run, roko's own tool
loops take their MCP servers from the file `[agent] mcp_config` names (`SharedAgentFactory::new` in
`crates/roko-cli/src/dispatch/factory.rs`), in roko's `McpConfig` format (`crates/roko-agent/src/mcp/config.rs`):

```json
{
  "servers": [
    {
      "name": "code",
      "command": "roko-mcp-code",
      "env": { "ROKO_WORKSPACE_ROOT": "/path/to/project" }
    }
  ]
}
```

A roko agent sees these tools as `code.search_code` and so on (`<server>.<tool>`). Clients that read an
`mcpServers` map, such as the Claude CLI and Claude Desktop, take the same command and `env`.

## Main types and functions

- `run` (`src/lib.rs`): the whole server. It loads a `WorkspaceIndex` once, from `ROKO_WORKSPACE_ROOT` or else the
  current directory, then serves `initialize`, `tools/list` and `tools/call` over stdin and stdout. `src/main.rs`
  only calls it; the binary takes no arguments.
- `handle_tools_list`: the advertised tools, each with its input schema:
  - search: `search_code` (keyword, HDC fingerprint or hybrid search, filtered by file pattern and symbol kind) and
    `find_similar_patterns` (similarity to a symbol or a snippet);
  - symbols: `get_symbol_context` (definition, dependencies and callers), `find_references`,
    `find_implementations`, `get_callers` and `get_file_ast` (one file's imports and symbols);
  - overview: `workspace_map` (crates, modules and top symbols), `get_index_stats` and `get_context`, which
    assembles the code most relevant to a task description within a token budget;
  - plans: `get_plan_context`, the plans under `plans/` with the workspace's top error patterns and latest episodes.
- `dispatch_tool_call`: runs a call by tool name. It also answers four names `tools/list` does not advertise:
  `symbol_lookup`, `call_graph`, `imports` and `semantic_search`.

## Invariants and files

- Every advertised tool is read-only: `tool_spec_ro` gives each one `readOnlyHint: true` and
  `openWorldHint: false`, so roko's safety layer and effects policy never treat a call as an outbound effect.
- The server never writes. A file argument resolves inside the workspace root or is refused
  (`resolve_workspace_file`).
- Symbol, reference, caller, implementation and fingerprint queries answer from the `WorkspaceIndex` built at
  startup, which is never refreshed. Keyword search and `workspace_map` rescan the files on each call with this
  crate's own line parsers (`parse_source_summary`), so after an edit the two can disagree.
- Both walks take `.rs`, `.ts`, `.tsx`, `.js`, `.jsx` and `.go` files and skip `.git`, `.roko`, `target`,
  `node_modules` and other build and cache directories (`should_skip_dir` here and in roko-index).
- Nothing but JSON-RPC goes to stdout; logs go to stderr.

Files it reads, all under the workspace root: the source files, `plans/<plan>/tasks.toml`,
`.roko/learn/error-patterns.json` and `.roko/episodes.jsonl` (the last three for `get_plan_context` only).

## Cargo features

None.

## Testing

```bash
cargo test -p roko-mcp-code
```

The tests are unit tests in `src/lib.rs`, over in-memory indexes and temporary workspaces; there is no `tests/`
directory. `tools_list_includes_documented_tools` pins the advertised names, and
`tools_list_all_tools_carry_read_only_annotations` their annotations.

## Why it looks like this

- The server runs on roko-mcp-stdio's loop, so it frames messages, answers `ping` and reports the protocol version
  the same way as roko's other MCP servers (`fc90b74b6`, gap-23e02f).
- Each tool declares its hints because roko reads an undeclared hint the way the MCP spec defaults it, as open
  world, which would make every query an outbound effect (bug-c973f7, `7d4f86d06`).
- `get_plan_context` reads task status from `tasks.toml`. A Graph run keeps that status in its checkpoint under
  `.roko/state/graph/<plan>/`, so the tool reports what a plan's file declares, not how its last run ended.
- Open questions, parked: the four unadvertised tool names (bug-095f57), and per-worktree configs, without which an
  agent in a task's worktree queries the index of the checkout the server started in (gap-594d3d).
