+++
id = "find-9e63e0"
kind = "finding"
title = "Two control transports into a running plan: serve's pause/resume write a lossy single-slot control.json the run polls, beside the inject socket that answers"
status = "done"
triage = "verified"
severity = "p2"
size = "M"
subsystem = ["roko-serve/plans"]
created = 2026-12-10
updated = 2026-12-15
last_verified = 2026-12-15
last_verified_rev = "9ac0084c0"
source = "tmp/refactor-2026-12-09/audit/cli-exec.md#EXEC-10"
anchors = ["crates/roko-cli/src/runner/types.rs::ControlCommand", "crates/roko-cli/src/graph_execution/plan_runner.rs::forward_control_file", "crates/roko-serve/src/routes/plans/run_control.rs::send_run_control", "crates/roko-cli/src/execution_control.rs::control_command_to_execution"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rq 'control\\.json' crates/roko-cli/src crates/roko-serve/src && cargo test -p roko-serve plans::run_control && cargo test -p roko-cli --test plan_control_ack"

[closed]
at = 2026-12-15
at_ts = "2026-12-15T15:01:20Z"
commit = "39e990775"
executor = "claude-agent"
via = "work-batch"
size = "M"
claimed_at = "2026-12-15T12:25:26Z"
forced = false
evidence = "serve pauses and resumes a run through its control socket (CliRuntime::send_run_control, delivered by roko-cli over the inject socket for the whole run) and gets the run answer: 200 when taken, 409 naming why otherwise; the control.json file transport is deleted on both sides (ControlCommand, ControlAction, control_command_to_execution, forward_control_file, the stale poll, serve writer). Verify: no control.json in crates/roko-cli/src or crates/roko-serve/src; routes::plans::run_control::tests::a_pause_no_run_takes_is_refused and routes::plans::tests::rest_pause_holds_the_run_without_cancelling (pause, resume, pause arrive in order, each answered) pass, roko-serve 1222 tests passed; tests/plan_control_ack.rs passes (2 tests)."
+++

## Problem

A running plan has two control transports. `roko plan pause/resume/cancel/retry/budget raise` reach it through the
inject socket (`roko_cli::inject::deliver`, with a real accepted/refused reply). `roko serve`'s pause/resume
(`crates/roko-serve/src/routes/plans/run_control.rs::send_run_control`) write `.roko/state/control.json` (a hand-built
`json!({ "command": action })`, a copy of `ControlCommand`'s wire shape) and wait for the file to disappear. The run
polls it every 100 ms (`plan_runner.rs::forward_control_file` -> `runner/types.rs::ControlCommand::poll`):
`read_to_string`, then `remove_file`, then parse, documented as "Read and remove the control file atomically", which it
is not: a second command renamed into place between the read and the remove is deleted unread, and serve, seeing the
file gone, reports success for the lost command. The file is one slot, so a quick pause then resume can overwrite.
Commands from the file get the placeholder run id `"graph-engine"`. Docs are stale ("consumed by the runner event loop
every 250 ms", types.rs; execution_control.rs's header lists "runner-v2"). `ControlCommand::write` has no production
caller.

## Why it matters

Lost pause/resume from the portal, two code paths to keep in step for every control command, and a file IPC between
serve and a run it may host in its own process. Audit finding EXEC-10.

## Where

`crates/roko-cli/src/runner/types.rs::ControlCommand`, `crates/roko-cli/src/execution_control.rs::control_command_to_execution`,
`crates/roko-cli/src/graph_execution/plan_runner.rs::forward_control_file` (and the stale-command poll before the
driver loop), `crates/roko-serve/src/routes/plans/run_control.rs::send_run_control`,
`crates/roko-cli/src/inject/transport.rs` (`InjectWireRequest`, `InjectWireReply`, `deliver`).

## Current state

Unchanged (not reached in the 2026-12-09 refactor round, RD2). Re-checked against 0dfc5055e: the poll and the file
writer are as described.

## Plan

Design notes:

1. Move the inject wire types and the `deliver` client from `crates/roko-cli/src/inject/transport.rs` into a crate serve
   already depends on (roko-runtime owns process supervision; roko-serve must not depend on roko-cli). Keep the socket
   path rule (`.roko/state/inject.sock` or wherever `listen_for_inject` binds) in the same place as the client.
2. Make `send_run_control` call `deliver` with the pause/resume/cancel command and map accepted/refused/no listener to
   its HTTP reply, instead of writing control.json and polling for its removal. A run serve hosts in-process could take
   the command on its `ExecutionCommandSender` directly; the socket works for both.
3. Delete `ControlCommand`, `ControlAction`, `poll`/`write`, `control_command_to_execution`, `forward_control_file`, its
   test, the control.json arm and the stale-command poll in plan_runner.rs, and the `json!({"command": ...})` writer.
4. Upgrade window: an older serve writing control.json to a newer CLI run (or the reverse) loses pause/resume until both
   are upgraded. If that matters, keep the poller one release, but make it claim atomically:
   `rename(control.json, control.json.<pid>.taken)` then read, so a second writer's file is never deleted unread.

Touches roko-serve: coordinate with whoever owns `routes/plans/run_control.rs`.

## Done when

`rg -n 'control\.json' crates/ -g '!target'` finds no writer or poller; serve's pause/resume route tests
(`cargo test -p roko-serve plans::run_control`) and `crates/roko-cli/tests/plan_control_ack.rs` pass, and a pause sent
twice in quick succession with a resume between is applied in order (new test).

## Notes

MCP/REST contracts (`run_cancel`, `POST /plans/{id}/cancel`) are unchanged by this.
