+++
id = "bug-7dc3ef"
kind = "bug"
title = "A read-only view writes on a fresh day: roko's daily file log creates .roko/roko.log.<date> at startup for every command, roko plan status included"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["roko-cli/commands"]
created = 2026-11-13
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "4f7b82cd8"
source = "round v8 guide-v8's read-only check of roko-item10a on a clone"
discovered_from = "agent:guide-v8 (round v8)"
anchors = ["crates/roko-cli/src/main.rs::init_tracing"]
links = { depends_on = [], blocks = [], related = ["bug-399240", "bug-62760a"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn a_read_only_view_creates_no_day_log_file' crates/roko-cli/ && cargo test -p roko-cli a_read_only_view_creates_no_day_log_file"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T20:10:40Z"
commit = "610d7c20c"
forced = false
evidence = "610d7c20c: the CLI file log (roko_cli::file_log::DailyFileLog behind init_tracing) opens the day file, and creates a missing .roko private, on the first line logged, not at startup, and drops lines instead of panicking when it cannot open the file. Red first on the old binary: cli_fallback a_read_only_view_creates_no_day_log_file found roko.log.2026-12-30 after the views ran in a workspace without it; it passes now for roko status, plan list, show and learn all (file_log unit test a_log_nothing_is_written_to_creates_nothing too). A view that logs a line still opens the file to hold it: roko plan status with no run logs a warning on main, which work/r4-cli-status replaces with printed output. Filed bug-1f4ca6: a view in a directory without .roko still creates .roko/runtime/roko.lock through its shared workspace lock."
+++

## Problem

On a fresh day, a read-only view writes: guide-v8 saw `roko plan status` create an empty `.roko/roko.log.2026-11-13`
in its clone of Undertow's workspace, on the day's first run. roko's file logging opens the day's log file at
startup, for every command, the views included. A view must never write (bug-399240's rule). Here it's one empty
file, and on a live workspace serve has usually made the day's file already.

## Why it matters

Goal tooling, small. A view that creates files in the workspace breaks the read-only rule a person relies on, for
example when they inspect a copy, or a checkout they don't own.

## Where

roko-cli's tracing setup (the daily file appender), which every command runs.

## Plan

Let views (`plan status`, `status`, `diagnose`, `learn` views, `show`) log to the file only when it already exists,
or not at all. Check with a snapshot of a fresh workspace copy.

## Done when

A view run on a workspace without the day's log file leaves it without one.

2026-12-22 sweep (main 0fce7fe60): unchanged. init_tracing (main.rs:1282) builds rolling::daily for every command at main.rs:1329, so the day's .roko/roko.log.<date> is created at startup; it also creates a missing .roko directory first (main.rs:1324-1326), which a view on a workspace without .roko would write too.
