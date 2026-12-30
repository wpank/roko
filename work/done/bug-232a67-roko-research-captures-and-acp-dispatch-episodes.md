+++
id = "bug-232a67"
kind = "bug"
title = "roko research captures and ACP dispatch episodes still record started_at equal to completed_at"
status = "done"
triage = "verified"
severity = "p2"
goal = "truth"
size = "S"
subsystem = ["roko-cli/research", "roko-acp/bridge_events"]
created = 2026-10-27
updated = 2026-12-29
last_verified = 2026-12-29
last_verified_rev = "1fa201da0"
source = "bug-41e2de worker, 2026-10-27"
discovered_from = "bug-41e2de"
anchors = ["crates/roko-cli/src/commands/research.rs::record_research_episode", "crates/roko-acp/src/bridge_events/cost.rs::append_acp_episode", "crates/roko-acp/src/bridge_events/prompt.rs:370"]
lane = "rust-cold"
links = { depends_on = [], blocks = [], related = ["bug-41e2de", "bug-bf7bb8"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn research_capture_episode_starts_before_it_completes' crates/roko-cli/ && cargo test -p roko-cli --bin roko research_capture_episode_starts_before_it_completes"

[[verify]]
command = "grep -rqw 'fn acp_episode_starts_before_it_completes' crates/roko-acp/ && cargo test -p roko-acp acp_episode_starts_before_it_completes"

[closed]
at = 2026-12-29
at_ts = "2026-12-28T23:11:57Z"
commit = "b482ce63e"
executor = "claude-agent"
forced = false
evidence = "b482ce63e: an ACP dispatch reads both clocks as it starts (DispatchStart) and append_acp_episode sets the episode timing with Episode::set_timing(start, elapsed_ms), so its acp-dispatch and acp-pipeline episodes no longer start as they complete; the research half came with a87c31719 and e81fd0b4d. Red first: acp_episode_starts_before_it_completes failed on the old writer (0 ms from start to end for a 27 ms dispatch) and passes. Both [[verify]] commands pass as written (the research one now runs its test in the roko bin, where it lives). rcargo test -p roko-acp: lib 234, integration 24, doc; clippy -D warnings clean."
+++

## Problem

Two more episode writers record an episode that starts and completes at the same instant although it lasted a
while: they build it with `Episode::new` (`crates/roko-learn/src/episode_logger.rs`), which sets
`started_at = completed_at = now`, and then set only `duration_secs`.

- `roko research` captures: the binary's own copy of the capture builder,
  `commands::util::build_capture_episode` (`crates/roko-cli/src/commands/util.rs`), reached through
  `commands::util::persist_capture_episode` from the eleven call sites in `crates/roko-cli/src/commands/research.rs`.
  It is a near-verbatim duplicate of `crate::agent_episode::build_capture_episode`, which bug-41e2de fixed: the lib
  builder now takes the clock read as the work began.
- ACP dispatches: `append_acp_episode` (`crates/roko-acp/src/bridge_events/cost.rs`) gets `dispatch_started: Instant`
  and writes only `duration_secs = elapsed`, so its `acp-dispatch` and `acp-pipeline-*` episodes start as they
  complete.

The main checkout's `.roko/episodes.jsonl` shows the pattern: 2 of 2 `acp-dispatch` rows have
`started_at == completed_at` with `duration_secs > 0`.

## Why it matters

Goal `truth`: S01 SC5 (P0-5 timings) says no episode row has equal start and end with a positive duration. bug-41e2de
fixed the run-level `workflow_complete` episode and the plan-authoring captures; these two writers still break the
rule, so latency figures and the self-model's timing features read zero-length episodes from them.

## Where

- `crates/roko-cli/src/commands/util.rs::build_capture_episode` and `::persist_capture_episode` (binary crate), called
  from `crates/roko-cli/src/commands/research.rs` (each call site has a `started = Instant::now()`).
- `crates/roko-acp/src/bridge_events/cost.rs::append_acp_episode`, called from `bridge_events/mod.rs` with the
  dispatch's `Instant`.
- The fix to copy: `Episode::set_timing(started_at, duration_ms)` (bug-41e2de) places an episode at the clock read as
  its work began and completes it `duration_ms` later.

## Current state

bug-41e2de threaded a real start (`Utc::now()` read beside the `Instant`) into `FeedbackEvent::WorkflowComplete`,
`agent_episode::build_capture_episode`, `agent_exec::persist_capture_episode(_distilled_by)` and plan generation.
The binary's duplicate builder and the ACP writer were left as they were.

## Plan

1. Research: drop the binary's duplicate builder and call `roko_cli::agent_episode::build_capture_episode` (or give
   `commands::util::persist_capture_episode` a `started_at`), reading `Utc::now()` beside each `started` in
   `research.rs`. Do not back-compute the start from the duration.
2. ACP: read `Utc::now()` where `dispatch_started` is taken and pass it to `append_acp_episode`, which calls
   `episode.set_timing(started_at, elapsed_ms)`.
3. Tests: `research_capture_episode_starts_before_it_completes` (roko-cli) and `acp_episode_starts_before_it_completes`
   (roko-acp): the episode's `completed_at - started_at` equals its duration and `started_at` is the start passed in.

## Done when

Both `[[verify]]` commands pass, and a `roko research` capture and an ACP dispatch write no episode with
`started_at == completed_at` and `duration_secs > 0`.

## Notes

Existing rows stay as written. Keep `Episode::new`'s signature.

2026-12-10 (refactor round, RE1, bug-bf7bb8, branch work/refactor-learn): the research half is fixed. The binary's
duplicate capture builder is deleted; research.rs reads `Utc::now()` beside each of its 8 timers and records through
`agent_exec::persist_capture_episode` via `record_research_episode`, and this item's first `[[verify]]` test,
`research_capture_episode_starts_before_it_completes`, exists and passes. The ACP half (`append_acp_episode` in
roko-acp's `bridge_events/cost.rs`) is unchanged and is what keeps this item open.

2026-12-22 sweep (HEAD 0fce7fe60): the research half is fixed (a87c31719, e81fd0b4d). What remains is the ACP half: append_acp_episode (crates/roko-acp/src/bridge_events/cost.rs:85) still calls Episode::new and sets only duration_secs = dispatch_started.elapsed(); its caller takes dispatch_started = Instant::now() at bridge_events/prompt.rs:370 and passes it at prompt.rs:792 and :804, with no wall-clock start beside it. The fix is to read Utc::now() at prompt.rs:370, carry it with the Instant, and call episode.set_timing(started_at, elapsed_ms). The test acp_episode_starts_before_it_completes does not exist yet.

2026-12-28 (round 3, work/r3-partials, b482ce63e): the ACP half is fixed: run_prompt reads the wall clock beside the Instant as the dispatch starts (DispatchStart), and append_acp_episode calls Episode::set_timing(start, elapsed_ms), so an acp-dispatch or acp-pipeline episode starts as its dispatch did; acp_episode_starts_before_it_completes passes. The research [[verify]] runs its test in the
roko binary, where it lives, instead of building every roko-cli integration test.
