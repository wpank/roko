+++
id = "bug-c08a48"
kind = "bug"
title = "An agent sidecar serve supervises hangs once about 64 KiB of its output piles up: ProcessSupervisor::spawn pipes the child's stdout and stderr and nothing reads them, so its next write blocks forever while serve still counts it as running"
status = "done"
triage = "verified"
severity = "p1"
goal = "core"
size = "S"
subsystem = ["roko-runtime/process", "roko-serve/agents"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "1a5f75acb"
source = "audit async-concurrency ASYNC-05 (refactor round 3, 2026-12-22)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/async-concurrency.md#ASYNC-05"
anchors = ["crates/roko-runtime/src/process.rs::ProcessSupervisor::spawn", "crates/roko-runtime/src/process.rs::SpawnConfig", "crates/roko-runtime/src/process/output.rs::drain", "crates/roko-serve/src/routes/agents.rs::start_agent"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn a_child_writing_more_than_a_pipe_holds_is_not_blocked' crates/roko-runtime/tests && grep -rqw 'fn a_childs_output_is_kept_in_bounded_logs' crates/roko-runtime/tests && grep -q 'output_dir: Some(state.layout.agent_log_dir' crates/roko-serve/src/routes/agents.rs && cargo test -p roko-runtime --test process_supervisor child"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T14:06:26Z"
commit = "1a5f75acb"
forced = false
evidence = "1a5f75acb: ProcessSupervisor::spawn closes the stdin of each child and sends its stdout and stderr to SpawnConfig::output_dir, drained by one task per stream into stdout.log and stderr.log (process/output.rs), each keeping the newest 1 MiB (OUTPUT_LOG_MAX_BYTES) and rolling over once to <log>.1; a new start keeps the last start logs in <log>.1; with no directory the output is discarded. Nothing is ever left in a pipe nobody reads. A file and not serve tracing, because the sidecar already writes its own tracing to the workspace log and roko agent start keeps sidecar output in the same .roko/runtime/agents/<id>/ files that roko agent status points to. POST /api/agents/{id}/start names that directory; the uncalled take_stdout, take_stderr and take_stdin are gone. Red first on the base supervisor: process_supervisor::a_child_writing_more_than_a_pipe_holds_is_not_blocked timed out, the child blocked on its full pipe. Green: that test and a_childs_output_is_kept_in_bounded_logs (the verify). rcargo test -p roko-runtime -p roko-core -p roko-serve -p roko-cli --no-fail-fast: roko-runtime lib 130 passed, process_supervisor 10 of 10, roko-serve lib 952 passed, every integration test binary passed; clippy on the four crates --no-deps -D warnings and nightly fmt clean; the Hermes plugin contract tests passed 8 of 8 against this build."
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
