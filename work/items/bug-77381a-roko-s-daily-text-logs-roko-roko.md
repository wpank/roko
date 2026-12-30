+++
id = "bug-77381a"
kind = "bug"
title = "roko's daily text logs (.roko/roko.log.<date>, serve-tui.log.<date>, chain-watcher.log.<date>) are never deleted, and serve's retention policies for roko.log and chain-watcher.log name files no code writes"
status = "open"
triage = "unverified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["roko-serve/retention"]
created = 2026-12-30
updated = 2026-12-30
source = "tmp/refactor-2026-12-09/r4/audit/performance.md#PERF-05"
discovered_from = "audit:r4/performance.md PERF-05"
anchors = ["crates/roko-cli/src/main.rs::init_tracing", "crates/roko-serve/src/retention.rs::default_retention_policies"]
links = { depends_on = [], blocks = [], related = ["bug-7dc3ef"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qw 'fn a_day_log_keeps_only_its_newest_files' crates/roko-cli/src/file_log.rs && ! grep -q 'path: \"roko.log\"' crates/roko-serve/src/retention.rs && cargo test -p roko-cli --lib a_day_log_keeps_only_its_newest_files"
+++

## Problem

roko's text logs are daily files under `.roko/`: the CLI's tracing writes `roko.log.<date>` (a terminal UI
`serve-tui.log.<date>`, `crates/roko-cli/src/main.rs` `init_tracing`) and serve relays its chain watcher's
output into `chain-watcher.log.<date>` (`crates/roko-serve/src/lib.rs`). Both appenders are built with
`tracing_appender::rolling::daily` and no `max_log_files`, so nothing ever deletes a day's file: the audit
found 140 dated `roko.log.*` files, about 150 MB, in one workspace. Serve's retention has policies for
`.roko/roko.log` and `.roko/chain-watcher.log`, which no code writes, so they never act and suggest the logs
are rotated. `RokoLayout::log_path()` names the same `.roko/roko.log` and nothing calls it. The leftovers of
that retention's older `.old` renames (`roko.old`, `chain-watcher.old`, `engrams.old`) are read and deleted
by nothing.

## Why it matters

Unbounded disk use in every workspace roko runs in (Hermes starts serve per project). Audit finding PERF-05
(`tmp/refactor-2026-12-09/r4/audit/performance.md`, p3). bug-7dc3ef is the same appender creating the day's
file at startup for a read-only view; fixed together.

## Where

`crates/roko-cli/src/main.rs::init_tracing`, the chain watcher relay in `crates/roko-serve/src/lib.rs`,
`crates/roko-serve/src/retention.rs::default_retention_policies`, `crates/roko-core/src/layout.rs`.

## Plan

Build each daily appender with `max_log_files` (tracing-appender deletes the oldest when it opens a day's
file), one count for all of them in `roko_core::layout`; delete the dead `roko.log` and `chain-watcher.log`
policies and `RokoLayout::log_path`; `roko doctor` lists the `.old` leftovers as orphan files.

## Done when

The `[[verify]]` passes: a day's log opened beside more old files than the count keeps leaves only the
newest, and no retention policy names `roko.log`.
