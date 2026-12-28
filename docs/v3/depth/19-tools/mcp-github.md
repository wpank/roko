# MCP GitHub Integration

> Depth file for [19-TOOLS-PLUGINS](../../19-TOOLS-PLUGINS.md) -- the 19 GitHub
> MCP tool catalog entries shipped with `roko-std`, their read/write
> classification and arguments, and how they integrate with the
> `roko-mcp-github` server. [GitHub Integration](github-integration.md) covers
> the rest of roko's GitHub use: `roko github status`, the issue filer and
> webhooks.

---

## 1. Overview

`roko-std` ships 19 GitHub MCP tool catalog entries alongside the 15 standard
built-in tools. These entries are defined in
`crates/roko-std/src/tool/builtin/github.rs` and describe tools that are
dispatched through a `roko-mcp-github` MCP server process rather than executed
in-process. The catalog entries carry `ToolSource::Mcp { server:
"roko-mcp-github" }` so the `validate_tool_catalog()` check exempts them from
the local handler requirement, and a provider tool loop drops an entry that has
no running server behind it rather than advertise a tool it cannot run.

---

## 2. The 19 GitHub Tools

Every tool takes `owner` and `repo` (the repository) besides the arguments
below. The server refuses a call with an argument the tool does not list, as
invalid params (section 2.2).

### 2.1 Read-Only Tools (9)

| Tool | What it does | Required | Optional |
|---|---|---|---|
| `github.list_prs` | List pull requests | | `state` (`open`, `closed`, `all`; default `open`), `head`, `base`, `per_page` (default 30) |
| `github.get_pr` | A pull request with its diff stats, mergeability and review summary | `number` | |
| `github.list_issues` | List issues | | `state` (`open`, `closed`, `all`; default `open`), `labels`, `assignee`, `per_page` (default 30) |
| `github.get_file` | Fetch a file | `path` | `ref` |
| `github.search_code` | Search code in the repository | `query` | `per_page` |
| `github.list_commits` | List commits | | `sha`, `path`, `since`, `until`, `per_page` |
| `github.get_branch` | Branch metadata | `branch` | |
| `github.compare_branches` | Compare two branches | `base`, `head` | |
| `github.get_actions_status` | A ref's CI state, from its check runs and commit statuses | `ref` | |

The read tools carry `readOnlyHint: true`, and their catalog entries
`permission.write = false`. `get_actions_status` reads both places GitHub keeps
CI results, the check runs (where Actions reports) and the combined commit
status (where other CI reports), and folds them into one `state`: `failure` if
anything failed, `pending` while anything runs or when nothing has reported, else
`success` (`fold_ci_state`). `roko github status` shows the same state.

### 2.2 Write Tools (10)

| Tool | What it does | Required | Optional |
|---|---|---|---|
| `github.create_pr` | Create a pull request | `title`, `body`, `head`, `base` | `draft` (default false) |
| `github.comment_pr` | Comment on a pull request | `number`, `body` | |
| `github.review_pr` | Submit a review | `number`, `event` (`APPROVE`, `REQUEST_CHANGES`, `COMMENT`), `body` | `comments` (inline comments, each a `path`, `line` and `body`) |
| `github.merge_pr` | Merge a pull request (destructive) | `number` | `merge_method` (`merge`, `squash`, `rebase`; default `merge`), `commit_title` |
| `github.create_issue` | Create an issue | `title`, `body` | `labels`, `assignees` |
| `github.comment_issue` | Comment on an issue | `number`, `body` | |
| `github.close_issue` | Close an issue (destructive) | `number` | `reason` (`completed`, `not_planned`) |
| `github.add_labels` | Add labels to an issue or pull request | `number`, `labels` | |
| `github.create_label` | Create a repository label | `name`, `color` | `description` |
| `github.create_branch` | Create a branch at a commit | `branch`, `from_sha` | |

The write tools carry `readOnlyHint: false` and `permission.write = true`.
`merge_pr` and `close_issue` also carry `destructiveHint: true`: they change
state rather than add to it. Each tool's handler takes what its schema lists
and nothing else: a call with a property the schema does not list is refused
as invalid params (`tool_schemas_match_handler_arguments`, bug-d8c742).

### 2.3 Which roles may run them

