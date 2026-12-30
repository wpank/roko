+++
id = "bug-551c64"
kind = "bug"
title = "A Graph run's efficiency, gate-failure and helper-call rows, and ACP's efficiency rows, append to rotated .roko/learn logs without the log's lock or bug-950251's new line after a torn one"
status = "open"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["roko-cli/graph_task_dispatch", "roko-acp"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
source = "found while fixing bug-950251 (round 4, work/r4-io-dreams, 2026-12-30)"
discovered_from = "item:bug-950251"
anchors = ["crates/roko-cli/src/graph_task_dispatch/tui_forward.rs::append_jsonl_line_async", "crates/roko-acp/src/bridge_events/cost.rs::emit_acp_efficiency_event"]
links = { depends_on = [], blocks = [], related = ["bug-950251", "bug-cc81ce", "bug-399240"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -qw 'fn append_jsonl_line_async' crates/roko-cli/src/graph_task_dispatch/tui_forward.rs && grep -rqw 'fn a_graph_efficiency_row_appends_under_the_log_lock' crates/roko-cli/src && cargo test -p roko-cli --lib a_graph_efficiency_row_appends_under_the_log_lock"
+++

## Problem

A Graph run appends its efficiency rows, verify gate-failure records and helper-call rows through a hand-rolled
appender, `graph_task_dispatch/tui_forward.rs::append_jsonl_line_async`, and ACP appends its efficiency rows through
the unlocked `roko_core::io::append_jsonl_line`. Their files, `.roko/learn/efficiency.jsonl` and
`.roko/learn/gate-failures.jsonl`, are rotated logs (`roko_fs::log_rotation::rotatable_jsonl_paths` lists every live
`.roko/learn/*.jsonl`), and every other writer of them appends under the log's lock
(`roko_fs::log_rotation::append_jsonl_line_sync`: roko-cli `runner::persist::append_jsonl` for gate failures; the
efficiency migration `roko_learn::efficiency::null_ambiguous_gate_failed_entries` holds the lock while it rewrites).
So:

- a row appended while a rotation renames the log lands in the archive generation (what bug-cc81ce fixed for
  `costs.jsonl`);
- a row appended while `null_ambiguous_gate_failed_entries` rewrites `efficiency.jsonl` is lost when the rewrite
  replaces the file;
- the hand-rolled appender writes straight after a torn last line, so the row is glued onto it and readers drop both
  (bug-950251 fixed this in `roko_core::io` and `roko_fs::log_rotation`, which this appender does not use).

## Why it matters

Goal tooling: the efficiency log feeds routing and the learn views, and the gate-failure log feeds failure patterns.
A crash or a rotation should cost at most the row it tore. Related: bug-950251, bug-cc81ce, bug-399240.

## Where

- `crates/roko-cli/src/graph_task_dispatch/tui_forward.rs::append_jsonl_line_async`, called from
  `feedback.rs` (efficiency rows), `verification.rs` (gate-failure records) and `helper_calls.rs` (helper-call rows).
  Its `append_jsonl_line` beside it is dead (`#[allow(dead_code)]`).
- `crates/roko-acp/src/bridge_events/cost.rs::emit_acp_efficiency_event`.

## Current state

Found while fixing bug-950251 (round 4, work/r4-io-dreams, 2026-12-30). Both appenders redact secrets the way the
locked appender does (`scrub_secrets_in_jsonl`), so moving them loses nothing.

## Plan

1. Append these rows with `roko_fs::log_rotation::append_jsonl_line_sync` (on the blocking pool, as
   `append_jsonl_line_async` does now), and delete `append_jsonl_line_async` and the dead `append_jsonl_line`.
2. Point ACP's efficiency row at the same appender.
3. A test that an efficiency row appended through the Graph path after a torn last line reads, and one that the
   append waits for the log's lock.

## Done when

No writer of a rotated `.roko/learn` log appends without its lock, and the `[[verify]]` passes.
