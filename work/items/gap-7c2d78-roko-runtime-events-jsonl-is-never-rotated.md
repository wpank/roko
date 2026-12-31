+++
id = "gap-7c2d78"
kind = "gap"
title = ".roko/runtime-events.jsonl is never rotated: roko-runtime's JsonlLogger keeps one handle open, so neither it nor the retention table bounds the log serve appends every runtime event to"
status = "open"
triage = "unverified"
severity = "p3"
goal = "tooling"
size = "M"
subsystem = ["roko-runtime/jsonl_logger"]
created = 2026-12-31
updated = 2026-12-31
source = "gap-e35f2b (round 4 wave 3): its run-history retention covers runtime-events-by-run/, not the global log"
discovered_from = "agent:r4-retention-table (gap-e35f2b)"
anchors = ["crates/roko-runtime/src/jsonl_logger.rs", "crates/roko-serve/src/service_factory.rs"]
links = { depends_on = [], blocks = [], related = ["gap-e35f2b"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn the_runtime_event_log_rotates_and_keeps_every_event' crates/roko-runtime/src/ && cargo test -p roko-runtime --lib the_runtime_event_log_rotates_and_keeps_every_event"
+++

## Problem

`.roko/runtime-events.jsonl` is never rotated. roko serve appends every `RuntimeEvent` to it through roko-runtime's
`JsonlLogger` (`crates/roko-serve/src/service_factory.rs`, `JsonlLogger::from_roko_dir`), which keeps one buffered
handle open and a writer lease, and indexes each run's events under `.roko/runtime-events-by-run/`. Neither its
writer nor the retention table (`crates/roko-fs/src/retention.rs`, gap-e35f2b) rotates it: a rename would leave the
writer appending to the renamed file.

gap-e35f2b's table expires finished runs' indexes under `runtime-events-by-run/`, so a run's runtime events past
the window are left only in this global log, which `roko run-index repair` reads to rebuild indexes.

## Why it matters

Audit PERF-12: the log grows with every event serve's runtime publishes, in every served project.

## Plan

Have `JsonlLogger` rotate through `roko_fs::log_rotation` under the log's lock (reopening its handle after a
rotation, as `append_jsonl_line_sync` does per row), then give the log a Rotate entry in the retention table with
the archive age `roko run-index repair` needs.

## Done when

A test shows the logger rotates past the size, keeps every event across the rotation, and the retention table
expires its archives.
