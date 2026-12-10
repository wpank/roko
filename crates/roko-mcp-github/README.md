# roko-mcp-github

GitHub for roko: an MCP server that gives agents `github.*` tools, and the blocking REST client roko-cli calls
directly.

## What it is

A crate with two targets, layer 2. Its only roko dependency is roko-mcp-stdio.

- The `roko-mcp-github` binary (`src/main.rs`) is an MCP server over stdio. Its tools cover pull requests, issues
  and labels, file contents and code search, commits and branches, and Actions status. `tools/list` names them.
- The `roko_mcp_github` library (`src/lib.rs`) holds `GitHubClient`. roko-cli depends on the library, not the
  binary: `roko github status` (`crates/roko-cli/src/commands/github.rs`) and the live `GitHubOps` adapter
  (`crates/roko-cli/src/github_ops_impl.rs`) call it.

It is a default workspace member, so a bare `cargo build` builds the binary. The release workflow packages `roko`
and `roko-mcp-code`, not this binary.

Who runs the binary:

- the cloud worker, to open a plan's pull request with `github.create_pr` (`crates/roko-cli/src/worker/cloud.rs`);
- any agent whose MCP config names it.

roko-std's tool catalog (`crates/roko-std/src/tool/builtin/github.rs`) lists the same tools under this server's
name, so permission checks and tool listings know them before the server runs. roko serve's integration catalog
(`crates/roko-serve/src/integrations.rs`) names it too.

## Main types and functions

- `GitHubClient` (`src/lib.rs`): a blocking client (`new` takes a token, `from_env` reads `GITHUB_TOKEN`) for
  branches, pull requests, reviews, issues, labels and Actions status. Async callers wrap it in `spawn_blocking`.
- `handle_request` (`src/main.rs`): answers `initialize`, `tools/list` and `tools/call`; `serve_stdio` from
  roko-mcp-stdio runs the loop.
- `handle_tools_list`: each tool's name, input schema and MCP annotations. `github_read_tool`, `github_write_tool`
  and `github_destructive_tool` set the hints.
- `issue_event_from_payload` and `issue_event_to_signal` (`src/lib.rs`) parse an `issues` or `issue_comment` webhook
  into a signal kind and payload. Nothing outside this crate calls them.

## Invariants and files

- Every tool declares `readOnlyHint`, `destructiveHint`, `idempotentHint` and `openWorldHint`. Reads are read-only;
  only `github.merge_pr` and `github.close_issue` are destructive. roko's effects policy reads these hints: an
  undeclared hint defaults to the most dangerous reading, which would stage or refuse even a read.
- roko-std's catalog must name the same tools with the same hints as `handle_tools_list`.
- The token comes only from `GITHUB_TOKEN`. A missing or empty token fails the tool call, not the server.
- Requests back off on GitHub's rate limits: a low `X-RateLimit-Remaining`, `Retry-After`, and exponential retries.
  The request helpers in `src/main.rs` repeat the client's rate-limit handling, so a change to one belongs in both.

It reads and writes no files.

## Cargo features

None.

## Testing

```bash
cargo test -p roko-mcp-github
```

The tests are unit tests in `src/lib.rs` and `src/main.rs`; none calls GitHub. `tools_list_declares_each_tools_hints`
pins each tool's annotations.

## Why it looks like this

- Each tool declares its MCP hints, because the sandbox and the effects policy read an undeclared hint as open
  world and destructive, which made every GitHub read an outbound effect (bug-c973f7, `7d4f86d06`).
- The server answers `ping` through the shared loop in roko-mcp-stdio (gap-23e02f).
- The library exposes the client so roko-cli calls GitHub without going through the MCP server or a second HTTP
  client (`5a819fa1c`).
