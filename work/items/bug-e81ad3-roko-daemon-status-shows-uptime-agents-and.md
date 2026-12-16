+++
id = "bug-e81ad3"
kind = "bug"
title = "roko daemon status shows uptime, agents and subscriptions as n/a: it decodes the IPC reply's top level, which nests them under data"
status = "open"
triage = "unverified"
severity = "p3"
goal = "core"
size = "S"
subsystem = ["roko-cli/daemon"]
created = 2026-12-16
updated = 2026-12-16
source = "worker R2-12 (refactor round 2, 2026-12-16), daemon smoke run for find-018585"
discovered_from = "find-018585"
anchors = ["crates/roko-cli/src/daemon.rs::daemon_status", "crates/roko-cli/src/daemon.rs::dispatch_daemon_cmd"]
links = { depends_on = [], blocks = [], related = ["find-018585"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn daemon_status_reads_the_ipc_status_reply' crates/roko-cli/src/daemon.rs && cargo test -p roko-cli --lib daemon_status_reads_the_ipc_status_reply"
+++

## Problem

`roko daemon status` shows `uptime n/a`, `active agents n/a` and `subscriptions n/a` for a healthy daemon. It asks
the daemon's IPC socket for `status` and decodes the reply as `DaemonStatusResponse { active_agents, subscriptions,
uptime_secs }` at the top level, but the daemon answers with a `DaemonResponse { ok, command, data, error }` whose
`data` holds those fields (`dispatch_daemon_cmd`, `DaemonCmd::Status`). The decode fails and the table shows n/a.

## Why it matters

The daemon's own status command never shows what it is for: its uptime, agents and subscriptions.

## Where

`crates/roko-cli/src/daemon.rs`: `daemon_status` (the IPC read and `serde_json::from_slice::<DaemonStatusResponse>`),
`dispatch_daemon_cmd` (`DaemonCmd::Status`), `DaemonResponse`, `DaemonStatusResponse`.

## Current state

Seen by worker R2-12's daemon smoke run (refactor round 2, work/r2-chat, find-018585): before and after the daemon
was moved onto `serve_runtime::build_server`, the IPC path is unchanged.

## Plan

Decode the reply as `DaemonResponse` and read `data` as `DaemonStatusResponse` (or have the daemon's `status` reply
flatten them), with a test that sends `status` over a real socket pair.

## Done when

The verify passes and `roko daemon status` shows the uptime, agents and subscriptions of a running daemon.
