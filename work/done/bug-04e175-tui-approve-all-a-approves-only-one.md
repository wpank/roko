+++
id = "bug-04e175"
kind = "bug"
title = "TUI approve-all (A) approves only one request, and every TUI approval also goes to a SurfaceEvent broadcast nobody subscribes to"
status = "done"
triage = "verified"
severity = "p2"
goal = "core"
size = "S"
subsystem = ["roko-cli/tui"]
created = 2026-12-09
updated = 2026-12-16
last_verified = 2026-12-16
last_verified_rev = "a5605be8a"
source = "audit cli-tui TUI-08 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RD3 (tui)"
anchors = ["crates/roko-cli/src/tui/app/actions/approval.rs::App::dispatch_approval", "crates/roko-cli/src/tui/app/mod.rs::App::subscribe_surface_events"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rq 'surface_event_tx' crates/roko-cli/src/tui && grep -rqw 'fn approve_all_decides_every_held_task' crates/roko-cli/src/tui && cargo test -p roko-cli --lib approve_all_decides_every_held_task"

[closed]
at = 2026-12-16
at_ts = "2026-12-16T20:04:30Z"
commit = "a5605be8a"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-16T18:24:19Z"
forced = false
evidence = "a5605be8a deletes the SurfaceEvent broadcast (surface_event_tx, subscribe_surface_events, emit_surface_event, PendingApproval::run_id); A decides every held task the last snapshot shows waiting (App::held_tasks), each through the review log path (the attached run's Approve command, or record_review with no run attached, as roko plan review and MCP confirm_answer do), and a decided task is not offered again. Red first: approve_all_decides_every_held_task failed before (only p1/T1 approved) and passes after, with approve_all_records_each_decision_without_a_run. rcargo test -p roko-cli --no-fail-fast: 0 failed; clippy -D warnings clean. Filed find-994459 (the agent approval-request channel has no sender)."
+++

## Problem

`TuiAction::ApproveAll` (the `A` key) approves one request: it calls the same `decide_held_task(true)` /
`resolve_active_approval(true)` as `ApproveCommand`, and its "all" exists only in a `SurfaceEvent::HumanRespond`
(`{"approved": true, "all": true}`) sent through `emit_surface_event`. That broadcast (`App.surface_event_tx`,
`subscribe_surface_events`) has no subscriber anywhere in the workspace, so every approve/reject event the TUI emits
is dropped (`let _ = send`), with `run_id`/`cell_id` defaulting to empty strings.

## Why it matters

An operator who presses `A` to clear a queue of held tasks approves only the first, while the help and hints promise
more; the dead broadcast suggests a second approval transport that does not exist. Audit finding TUI-08
(tmp/refactor-2026-12-09/audit/cli-tui.md).

## Where

`crates/roko-cli/src/tui/app/actions/approval.rs::App::dispatch_approval` (the three arms),
`crates/roko-cli/src/tui/app/mod.rs` (`surface_event_tx`, `subscribe_surface_events`, `emit_surface_event`),
`crates/roko-cli/src/tui/input.rs` (the `A` binding), the help modal and status-bar hints.

## Current state

Unchanged (the arms moved to approval.rs with the dispatch split, find-197a61).

## Plan

1. Delete `surface_event_tx`, `subscribe_surface_events`, `emit_surface_event` and the three emits
   (`SurfaceEvent::HumanRespond` itself stays: serve/ACP may use it).
2. Either make `A` approve every held task the snapshot shows waiting (loop `decide_held_task(true)` over
   `offer_held_task`'s waiting list, then the agent request if one is pending), or unbind `A` and drop it from the
   help and hints. The first matches what the key says.
3. Test: two held tasks, press `A`, both get approve commands.

## Done when

The verify passes.

## Notes

None.
