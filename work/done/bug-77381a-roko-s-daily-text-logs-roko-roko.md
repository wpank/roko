+++
id = "bug-77381a"
kind = "bug"
title = "roko's daily text logs (.roko/roko.log.<date>, serve-tui.log.<date>, chain-watcher.log.<date>) are never deleted, and serve's retention policies for roko.log and chain-watcher.log name files no code writes"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["roko-serve/retention"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "4f7b82cd8"
source = "tmp/refactor-2026-12-09/r4/audit/performance.md#PERF-05"
discovered_from = "audit:r4/performance.md PERF-05"
anchors = ["crates/roko-cli/src/main.rs::init_tracing", "crates/roko-serve/src/retention.rs::default_retention_policies"]
links = { depends_on = [], blocks = [], related = ["bug-7dc3ef"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qw 'fn a_day_log_keeps_only_its_newest_files' crates/roko-cli/src/file_log.rs && ! grep -q 'path: \"roko.log\"' crates/roko-serve/src/retention.rs && cargo test -p roko-cli --lib a_day_log_keeps_only_its_newest_files"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T20:10:39Z"
commit = "610d7c20c"
forced = false
evidence = "610d7c20c: roko_cli::file_log::DailyFileLog builds the daily appender with max_log_files(roko_core::layout::DAILY_LOG_FILES_KEPT = 14) on the first line logged, so opening a day file deletes the oldest beyond the newest 13 (at most 14 with the day own); serve chain watcher log is built with the same count and stops the watcher if its log cannot be opened. The dead retention policies for roko.log and chain-watcher.log went in fdadc1fef, RokoLayout::log_path here; roko doctor lists roko.old, chain-watcher.old and engrams.old (leftovers of the old .old rotation) as orphan files. Red first on the old binary: cli_fallback a_command_keeps_only_the_newest_daily_log_files found all 21 files (20 seeded old days and the day file); it passes now, with file_log unit test a_day_log_keeps_only_its_newest_files and doctor state_layout_audit_lists_orphan_files. Final run: roko-cli lib (3646 passed; the one failure is the known load flake bug-5c77d6 in run.rs), cli_fallback 29, doctor 8 passed; clippy and nightly fmt clean."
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
