# roko-mcp-stdio

The JSON-RPC 2.0 framing that roko's MCP servers share: one request or response per line on stdin and stdout.

## What it is

A small library, layer 2, with no roko dependencies. Three crates use it:

- roko-mcp-code and roko-mcp-github run their whole server loop on `serve_stdio`;
- roko-serve takes only its types and `MCP_PROTOCOL_VERSION` for its HTTP MCP endpoint (`POST /mcp`,
  `crates/roko-serve/src/routes/mcp.rs`), which carries the same JSON-RPC messages over HTTP.

## Main types and functions

All in `src/lib.rs`:

- `serve_stdio`: reads newline-delimited requests and writes one response line per request. It answers MCP `ping`
  itself, and passes every other method to the server's handler.
- `JsonRpcRequest` and `JsonRpcError`, with the spec's error codes (`PARSE_ERROR`, `INVALID_REQUEST`,
  `METHOD_NOT_FOUND`, `INTERNAL_ERROR`) and a constructor for each.
- `MCP_PROTOCOL_VERSION`: the protocol version every roko MCP server reports from `initialize`.

## Invariants and files

- A line that is not JSON gets a parse error with a null id, and a request that is not JSON-RPC 2.0 gets an
  invalid-request error. The loop keeps serving after either.
- A notification (a message without an `id`) gets no response line, even when the handler returns one.
- `ping` gets an empty result before any handler sees it, so every server built on the loop passes an editor's
  keep-alive probe.
- roko-agent's MCP client keeps its own copy of the version (`MCP_PROTOCOL_VERSION` in
  `crates/roko-agent/src/mcp/client.rs`). Change both together.

It reads and writes no files.

## Cargo features

None.

## Testing

```bash
cargo test -p roko-mcp-stdio
```

The unit tests in `src/lib.rs` drive `serve_stdio` with in-memory readers and writers.

## Why it looks like this

- One loop for every server, so the servers cannot drift apart on the wire (`fc90b74b6`).
- The loop answers `ping` so that no server has to (gap-23e02f, `66a844d4e`).
