+++
id = "bug-c86059"
kind = "bug"
title = "No writer of .roko/signals.jsonl takes the rotated log's lock, and FileSubstrate keeps one append handle across rotations, so a serve's signals land in the archive after a rotation"
status = "open"
triage = "unverified"
severity = "p3"
goal = "tooling"
size = "M"
subsystem = ["roko-cli/tui"]
created = 2026-12-30
updated = 2026-12-30
source = "audit of unlocked JSONL appenders while fixing bug-551c64 (round 4 wave 3, work/r4-flake-logs, 2026-12-30)"
discovered_from = "item:bug-551c64"
anchors = ["crates/roko-fs/src/file_substrate.rs::FileSubstrate::put_batch", "crates/roko-dreams/src/cycle.rs::DreamCycle::emit_success_rate_regression", "crates/roko-dreams/src/cycle.rs::DreamCycle::emit_cfactor_regression", "crates/roko-cli/src/tui/app/actions/prompt.rs"]
links = { depends_on = [], blocks = [], related = ["bug-551c64", "bug-3b3a6f", "bug-cc81ce"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn a_signal_put_after_a_rotation_lands_in_the_live_log' crates/roko-fs/src && cargo test -p roko-fs --lib a_signal_put_after_a_rotation_lands_in_the_live_log"
+++

## Problem

`.roko/signals.jsonl` is a rotated log (`roko_fs::log_rotation::rotatable_jsonl_paths` lists it; rotation renames it
under `<log>.jsonl.lock`), but none of its writers takes that lock:

- `crates/roko-fs/src/file_substrate.rs::FileSubstrate` opens one append handle in `open` (and again in `compact`) and
  keeps it for its lifetime; `put_batch`, `put_if_absent` (`Store::put`) and `replace_existing` write through it. Once
  a rotation renames the file, every later signal of that `roko serve` is written into the archive, not the live log.
  `compact` also replaces the live file without the lock.
- `crates/roko-dreams/src/cycle.rs::DreamCycle::emit_success_rate_regression` and `emit_cfactor_regression` append
  with a raw `OpenOptions` and a `BufWriter`, bypassing the substrate.
- `crates/roko-cli/src/tui/app/actions/prompt.rs` (the confirm action) appends a signal row with `append_jsonl_rows` on
  a file it opened itself.

## Why it matters

`roko status` and `roko replay` read the signal log; a serve whose signals go to an archive after a rotation shows
stale state until it restarts. Related: bug-551c64 (the `.roko/learn` appenders), bug-cc81ce.

## Where

The functions above; the locked appender is `roko_fs::log_rotation::append_jsonl_line_sync`.

## Current state

Found by an audit of unlocked appenders while fixing bug-551c64 (round 4 wave 3, work/r4-flake-logs, 2026-12-30).
The substrate's held handle is the design problem: a fix appends each batch under the lock, reopening the live path
(or checking it is still the file the handle has open), rather than keeping one handle.

## Plan

1. `FileSubstrate`: append each write under `lock_jsonl` to the live path, and run `compact`'s replacement under it.
2. The dreams cycle and the TUI confirm append through `append_jsonl_line_sync`, or through the substrate.
3. A test that a signal put after a rotation lands in the live log.

## Done when

Every writer of `.roko/signals.jsonl` appends under its lock, and a signal put after a rotation reads from the live
log.
