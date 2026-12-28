+++
id = "bug-c08a48"
kind = "bug"
title = "An agent sidecar serve supervises hangs once about 64 KiB of its output piles up: ProcessSupervisor::spawn pipes the child's stdout and stderr and nothing reads them, so its next write blocks forever while serve still counts it as running"
status = "open"
triage = "verified"
severity = "p1"
goal = "core"
size = "S"
subsystem = ["roko-runtime/process", "roko-serve/agents"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
source = "audit async-concurrency ASYNC-05 (refactor round 3, 2026-12-22)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/async-concurrency.md#ASYNC-05"
anchors = ["crates/roko-runtime/src/process.rs::ProcessSupervisor::spawn", "crates/roko-runtime/src/process.rs::SpawnConfig", "crates/roko-runtime/src/process/output.rs::drain", "crates/roko-serve/src/routes/agents.rs::start_agent"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn a_child_writing_more_than_a_pipe_holds_is_not_blocked' crates/roko-runtime/tests && grep -rqw 'fn a_childs_output_is_kept_in_bounded_logs' crates/roko-runtime/tests && grep -q 'output_dir: Some(state.layout.agent_log_dir' crates/roko-serve/src/routes/agents.rs && cargo test -p roko-runtime --test process_supervisor child"
+++

## Problem

`ProcessSupervisor::spawn` (roko-runtime) gave every child piped stdin, stdout and stderr, and nothing ever read the
output pipes or wrote stdin: `take_stdout`, `take_stderr` and `take_stdin` had no caller. Once a child writes about
64 KiB (macOS and Linux pipe buffers hold 16-64 KiB), its next write blocks forever. Its one production user is
serve's `POST /api/agents/{id}/start` (`crates/roko-serve/src/routes/agents.rs`), which runs `roko agent serve`
through it. A sidecar that writes to stderr (its tracing does under `ROKO_LOG`, `RUST_LOG` or `--verbose`, and a
serve started with one of them passes it on; panics and warnings do always) stops answering `/message`, `/stream`
and health once the pipe fills: tracing's writer is synchronous, so the worker that logged parks, and soon every
worker does. serve's supervisor still counts it as running, and nothing says why.

## Why it matters

A sidecar left running for a while hangs silently. Its output is also lost: nobody can read why a sidecar failed.

## Where

- `crates/roko-runtime/src/process.rs` (`ProcessSupervisor::spawn`, `SpawnConfig`): the child's stdio.
- `crates/roko-runtime/src/process/output.rs`: where the output goes.
- `crates/roko-serve/src/routes/agents.rs` (`start_agent`): the sidecar's `SpawnConfig`.

## Current state

Audit finding ASYNC-05 (`tmp/refactor-2026-12-09/r3/audit/async-concurrency.md`, p1), re-checked against 552af8dad:
`rg 'take_stdout\(\)|take_stderr\(\)' crates` finds no caller. Red first:
`process_supervisor::a_child_writing_more_than_a_pipe_holds_is_not_blocked` timed out (the child blocked on its
pipe after 64 KiB).

## Plan

Never leave a child's output in a pipe nobody reads. stdin is `Stdio::null()`. stdout and stderr go to
`SpawnConfig::output_dir` when the caller names one, drained by a task per stream into `stdout.log` and
`stderr.log` there, each bounded (`OUTPUT_LOG_MAX_BYTES`, rolled over once to `<log>.1`); with no directory they
are discarded. A file rather than tracing: the sidecar already writes its own tracing to the workspace log, so
forwarding its stderr to serve's tracing would write each line twice, and `roko agent start` keeps the output of
the sidecars it starts in the same two files under `.roko/runtime/agents/<id>/`, where `roko agent status` points.
serve's agent start names that directory. The unused `take_*` accessors go.

## Done when

The verify passes: a child that writes far more than a pipe holds to stdout and to stderr keeps running, and its
logs keep the newest output within the bound, across a restart.

## Notes

ASYNC-06 (exited children are never reaped) is a separate finding and is not touched here.
