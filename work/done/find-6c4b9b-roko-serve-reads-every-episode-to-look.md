+++
id = "find-6c4b9b"
kind = "finding"
title = "roko serve reads every episode to look at the last few: per unmatched incoming signal and every 15 minutes (performance audit PERF-09)"
status = "done"
triage = "verified"
severity = "p3"
goal = "visibility"
size = "S"
subsystem = ["roko-learn/episode_logger", "roko-serve/feedback", "roko-fs"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "cacf0aa23"
source = "audit performance PERF-09 (refactor round 4, 2026-12-30)"
discovered_from = "audit:tmp/refactor-2026-12-09/r4/audit/performance.md#PERF-09"
anchors = ["crates/roko-learn/src/episode_logger.rs::suggest_template_from_recent_episodes", "crates/roko-serve/src/feedback.rs::load_recent_episodes", "crates/roko-fs/src/jsonl_tail.rs::lines_newest_first"]
lane = "rust-cold"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -q 'fn the_newest_lines_of_a_long_log_read_only_its_last_block' crates/roko-fs/src/jsonl_tail.rs && grep -q 'fn read_since_reads_back_to_a_day_before_its_window' crates/roko-learn/src/episode_logger.rs && grep -q 'fn the_feedback_window_holds_last_week_s_episodes_with_actions' crates/roko-serve/src/feedback.rs && cargo test -p roko-fs --lib jsonl_tail && cargo test -p roko-learn --lib -- read_newest read_since suggest_template && cargo test -p roko-serve --lib the_feedback_window_holds_last_week_s_episodes_with_actions"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T19:18:58Z"
commit = "cacf0aa23"
forced = false
evidence = "roko_fs::jsonl_tail::lines_newest_first reads a JSONL log from its end in 64 KB blocks, then its rotated archives newest first; EpisodeLogger::read_newest and read_since read episodes through it; the template suggestion reads the 256 newest episodes and the feedback loop its 7-day window, read_since going on a day past it (cacf0aa23). 10,000 synthetic episodes, debug builds, old code vs new: on a 31 MB log the suggestion went from 148-157 ms to 3.6-6.2 ms and the feedback read from 52 ms to 8-17 ms; on a 118 MB log from 2.8 s to 157-169 ms and from 465 ms to 62-105 ms. The verify passes (jsonl_tail.rs, episode_logger.rs and serve feedback.rs tests); rcargo test -p roko-fs, -p roko-learn (lib 1105 and every integration test) and -p roko-serve pass; clippy -D warnings and nightly fmt clean. The suggestion now scores importance against the 256 newest episodes, as importance_tier does, instead of the whole log."
+++

## Problem

`roko serve` read every episode to look at the last few, twice:

- For each incoming signal no subscription matched, `dispatch.rs` asked
  `EpisodeLogger::suggest_template_from_recent_episodes`, which read the whole log and its rotated archives
  (`read_all_lossy`) to consider the 256 newest episodes of the last 30 days, and scored each candidate's importance
  against every episode in the log.
- Every 15 minutes the feedback loop (`load_recent_episodes` in `crates/roko-serve/src/feedback.rs`) read the whole
  log to keep the last 7 days' episodes that record an external action.

Serve's retention lets `episodes.jsonl` reach 10,000 entries or 50 MB. Measured with the old code (debug build,
10,000 synthetic episodes): on a 31 MB log shaped like the real one, 156-192 ms per suggestion and 52 ms per feedback
read; on a 118 MB log where every episode carries fingerprints, 2.8 s and 465 ms.

## Why it matters

Goal `visibility`: each unmatched signal (feeds, webhooks) cost time in proportion to the log's history, not to the
signal. Found by the round 4 performance audit (`tmp/refactor-2026-12-09/r4/audit/performance.md`, PERF-09).

## Where

- `crates/roko-learn/src/episode_logger.rs`: `EpisodeLogger::suggest_template_from_recent_episodes`.
- `crates/roko-serve/src/feedback.rs::load_recent_episodes`.

## Plan

1. `roko_fs::jsonl_tail::lines_newest_first` (`crates/roko-fs/src/jsonl_tail.rs`): a log's lines newest first, read
   backwards in 64 KB blocks from the live file, then from each rotated archive, newest first.
2. `EpisodeLogger::read_newest(path, count)` and `read_since(path, since)` read episodes from the log's end.
   `read_since` reads on past an episode older than its window, up to a day older (`OUT_OF_ORDER_HOURS`), because
   overlapping attempts append slightly out of timestamp order, and stops there.
3. The suggestion reads the 256 newest episodes: its candidates, as before, and the history their importance is
   scored against, which `importance_tier` and `prioritize_by_importance` already cap at the 256 newest
   (`IMPORTANCE_HISTORY_LIMIT`). The feedback loop reads its 7-day window with `read_since`.

## Done when

- The newest lines of a 10,000-line log cost one 64 KB block read.
- `read_newest` and `read_since` give the episodes a whole read would, in write order, across a rotation.
- The feedback loop keeps last week's episodes with actions, from the live log and its archive.
- The `[[verify]]` command passes.

## Notes

- Behaviour change, small: a suggestion's importance scores are computed against the 256 newest episodes instead of
  every episode in the log, the history the module's other importance readers already use. The candidates are the
  same.
- An episode appended more than a day out of timestamp order, before the window's start, is not seen by `read_since`.
- `EpisodeLogger::compact` and the episodes retention belong to r4-retention (PERF-10); this item touches only reads.