Every GitHub tool reaches the network (`openWorldHint: true`, catalog
`permission.network = true`). In roko's own tool loop, the one the HTTP
providers use, the tool policy (`EffectiveToolPolicy`) decides: the loop grants
the network to the researcher alone, so the researcher may run the read tools,
and no bundled role may run the write tools, which need both writing and the
network. The table test `effective_tool_policy_table` pins this with MCP tools
of the same shapes (`mcp.fetch`, `mcp.post`). The Claude CLI runs MCP tools in
its own loop; under a role's contract, its PreToolUse hook (`roko hook
pre-tool-use mcp`, `crates/roko-agent/src/claude_cli_agent/hook.rs`) holds each
call to the same policy and to the server's tier, judging the tool by the hints
roko listed from the server when it spawned the run
(`claude_cli_agent/mcp_grants.rs`), and by the MCP spec's defaults (it writes and
reaches the network) for a tool nobody listed. In
roko's loop the outbound-effect policy also reads the hints: a write is an
outbound effect, which the run's contract allows, refuses or stages for a
person's approval. Each server's `tier` bounds the calls too (section 4).

---

## 3. Catalog Registration

GitHub tools are registered alongside standard tools in the `ROKO_BUILTIN_TOOLS`
LazyLock:

```rust
// crates/roko-std/src/tool/builtin/mod.rs
pub static ROKO_BUILTIN_TOOLS: LazyLock<Vec<ToolDef>> = LazyLock::new(|| {
    let mut tools = vec![
        // ... 15 standard tools ...
    ];
    tools.extend(github::all_tool_defs());
    tools
});
```

The `github` module exposes:
- `GITHUB_TOOL_COUNT: usize = 19` -- compile-time constant
- `GITHUB_TOOL_NAMES: [&str; 19]` -- canonical name list
- `all_tool_defs() -> Vec<ToolDef>` -- constructs all 19 definitions

Every GitHub tool has `category: ToolCategory::Mcp` and
`source: ToolSource::Mcp { server: "roko-mcp-github".to_string() }`, and its
`metadata` carries the same MCP hints as the server's `tools/list`, which the
effects policy reads.

---

## 4. Configuration and Authentication

roko reads MCP servers from a JSON file, not from `roko.toml`. `[agent] mcp_config`
names it; without it, Claude CLI agents, serve's agent templates and ACP read the
workdir's own `.mcp.json` ([GitHub Integration section 5](github-integration.md#5-mcp-github-tools-for-agents)
says which consumer looks where):

```toml
# roko.toml
[agent]
mcp_config = ".roko/mcp.json"
```

```json
{
  "servers": [
    {
      "name": "github",
      "transport": "stdio",
      "command": "roko-mcp-github",
      "args": [],
      "env": { "GITHUB_TOKEN": "${GITHUB_TOKEN}" },
      "tier": "standard"
    }
  ]
}
```

- The server takes no arguments: it ignores `args`, and each tool call names its
  repository with `owner` and `repo`.
- `tier` bounds what roko's own tool loops may call on the server
  (`McpHandlerResolver`, [12-SAFETY section 3.2](../../12-SAFETY.md#32-plugin-tier-enforcement)).
  A server without one is treated as `sandboxed`, which refuses the tools whose
  names say they create; the example's `standard` allows them. A Claude CLI run
  gets every server but an `untrusted` one and calls them itself.
- Each tool is exposed as `<name>.<tool>`, so a server named `github` gives
  `github.github.list_prs`. `name` must be non-empty, without a `.`, and unique.
- roko removes credential-like names, `GITHUB_TOKEN` among them, from an MCP
  server's environment, so the server sees the token only through `env`. A
  whole-value `${NAME}` there is expanded when the server starts.

The server reads `GITHUB_TOKEN` when a tool is called, not at startup, so
`initialize` and `tools/list` work without it; a call then fails with
`GITHUB_TOKEN is not set` or `GITHUB_TOKEN is set but empty`. The token is sent
as a bearer credential, so a personal access token or a GitHub App installation
token works. It never traverses the stdio channel.

---

## 5. Rate Limiting

GitHub's own limits apply (5,000 REST requests an hour for a token, 30 code
searches a minute). The server handles them in `send_github_request`
(`crates/roko-mcp-github/src/main.rs`):

- A 429 answer is retried up to five times. Each wait is the `Retry-After`
  header (seconds or an HTTP date), or else 1 s doubling up to 30 s. There is
  no jitter, and other errors, such as a 403 secondary rate limit, are not
  retried.
- When an answer reports fewer than 10 requests left (`x-ratelimit-remaining`),
  the server waits until `x-ratelimit-reset` (1 s if that header is missing)
  before returning it.

---

## 6. `roko github status`

`roko github status` (`crates/roko-cli/src/commands/github.rs`) does not use the
MCP server or its configuration. It calls the GitHub REST API directly through
`GitHubClient`, the library half of `roko-mcp-github`
(`crates/roko-mcp-github/src/lib.rs`), with `GITHUB_TOKEN` and the `[github]`
section of `roko.toml`; [GitHub Integration](github-integration.md) describes
what it reports.

---

## 7. Test Coverage

The catalog's tests in `crates/roko-std/src/tool/builtin/github.rs` verify:

- All 19 GitHub tools are defined, in `GITHUB_TOOL_NAMES` order, with no duplicates
- Each tool has `category: Mcp` and `source: Mcp { server: "roko-mcp-github" }`
- Write tools have `permission.write = true`; read-only tools have
  `permission.write = false`

`github_tool_catalog_entries` in `crates/roko-std/src/tool/registry.rs` checks
that they appear in the registry and that `validate_tool_catalog()` does not
flag them as unhandled. The server's tests in
`crates/roko-mcp-github/src/main.rs` cover `tools/list` and each tool's hints,
that each tool's handler takes exactly what its schema lists, the requests of
several tools (`search_code`, `list_issues`, `create_issue`, `create_pr`,
`review_pr`, `merge_pr`) against a local stand-in for the GitHub API, and the
rate-limit waits; `GitHubClient`'s tests in `lib.rs` cover the 429 retry and a
review's inline comments.

---

## 8. Source Locations

| Component | Path |
|---|---|
| GitHub tool definitions | `crates/roko-std/src/tool/builtin/github.rs` |
| Tool registry tests | `crates/roko-std/src/tool/registry.rs` |
| MCP server | `crates/roko-mcp-github/src/main.rs` |
| `GitHubClient` | `crates/roko-mcp-github/src/lib.rs` |
| MCP config file parsing | `crates/roko-agent/src/mcp/config.rs` |
| `roko github status` | `crates/roko-cli/src/commands/github.rs` |

---

*Derived from: v1/18-tools/10-mcp-github.md. Bounty program removed (internal
project). Tool count corrected from 17 to 19 per actual implementation.*
