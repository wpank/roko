+++
id = "bug-96c2df"
kind = "bug"
title = "Stopping roko serve while a plan run goes leaves an orphan Ctrl-C cannot stop: the run's cancel token is not a child of the server's, so the shutdown never stops it, and the process lets go of its workspace, then hangs in its runtime running the plan, while serve stop reports it stopped and restart starts a second serve beside it"
status = "done"
triage = "verified"
severity = "p1"
goal = "core"
size = "M"
subsystem = ["roko-serve/shutdown", "roko-cli/serve"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "f9af42d7f"
source = "audit async-concurrency ASYNC-01 (refactor round 3, 2026-12-22)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/async-concurrency.md#ASYNC-01"
anchors = ["crates/roko-serve/src/state.rs::AppState::shutdown", "crates/roko-serve/src/routes/plans/run_control.rs::launch_single_plan_run", "crates/roko-serve/src/routes/plans/run_control.rs::launch_plan_set_run", "crates/roko-cli/src/commands/server.rs::cmd_serve", "crates/roko-cli/src/main.rs::run_command", "crates/roko-cli/src/serve_lifecycle.rs::stop", "crates/roko-cli/src/serve_lifecycle.rs::restart", "crates/roko-cli/src/graph_execution/plan_runner.rs::PlanRunInterrupt"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn shutdown_interrupts_a_live_plan_run_and_waits_for_it' crates/roko-serve/src && grep -rqw 'fn sigterm_interrupts_the_running_plan_and_serve_exits' crates/roko-cli/tests && grep -q 'state.cancel.child()' crates/roko-serve/src/routes/plans/run_control.rs && grep -q 'StopOutcome::Survived' crates/roko-cli/src/serve_lifecycle.rs && cargo test -p roko-serve --lib shutdown_ && cargo test -p roko-cli --test serve_lifecycle sigterm_interrupts_the_running_plan_and_serve_exits"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T14:12:58Z"
commit = "f9af42d7f"
forced = false
evidence = "f9af42d7f: every run serve hosts takes a child of the server cancel token (plan runs and plan sets in run_control.rs, the queued stand-in; gated prompt runs already did), so one cancel reaches them all. CancelToken::is_cancelled_by_ancestor tells a cancel through the parent from one of the token itself: a run the shutdown stops ends interrupted (PlanRunInterrupt::Shutdown, RunState::of_stop), not cancelled, its checkpoint interrupted with stop cause shutdown and resumable, its manifest closed interrupted, and its own run_completed row says interrupted with interrupted_runs::SERVE_STOPPED_REASON through the new optional DashboardEvent::RunCompleted reason, which a later serve reports. AppState::shutdown cancels, waits up to RUN_SETTLE_GRACE (10 s) for plan and gated prompt runs to settle and reports the rest; cmd_serve and the --tui path hold the workspace until then, and for runs that did not settle, or on a second signal, kill every process serve started, mark open checkpoints interrupted and exit holding the lock; no run starts once the shutdown began (409). run_command bounds the runtime drop to 10 s. serve stop waits for the process to exit, SIGKILLs after --timeout and reports killed; a process that outlives SIGKILL is reported survived (still_running) and restart starts no serve beside it. Red first on the base code: routes::plans::tests::shutdown_interrupts_a_live_plan_run_and_waits_for_it failed (the shutdown never cancelled the run) and serve_lifecycle::sigterm_interrupts_the_running_plan_and_serve_exits failed (serve still running 40 s after SIGTERM, its plan going). Green: both (the verify), shutdown_reports_a_run_that_ignores_its_cancel_and_starts_no_more, serve_lifecycle unit tests stop_waits_for_the_process_and_says_when_it_killed_it and restart_starts_no_serve_beside_one_that_outlived_sigkill, and the cancel and RunCompleted tests. rcargo test -p roko-runtime -p roko-core -p roko-serve -p roko-cli --no-fail-fast: roko-runtime lib 130, roko-core lib 1981, roko-serve lib 952 passed, roko-cli lib 3617 passed and 1 failed (the load flake bug-5c77d6, which passed alone), every integration test binary and doctest passed; clippy on the four crates --no-deps -D warnings and nightly fmt clean; the Hermes plugin live contract tests passed 8 of 8 against this build."
+++

## Problem

Stopping `roko serve` while a plan run goes (Ctrl-C, SIGTERM, `roko serve stop --force`, `restart --force`,
`--idle-exit`) leaves an orphan. `AppState::shutdown` cancelled the server's token, but a plan run and a plan-set run
each took a fresh `CancelToken::new()` (`launch_single_plan_run`, `launch_plan_set_run`), so the shutdown never
reached them; only gated prompt runs took `state.cancel.child()`. The plan runs on `spawn_blocking`, and tokio's
`Runtime::drop` waits for every blocking task. So serve printed "shutting down", stopped answering HTTP, removed
`serve.json`, let go of its workspace lock when `cmd_serve` returned, and then went on running the plan in its
blocking thread, its agents spending, for as long as the plan took. Its signal listeners were gone with the runtime
while tokio's handlers still replaced SIGINT's and SIGTERM's default action, so further Ctrl-C and SIGTERM did
nothing; only SIGKILL ended it. `roko serve stop` waited only until the pid let go of the workspace lock, which
happened before the hang, so it reported `stopped` and never escalated to SIGKILL, and `restart --force` started a
second serve beside the invisible orphan, both writing worktrees, checkpoints and `.roko/events.jsonl`.

## Why it matters

Orphaned spend, two writers on one workspace, and a process Ctrl-C cannot stop. The Hermes plugin restarts serve
(`roko serve restart --force`) to upgrade roko, so this hit any run going at the time.

## Where

- `crates/roko-serve/src/routes/plans/run_control.rs` (`launch_single_plan_run`, `launch_plan_set_run`): each run's
  token.
- `crates/roko-serve/src/state.rs` (`AppState::shutdown`): the shutdown order.
- `crates/roko-cli/src/serve_runtime.rs` (`run_plan_on_local_runtime`, `run_prompt_plan_on_local_runtime`),
  `crates/roko-cli/src/run.rs` (`run_prompt`): the bridge from a run's token to its stop request.
- `crates/roko-cli/src/commands/server.rs` (`cmd_serve`, `exit_on_second_signal`): the process's shutdown.
- `crates/roko-cli/src/main.rs` (`run_command`): the runtime's drop.
- `crates/roko-cli/src/serve_lifecycle.rs` (`stop`, `restart`, `terminate_pid_until`).

## Current state

Audit finding ASYNC-01 (`tmp/refactor-2026-12-09/r3/audit/async-concurrency.md`, p1), re-checked against 552af8dad:
everything above holds. Red first: `routes::plans::tests::shutdown_interrupts_a_live_plan_run_and_waits_for_it`
(the run's token was never cancelled) and `serve_lifecycle::sigterm_interrupts_the_running_plan_and_serve_exits`
(the serve was still running 40 s after SIGTERM, its plan going).

## Plan

1. Every run serve hosts takes a child of the server's token, so one cancel reaches all of them.
2. A run stopped through its token's parent ends `interrupted`, not `cancelled`: nobody cancelled it, serve stopped
   while it ran, and its checkpoint can be resumed (`PlanRunInterrupt::Shutdown`, `RunState::of_stop`,
   `interrupted_runs::SERVE_STOPPED_REASON` in its own `run_completed` row).
3. `AppState::shutdown` cancels, waits a bounded time (`RUN_SETTLE_GRACE`) for the runs to settle and reports the
   ones that did not; `cmd_serve` keeps the workspace lock until then, and for runs that did not settle (or on a
   second signal) kills what serve started, marks the open checkpoints interrupted and exits holding the lock.
4. `run_command` bounds the runtime's drop, so no blocking task can keep a process alive forever.
5. `roko serve stop` waits for the process itself to exit, escalates to SIGKILL after `--timeout` and says so;
   `restart` never starts a new serve while the old process is alive.

## Done when

The verify passes: the serve test proves the shutdown cancels the run and waits for it, which ends `interrupted`, and
the CLI test proves a real serve with a scripted plan run exits after SIGTERM with the run interrupted in its
checkpoint, manifest and index, no agent left and the workspace free. The Hermes plugin's live contract tests pass.

## Notes

`roko serve --detach|status|stop|restart|link` stay compatible: `stop`'s `stopped` rows gain `killed`, and a serve
that survives SIGKILL is reported, not counted as stopped.
