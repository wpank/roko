+++
id = "bug-3a9c64"
kind = "bug"
title = "StateHub::publish locks, appends to and every 500 events reads all of .roko/events.jsonl on tokio workers under its publish lock, so a roko process holding the log's lock stalls every serve task that publishes or opens /api/events"
status = "done"
triage = "verified"
severity = "p1"
goal = "visibility"
size = "M"
subsystem = ["roko-runtime/state_hub"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "9ad8635e2"
source = "audit async-concurrency ASYNC-02 (refactor round 3, 2026-12-22)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/async-concurrency.md#ASYNC-02"
anchors = ["crates/roko-runtime/src/state_hub.rs::StateHub::publish", "crates/roko-runtime/src/event_log.rs::EventLog", "crates/roko-runtime/src/state_hub.rs::StateHub::flush_event_log", "crates/roko-cli/src/serve_runtime.rs::run_plan_on_local_runtime"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn publish_returns_while_another_writer_holds_the_event_log_lock' crates/roko-runtime/src && cargo test -p roko-runtime --lib publish_returns_while_another_writer_holds_the_event_log_lock"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T14:00:42Z"
commit = "9ad8635e2"
forced = false
evidence = "9ad8635e2: StateHub publish paths (publish, publish_batch, the sender publish and publish_core_event, update_projection) serialize the line before the publish lock and only queue it under the lock (no file I/O under it); the new crates/roko-runtime/src/event_log.rs gives each log a writer thread fed by a queue bounded at 8 MiB (a line that does not fit behind others is dropped, counted and logged). The thread takes the same <log>.lock every writer takes, per batch, opens the file by path each time, redacts secrets, appends, and counts lines incrementally (only what was appended since its last count unless the file was replaced), reading the whole file only to compact it; line format, 50,000-line cap and half-cap compaction unchanged. StateHub::flush_event_log waits for queued lines; serve plan run (serve_runtime.rs run_plan_on_local_runtime) flushes before reading its gate results; the last handle waits up to 2 s on drop. Red first on 552af8dad with only the test added: state_hub::tests::publish_returns_while_another_writer_holds_the_event_log_lock failed with: publish returned while another writer held the event log lock: Timeout. Green: it passes (the publish and an /api/events subscribe return while the lock is held; the line lands after flush), with the event_log unit tests and every StateHub log test. rcargo test -p roko-runtime: lib 137 passed, 68 integration passed; -p roko-serve: lib 951 passed, 196 integration passed; -p roko-cli --lib state_hub tui graph_execution::event_log serve_runtime: 765 passed, 1 ignored; -p roko-cli --test hub_ipc run_serve_share tui_tabs tui_terminal_size: 41 passed; clippy -p roko-runtime -p roko-serve -p roko-cli --no-deps -D warnings clean; nightly fmt."
+++

## Problem

`StateHub::publish` (and `publish_batch`, `StateHubSender::publish`, `publish_core_event`, `update_projection`) held
the hub's process-wide `publish_lock` and, under it, appended the event to `.roko/events.jsonl` through
`EventLogWriter::append`: open the sibling `events.jsonl.lock`, a blocking `flock`, open the log by path, write,
flush; every 500 appends `compact_event_log_locked` read the whole log (up to 50,000 lines) to count its lines. Every
caller is async: serve's routes, the runtime event bridge and the graph run inside serve all publish from tokio
workers. While another roko process held the log's lock (a CLI `roko plan run` appending or rotating the same file),
each publisher parked a worker in `flock`, and `GET /api/events` connects (`subscribe_events_from`) and the SSE lag
resync (`cursor_snapshot`) waited behind the same mutex: a handful of publishers stalled every route, SSE keep-alive
and MCP call.

Red on 552af8dad: `state_hub::tests::publish_returns_while_another_writer_holds_the_event_log_lock` holds the lock
file from a second open (flock conflicts as another process's would) and publishes: "publish returned while another
writer held the event log's lock: Timeout" (2 s).

## Why it matters

Serve is the host every Hermes and portal client talks to; one slow disk or one other roko process holding the log's
lock turned into a serve-wide stall rather than a slow log. Audit ASYNC-02 (p1) of the round-3 async audit.

## Where

- `crates/roko-runtime/src/event_log.rs` (new): `EventLog`, one writer thread per log, fed by a byte-bounded queue.
- `crates/roko-runtime/src/state_hub.rs`: the publish paths queue the line (`log_line`, `queue_line`) and never do
  file I/O; `StateHub::flush_event_log` waits for the queued lines.
- `crates/roko-cli/src/serve_runtime.rs::run_plan_on_local_runtime`: flushes before it reads the log for the run's
  gate results.

## Current state

Fixed on `work/r3-event-hub`. Publishing serializes the line before taking the publish lock and queues it under the
lock (so the file keeps publish order); the log's thread takes the same `<log>.lock` every writer takes, per batch,
opens the file by path each time (a rotation between batches is never written into), redacts secrets, appends,
and counts the file's lines incrementally (reading only what was appended since its last count unless the file was
replaced), reading the whole file only to compact it. A queue holding more than 8 MiB drops lines, counted and
logged at powers of two. Dropping the last handle waits up to 2 s for the queued lines. The line format, the
scrubber, the 50,000-line cap and the half-cap compaction are unchanged.

## Plan

Done as above.

## Done when

`publish_returns_while_another_writer_holds_the_event_log_lock` passes: the publish returns at once while the lock
is held, an `/api/events` subscribe does too, and the line is in the file after `flush_event_log`.

## Notes

`.roko/events.jsonl` is read by other binaries: its format, the lock file and the compaction window are unchanged.
A reader in the same process that needs the lines published so far calls `StateHub::flush_event_log` first (serve's
plan run does, before it reads its gate results).
