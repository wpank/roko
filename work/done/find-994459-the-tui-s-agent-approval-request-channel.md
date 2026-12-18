+++
id = "find-994459"
kind = "finding"
title = "The TUI's agent approval-request channel (ApprovalChannel, App::approval_rx) has no sender outside tests"
status = "done"
triage = "verified"
severity = "p3"
goal = "core"
size = "S"
subsystem = ["roko-cli/tui"]
created = 2026-12-16
updated = 2026-12-17
last_verified = 2026-12-17
last_verified_rev = "e085f373e"
source = "agent:refactor-2026-12-09 R2-13 (tui), while fixing bug-04e175"
discovered_from = "bug-04e175"
anchors = ["crates/roko-cli/src/tui/approval_ipc.rs", "crates/roko-cli/src/tui/app/modals.rs::App::accept_approval_request"]
links = { depends_on = [], blocks = [], related = ["bug-04e175"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rq 'ApprovalChannel' crates/roko-cli/src && cargo test -p roko-cli --lib tui::app"

[closed]
at = 2026-12-17
at_ts = "2026-12-17T11:21:29Z"
commit = "e085f373e"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-17T10:40:59Z"
forced = false
evidence = "tui/approval_ipc.rs (ApprovalChannel, ApprovalRequest), App::approval_rx, pending_approval_response, drain/accept/resolve approval request and the agent-request action arms deleted; PendingApproval is a held task only (no held_task flag, approval_id String); verify passes (no ApprovalChannel in roko-cli); rcargo test -p roko-cli --lib tui:: 697 passed"
+++

## Problem

`crates/roko-cli/src/tui/approval_ipc.rs` defines `ApprovalRequest` and `ApprovalChannel` ("the orchestrator sends
an ApprovalRequest when an agent command needs human approval"), and the App drains `App::approval_rx` every loop
turn (`drain_approval_requests`, `accept_approval_request`, the `pending_approval_response` oneshot that
`resolve_active_approval` answers). Nothing outside `tui/app/tests.rs` builds an `ApprovalChannel` or sets
`App::approval_rx`: `rg -n 'approval_rx|ApprovalChannel' crates/roko-cli/src` hits only the definitions, the drain
and the test. So no agent request ever reaches the approval prompt. A run waits for a person today through held
tasks (the review log, decided by `y`/`n`/`A` in the TUI, `roko plan review`, MCP `confirm_answer`) and staged
effects (`roko effects`, MCP `effect_decide`), neither of which uses this channel.

## Why it matters

Built but never connected: a reader of the approval code sees a second approval transport that carries nothing
(bug-04e175's approve-all still approves "an agent's own request when one is pending" for it). Its edges are
untested in production terms: `y` with the prompt closed clears the pending request without answering its
oneshot.

## Where

`crates/roko-cli/src/tui/approval_ipc.rs`; `crates/roko-cli/src/tui/app/modals.rs` (`accept_approval_request`,
`drain_approval_requests`, the oneshot in `resolve_active_approval`); `crates/roko-cli/src/tui/app/mod.rs`
(`approval_rx`, `pending_approval_response`); the drain call in `crates/roko-cli/src/tui/app/event_loop.rs`; the
`held_task: false` branch of `PendingApproval` in `crates/roko-cli/src/tui/state/mod.rs`; the agent-request arms of
`crates/roko-cli/src/tui/app/actions/approval.rs`; the test `approval_request_*` in `tui/app/tests.rs`.

## Current state

Unchanged since the channel was added (`30e98845e`, "tui-parity(T3): Approval flow IPC"); no caller was ever wired.

## Plan

Delete the IPC and the agent-request branch, so the approval prompt shows only held tasks; or, as a separate gap,
show staged effects (`DashboardEvent::EffectStaged` in the hub) in the prompt and decide them as `effect_decide`
does. Approving an effect runs it (a send, a post, a payment), so that one is a decision, and `A` should not approve
effects in bulk. Recommended: delete now.

## Done when

The verify passes: no `ApprovalChannel` in roko-cli, and the TUI app tests pass.
