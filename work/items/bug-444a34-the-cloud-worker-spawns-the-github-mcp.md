+++
id = "bug-444a34"
kind = "bug"
title = "The cloud worker spawns the GitHub MCP server without the job's GitHub token (the default credential scrub strips GITHUB_TOKEN and nothing passes the job's), so github.create_pr cannot open the pull request"
status = "open"
triage = "verified"
severity = "p2"
size = "S"
subsystem = ["roko-cli/worker"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
source = "found while fixing SR2-01 (refactor round 3, 2026-12-28)"
discovered_from = "bug-343df3"
anchors = ["crates/roko-cli/src/worker/cloud.rs::github_create_pr", "crates/roko-agent/src/mcp/client.rs::StdioTransport::spawn_with_env"]
links = { depends_on = [], blocks = [], related = ["bug-343df3"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qw 'fn the_pr_server_gets_the_job_s_token' crates/roko-cli/src/worker/cloud.rs && cargo test -p roko-cli --lib the_pr_server_gets_the_job_s_token"
+++

## Problem

The cloud worker opens its pull request through the GitHub MCP server (`github_create_pr` in
`crates/roko-cli/src/worker/cloud.rs`), which it spawns with `StdioTransport::spawn(command, args)`: no
environment overlay. `StdioTransport::spawn` applies the default `CredentialScrub` to the server's inherited
environment, which strips every secret-named variable, `GITHUB_TOKEN` included, and the job's own token (the task's
`github_token` or the worker's `ROKO_WORKER_GITHUB_TOKEN`) is never handed to it. `roko-mcp-github` reads
`GITHUB_TOKEN` from its environment (`crates/roko-mcp-github/src/lib.rs::GitHubClient::from_env`,
`main.rs` near "GITHUB_TOKEN is not set"), so `github.create_pr` fails after the branch was pushed, and the task
reports failure with no pull request.

## Why it matters

The cloud `code-implementer` flow never ends in the pull request it exists to open; the push succeeds and the job
is reported failed. Found while fixing SR2-01 (the worker's auth), not fixed there.

## Where

- `crates/roko-cli/src/worker/cloud.rs::github_create_pr`: the spawn.
- `crates/roko-agent/src/mcp/client.rs::StdioTransport::spawn_with_env`: the overlay the job's token should go in
  (`{"GITHUB_TOKEN": <the job's token>}`), which always reaches the server.

## Current state

Not reproduced live (it needs a push to GitHub); read from the code at the SR2-01 branch, and shown red on
2026-12-28 with a stand-in server: it got no `GITHUB_TOKEN`.

Fixed on branch `work/r3-worker-followups`:

1. `github_create_pr` spawns the server with `StdioTransport::spawn_with_env(command, args,
   {"GITHUB_TOKEN": <the job's token>})`: the overlay always reaches the server, past the scrub that strips every
   credential it would inherit. The token is in no argument and no file.
2. The overlay reads a `${NAME}` value as the worker's own variable `NAME` (`mcp::client::resolve_env_value`), so a
   task's `github_token` must be a GitHub token's characters (letters, digits, `_`, `.`, `-`), refused otherwise
   while the task is parsed; the refusal names the param, not the value.
3. An error the server sends back reaches the task's result with the token masked (`***`), as a git error does.

## Plan

Done as above, red first.

## Done when

`the_pr_server_gets_the_job_s_token` (new, in `worker::cloud::tests`) passes, and the `[[verify]]` with it.

## Notes

Keep the token out of the server's arguments (`ps` shows them) and out of any file.
