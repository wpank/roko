+++
id = "find-5ea0aa"
kind = "finding"
title = "runner/output_sink.rs and inline_output.rs (about 2,600 lines): four of five output sinks, the RunOutputSink trait and the summary structs had no caller; only format_dashboard_event was live"
status = "done"
triage = "verified"
severity = "p2"
goal = "tooling"
size = "M"
subsystem = ["roko-cli/runner"]
created = 2026-12-09
updated = 2026-12-09
last_verified = 2026-12-09
last_verified_rev = "be05d29e0"
source = "audit cli-runner RUN-02 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RC2 (runner)"
anchors = ["crates/roko-cli/src/runner/event_format.rs::format_dashboard_event", "crates/roko-cli/src/runner/sse_stream.rs"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test ! -e crates/roko-cli/src/runner/output_sink.rs && test ! -e crates/roko-cli/src/runner/inline_output.rs && ! grep -rq 'output_sink::' crates/roko-cli/src && grep -qw 'fn format_event_plan_started' crates/roko-cli/src/runner/event_format.rs && cargo test -p roko-cli --lib runner::event_format"

[closed]
at = 2026-12-09
at_ts = "2026-12-09T21:12:45Z"
commit = "be05d29e0"
by = "commit trailer"
executor = "claude-agent"
forced = false
evidence = "be05d29e0 on work/refactor-runner. runner/output_sink.rs (RunOutputSink, the summary structs, StderrSink, FormattedStderrSink, FanOutSink, NoopSink, AcpProgressSink) and runner/inline_output.rs are deleted with their tests; format_dashboard_event and truncate_chars moved with their tests to runner/event_format.rs, called by sse_stream.rs; RunConfig.output_sink removed. format_truncated_lines, which the audit called live, had only FormattedStderrSink as caller and went with it. roko-cli lib runner::event_format (8) and runner::sse_stream pass, roko-cli --test default_engine 2 passed; clippy -p roko-cli --no-deps -D warnings clean; gap-e1fdb3 speclint verify still passes."
+++

## Problem

`crates/roko-cli/src/runner/output_sink.rs` (2,273 lines) held the `RunOutputSink` trait, the summary structs
(`GateResultSummary`, `TokenUsage`, `PlanCompleteSummary`, `TaskCostSummary`, `RunCompleteSummary`) and five sinks
(`StderrSink`, `FormattedStderrSink`, `FanOutSink`, `NoopSink`, `AcpProgressSink`); `runner/inline_output.rs`
(331 lines) belonged to `StderrSink`. Their callers went with the Runner-v2 loop and `725f21e05`; `RunConfig.output_sink`
was set to `NoopSink` and never read. Only `format_dashboard_event` was live, through `sse_stream.rs` (`roko show`'s
follow mode). Commits kept editing the file because each new `DashboardEvent` got a line in
`format_dashboard_event` and in the dead sinks.

## Why it matters

Every new hub event was formatted in up to three places, two unreachable; readers took the sinks for how a plan
run prints.

## Where

- `crates/roko-cli/src/runner/event_format.rs::format_dashboard_event` (the one live formatter, with its tests)
- `crates/roko-cli/src/runner/sse_stream.rs` (its caller)
- `crates/roko-cli/src/runner/types.rs::RunConfig` (`output_sink` field removed)

## Current state

Fixed on work/refactor-runner: output_sink.rs and inline_output.rs are deleted, `format_dashboard_event` and its
`truncate_chars` helper moved with their tests to `runner/event_format.rs`, and `RunConfig.output_sink` is gone.
RUN-01's ACP progress lines come from `graph_execution/acp_progress.rs` now.

## Plan

Delete the sinks once RUN-01 has its producer; move the live formatter.

## Done when

The verify passes: the files are gone and the formatter's tests pass from their new module.

## Notes

- The audit also called `format_truncated_lines` live; it was used only by `FormattedStderrSink`, so it went with it.
- Source: tmp/refactor-2026-12-09/audit/cli-runner.md, RUN-02.
