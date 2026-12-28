+++
id = "bug-b41bbd"
kind = "bug"
title = "Daemon IPC reads one read() of at most 4 KiB with no timeout per connection: a request split across reads fails as invalid JSON, a longer one is cut, and a client that sends nothing holds its task forever"
status = "done"
triage = "verified"
severity = "p3"
goal = "core"
size = "S"
subsystem = ["roko-cli/daemon"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "4ffb0e913"
source = "audit async-concurrency ASYNC-11 (refactor round 3, 2026-12-22)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/async-concurrency.md#ASYNC-11"
anchors = ["crates/roko-cli/src/daemon.rs::handle_ipc_command", "crates/roko-cli/src/daemon.rs::start_ipc_server"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn daemon_ipc_reads_a_request_sent_in_pieces' crates/roko-cli/src && grep -rqw 'fn daemon_ipc_refuses_a_request_too_long' crates/roko-cli/src && grep -rqw 'fn daemon_ipc_drops_a_client_that_sends_nothing' crates/roko-cli/src && cargo test -p roko-cli --lib daemon_ipc_"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T18:08:41Z"
commit = "4ffb0e913"
forced = false
evidence = "4ffb0e913: read_ipc_request reads one request line up to a newline or the client end of its side, however many reads it takes, at most MAX_IPC_REQUEST_BYTES (64 KiB) within IPC_REQUEST_TIMEOUT (5 s); a longer request gets a failure reply that says so and a silent client ends with an error once the time passes; JSON and legacy plain-text commands parse as before; handle_ipc_command takes any AsyncRead + AsyncWrite stream. Red first on the old single 4 KiB read: daemon_ipc_reads_a_request_sent_in_pieces (invalid JSON command, EOF at column 7), daemon_ipc_refuses_a_request_too_long (cut at column 4096) and daemon_ipc_drops_a_client_that_sends_nothing (still waiting after 10 s) failed. Green: all three, plus daemon_status_reads_the_ipc_status_reply and daemon_reload_reads_the_ipc_reload_reply over the real socket; rcargo test -p roko-cli --lib (daemon serve tui state_hub dispatch::provider): 913 passed, 0 failed."
+++

## Problem

The daemon's IPC server (`crates/roko-cli/src/daemon.rs`) reads each request with one `stream.read()` of at most
4 KiB and no timeout, in a task spawned per connection:

- a request that reaches the socket in more than one read is parsed cut short and answered `invalid JSON command`;
- a request longer than 4 KiB is cut at 4 KiB the same way;
- a client that connects and sends nothing holds its task forever.

## Why it matters

`roko daemon status`, `stop` and `reload` can fail for no reason a person can see, and any local process of the
same user can pile up tasks in the daemon.

## Where

`crates/roko-cli/src/daemon.rs`: `handle_ipc_command` (the read), `start_ipc_server` (a task per connection),
`parse_ipc_request` (JSON or the legacy plain-text commands). The clients (`daemon_stop`, `daemon_reload`,
`ipc_status`) write their command, shut their side down and read the reply.

## Current state

Audit finding ASYNC-11 (`tmp/refactor-2026-12-09/r3/audit/async-concurrency.md`, p3), re-checked against
6cc95ee07: one `read` into a 4096-byte buffer.

## Plan

Read the request as one line: up to a newline or the client's end of stream, whichever comes first, at most
64 KiB, within 5 seconds. A longer request or a silent client gets a failure reply and its connection closes.
JSON commands and the legacy plain-text ones parse as before.

## Done when

The verify passes: a command sent in two pieces is answered, a request over 64 KiB is refused as too long, and a
client that sends nothing is dropped once the timeout passes.
