+++
id = "bug-551c64"
kind = "bug"
title = "A Graph run's efficiency, gate-failure and helper-call rows, and ACP's efficiency rows, append to rotated .roko/learn logs without the log's lock or bug-950251's new line after a torn one"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["roko-cli/graph_task_dispatch", "roko-acp"]
created = 2026-12-30
updated = 2026-12-31
last_verified = 2026-12-31
last_verified_rev = "072c27367"
source = "found while fixing bug-950251 (round 4, work/r4-io-dreams, 2026-12-30)"
discovered_from = "item:bug-950251"
anchors = ["crates/roko-cli/src/graph_task_dispatch/tui_forward.rs::append_learn_row", "crates/roko-acp/src/bridge_events/cost.rs::emit_acp_efficiency_event"]
links = { depends_on = [], blocks = [], related = ["bug-950251", "bug-cc81ce", "bug-399240", "bug-3b3a6f", "bug-c86059"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -qw 'fn append_jsonl_line_async' crates/roko-cli/src/graph_task_dispatch/tui_forward.rs && grep -rqw 'fn a_graph_efficiency_row_appends_under_the_log_lock' crates/roko-cli/src && cargo test -p roko-cli --lib a_graph_efficiency_row_appends_under_the_log_lock"

[closed]
at = 2026-12-31
at_ts = "2026-12-30T23:57:42Z"
commit = "072c27367"
forced = false
evidence = "The Graph run efficiency, gate-failure and helper-call rows (graph_task_dispatch/tui_forward.rs append_learn_row, called from feedback.rs, verification.rs, helper_calls.rs) and ACP efficiency rows (roko-acp bridge_events/cost.rs emit_acp_efficiency_event) now append through roko_fs::log_rotation::append_jsonl_line_sync: under the rotated log lock, with the torn-line rule, redaction and a sync; append_jsonl_line_async and its dead sync twin are deleted, rows_appended_at_once_stay_whole now covers append_learn_row. Red first: a_graph_efficiency_row_appends_under_the_log_lock and acp_efficiency_rows_append_under_the_log_lock hold the lock over a torn row; on main both rows reached the log under the lock, the Graph one glued onto the torn bytes; both pass now. Verify passes (rcargo); roko-acp all pass; roko-cli --tests 4418 passed 0 failed; clippy -D warnings and nightly fmt clean. The other unlocked writers of rotated logs are filed as bug-3b3a6f (.roko/learn) and bug-c86059 (signals.jsonl)."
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

The writers this item names, the Graph run's efficiency, gate-failure and helper-call rows and ACP's efficiency
rows, append under the log's lock with the torn-line rule, and the `[[verify]]` passes. The other writers of rotated
logs that take no lock are bug-3b3a6f's (`.roko/learn`) and bug-c86059's (`.roko/signals.jsonl`).

## Notes

- 2026-12-30 (work/r4-flake-logs): an audit of every unlocked JSONL appender found six more writers of rotated
  `.roko/learn` logs (serve's efficiency rows, judge calibration, hindsight adjustments, the homeostasis ledger,
  provider-model outcomes, run metrics: bug-3b3a6f) and the writers of `.roko/signals.jsonl`, whose `FileSubstrate`
  keeps one append handle across rotations (bug-c86059). This item's Done when, which said no writer of a rotated
  `.roko/learn` log appends without its lock, now covers the writers it names; those two items cover the rest.
- serve's retention rotates `learn/efficiency.jsonl` from 20 MiB (bug-a40f30), so the efficiency rows this item
  moves could reach an archive in practice, not only at the appenders' 100 MB.
