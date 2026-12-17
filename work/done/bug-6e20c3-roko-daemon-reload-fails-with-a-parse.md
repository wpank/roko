+++
id = "bug-6e20c3"
kind = "bug"
title = "roko daemon reload fails with a parse error against a running daemon: it decodes the IPC reply's top level, which nests the counts under data"
status = "done"
triage = "verified"
severity = "p3"
goal = "core"
size = "S"
subsystem = ["roko-cli/daemon"]
created = 2026-12-17
updated = 2026-12-17
last_verified = 2026-12-17
last_verified_rev = "4a53ec72b"
source = "worker R2-17 (refactor round 2, 2026-12-17), found beside bug-e81ad3"
discovered_from = "bug-e81ad3"
anchors = ["crates/roko-cli/src/daemon.rs::daemon_reload"]
links = { depends_on = [], blocks = [], related = ["bug-e81ad3"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn daemon_reload_reads_the_ipc_reload_reply' crates/roko-cli/src/daemon.rs && cargo test -p roko-cli --lib daemon_reload_reads_the_ipc_reload_reply"

[closed]
at = 2026-12-17
at_ts = "2026-12-17T11:47:11Z"
commit = "4a53ec72b"
by = "commit trailer"
executor = "unknown"
forced = false
evidence = "daemon_reload decodes the DaemonResponse envelope, returns the daemon error on a refusal and reads data as DaemonReloadCounts; daemon_reload_reads_the_ipc_reload_reply (red first: parse daemon reload response) reloads the real IPC server; rcargo test -p roko-cli --lib daemon:: 49 passed"
+++

## Problem

`roko daemon reload` fails against a running daemon with "parse daemon reload response". `daemon_reload` sends
`reload` over the daemon's IPC socket and decodes the reply as `DaemonReloadResponse { ok, command, subscriptions,
templates, loaded, warnings, error }` at its top level, but the daemon answers with a `DaemonResponse { ok, command,
data, error }` whose `data` holds `subscriptions`, `templates`, `loaded` and `warnings` (`dispatch_daemon_cmd`,
`DaemonCmd::Reload`). `subscriptions`, `templates` and `loaded` have no serde default, so every reply, a successful
one or a refusal, fails to decode.

## Why it matters

The daemon's reload command never reports a reload, and a refused one shows a parse error instead of the daemon's
reason. Same defect as bug-e81ad3 (`roko daemon status`).

## Where

`crates/roko-cli/src/daemon.rs`: `daemon_reload` (the IPC read and its decode), `dispatch_daemon_cmd`
(`DaemonCmd::Reload`), `DaemonReloadResponse`.

## Plan

Decode the reply as `DaemonResponse`, report its error when it is not ok, and read `data` as the reload's
counts; test against the daemon's real IPC server, as `daemon_status_reads_the_ipc_status_reply` does.

## Done when

The verify passes: `daemon_reload_reads_the_ipc_reload_reply` reloads a daemon over its socket.
