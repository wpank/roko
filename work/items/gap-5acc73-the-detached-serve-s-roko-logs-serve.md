+++
id = "gap-5acc73"
kind = "gap"
title = "The detached serve's .roko/logs/serve.log and the dashboard's .roko/logs/tui.log grow for good: each writer holds its log open, so they need rotating where they are opened"
status = "open"
triage = "unverified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["roko-cli/serve_lifecycle"]
created = 2026-12-31
updated = 2026-12-31
source = "gap-e35f2b (round 4 wave 3) problem list; audit r4/performance.md PERF-12"
discovered_from = "agent:r4-retention-table (gap-e35f2b)"
anchors = ["crates/roko-cli/src/serve_lifecycle.rs::detach", "crates/roko-cli/src/tui/app/mod.rs::tui_log_dispatch"]
links = { depends_on = [], blocks = [], related = ["gap-e35f2b"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn serve_log_rotates_before_a_new_detached_serve' crates/roko-cli/src/ && cargo test -p roko-cli --lib serve_log_rotates_before_a_new_detached_serve"
+++

## Problem

Two text logs outside the daily ones grow for good, and the retention table (`crates/roko-fs/src/retention.rs`,
gap-e35f2b) cannot bound them from outside their writers:

- `.roko/logs/serve.log`: every `roko serve --detach` appends the serve's output to it
  (`crates/roko-cli/src/serve_lifecycle.rs`, `detach`, `spawn_serve`); the detached serve holds it open for its
  whole life, so a rename leaves it writing to the renamed file and a truncation races its writes. `detach` reads
  its tail from the size it had before the spawn to quote a failed start.
- `.roko/logs/tui.log`: the dashboard opens it with append for its tracing writer
  (`crates/roko-cli/src/tui/app/mod.rs`, `tui_log_dispatch`, `RokoLayout::tui_log`) and holds it while it runs.

## Why it matters

Audit PERF-12: a project whose serve Hermes starts and stops keeps every start's output, forever.

## Plan

Rotate each where it is opened, before its writer holds it: `detach` renames `serve.log` to `serve.log.1` (one
previous generation kept) when it is over a size and no serve of the workspace runs, before it spawns the new one;
the dashboard does the same for `tui.log` before it opens it. `detach` keeps quoting the new file's tail.

## Done when

A test fills each log past the size and shows the next open starts a new file and keeps one previous generation.
