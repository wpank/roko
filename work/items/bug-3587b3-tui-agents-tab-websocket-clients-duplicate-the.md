+++
id = "bug-3587b3"
kind = "bug"
title = "TUI Agents-tab websocket clients duplicate the hub's agent output, dial a hard-coded serve port, and never connect under plan run --tui"
status = "open"
triage = "verified"
severity = "p2"
goal = "core"
size = "M"
subsystem = ["roko-cli/tui"]
created = 2026-12-09
updated = 2026-12-10
last_verified = 2026-12-10
source = "audit cli-tui TUI-09 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RD3 (tui)"
anchors = ["crates/roko-cli/src/tui/app/channels.rs::App::sync_agent_stream_clients", "crates/roko-cli/src/tui/ws_client.rs::AgentStreamClient"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = ["gap-aabeff"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rq 'agent_stream_clients' crates/roko-cli/src && cargo test -p roko-cli --lib tui::app"
+++

## Problem

On the Agents tab, `sync_agent_stream_clients` opens one websocket per agent (`AgentStreamClient`, ws_client.rs) to
`ROKO_SERVE_URL` / `ROKO_SERVER_URL` / `DEFAULT_SERVE_URL` (127.0.0.1:6677); each subscribes to all agent output and
filters by id client-side (N agents, N copies of all output). The chunks go into the same `agent_output_history`
that the hub path already fills (`drain_state_events` -> `AgentOutput` -> `ingest_agent_output`), so a session whose
hub mirrors that serve shows each line twice. The URL ignores the serve registry (`roko serve --detach` takes an OS
port when 6677 is busy), so it can attach to another project's serve. `AgentStreamClient::connect` returns `None`
without a Tokio runtime, and `plan run --tui` runs the App on a plain thread, so there it never connects, and
`sync_agent_stream_clients` retries `connect` for every agent on every drain.

## Why it matters

Duplicated or foreign transcript lines, futile per-frame reconnect work, and a second transport for data the hub
carries (gap-aabeff wants one typed transcript model). Audit finding TUI-09 (tmp/refactor-2026-12-09/audit/cli-tui.md).

## Where

`crates/roko-cli/src/tui/app/channels.rs::App::sync_agent_stream_clients` (and `drain_agent_stream_clients`,
`clear_agent_stream_clients`), `crates/roko-cli/src/tui/app/mod.rs` (`agent_stream_clients`,
`agent_stream_server_url`, `agent_stream_auth_token`, `resolve_agent_stream_*`), `crates/roko-cli/src/tui/ws_client.rs`.

## Current state

Unchanged.

## Plan

Delete the Agents-tab websocket path and its fields; the hub delivers `AgentOutput` in both standalone (log follow,
bug-89117a) and connected modes. Keep `ws_client.rs` only if `inline/agent_events.rs::connect_direct` (the per-agent
sidecar) still needs it, and move it next to that caller. The topology fetch uses `agent_stream_server_url` too: give
it the serve registry's URL for the workdir instead of the env/default chain.

## Done when

The verify passes; a test feeds one `AgentOutput` through the hub and finds one record in `agent_output_history`.

## Notes

If someone runs `roko dashboard` against a serve-owned workspace without `hub.sock`, Agents output then depends on
the hub IPC (gap-6533bf made that the default path).
