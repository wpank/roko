+++
id = "find-5b7e3c"
kind = "finding"
title = "roko-runtime carried a dead run ledger, workflow config types, three unused modules and eight never-compiled files (about 5,200 lines)"
status = "done"
triage = "verified"
severity = "p2"
goal = "truth"
size = "S"
subsystem = ["roko-runtime"]
created = 2026-12-10
updated = 2026-12-10
last_verified = 2026-12-10
last_verified_rev = "56202b327"
source = "audit engine ENG-09 and ENG-13 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RD4 (engine)"
anchors = ["crates/roko-runtime/src/lib.rs", "crates/roko-runtime/src/run_report.rs"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! test -e crates/roko-runtime/src/run_ledger.rs && ! test -e crates/roko-runtime/src/workflow_contract.rs && ! test -e crates/roko-runtime/src/energy.rs && ! test -e crates/roko-runtime/src/delivery.rs && grep -q 'pub mod run_report' crates/roko-runtime/src/lib.rs && cargo build -p roko-runtime --features channels"

[closed]
at = 2026-12-10
at_ts = "2026-12-09T23:45:40Z"
commit = "56202b327"
by = "commit trailer"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "56202b327 on work/refactor-engine. Deleted run_ledger.rs, the dead workflow_contract types (CommitOutcome, WorkflowConfig, Phase, WorkflowRunConfig, WorkflowResult), energy.rs, resource.rs, metrics.rs and eight never-declared files; workflow_contract.rs is run_report.rs (WorkflowRunReport, GateOutcome) and roko-cli imports it from there; reactive_agent builds only with --features channels; crate doc and README rewritten. roko-runtime lib 178 passed plus integration and doc tests; check -p roko-runtime --features channels,cognitive-clock --tests; roko-cli, roko-serve, roko-acp check --tests; clippy -p roko-runtime clean."
+++

## Problem

roko-runtime carried code no build uses:

- `run_ledger.rs` (1,011 lines: `RunLedger`, `GateRunOutcome`, `PhaseTransitionRecord`, `TaskTerminalOutcome`, ...):
  never constructed outside its own tests.
- In `workflow_contract.rs`, what survived the #276 deletion of WorkflowEngine: `CommitOutcome`, `WorkflowConfig`
  (only `run_ledger` and three tautological roko-cli tests used it), `Phase`, `WorkflowRunConfig` and
  `WorkflowResult` had no user. Its doc pointed at a `roko-execution::workflow` module that does not exist. Only
  `WorkflowRunReport` and `GateOutcome`, the one-task `roko run` report, are live.
- `energy.rs`, `resource.rs` and `metrics.rs`: compiled, no user anywhere.
- Eight files that were never declared as modules, so they never compiled: `command_dispatcher.rs`, `delivery.rs`,
  `message_audit.rs`, `message_formatter.rs`, `notification_batcher.rs`, `snapshot_checkpoint.rs`,
  `webhook_dead_letter.rs`, `webhook_metrics.rs` (bulk commit 9c6ec420c, 2026-09-25).
- `reactive_agent.rs` compiled in every build though only the parked `channels` layer (`channel_binding.rs`) uses it.

## Why it matters

About 5,200 lines in a crate CLAUDE.md describes as "ProcessSupervisor, event bus, cancellation"; `RunLedger` reads
as the run record, which is really `.roko/runs/<run>/` (run_registry) plus attempts.jsonl. Engine audit ENG-09 and
ENG-13.

## Where

- `crates/roko-runtime/src/lib.rs`, `crates/roko-runtime/README.md`, `crates/roko-runtime/src/run_report.rs`
- `crates/roko-cli/src/run.rs`, `crates/roko-cli/src/commands/run_cmd.rs`, `crates/roko-cli/src/serve_runtime.rs`
  (the report's import path)

## Current state

Done on work/refactor-engine: the dead modules and files are deleted; `workflow_contract.rs` is `run_report.rs`,
holding `WorkflowRunReport`, `GateOutcome` and the `WorkflowOutcome` re-export, with a doc that says what it is;
`reactive_agent` builds only with `--features channels`; the crate doc and README list what roko-runtime is for.

## Plan

Delete, rename, gate, document; run roko-runtime's tests with and without its parked features.

## Done when

The verify passes.

## Notes

`roko run --json` still prints the same `WorkflowRunReport` JSON. The audit's ENG-13 list named
notification_batcher, command_dispatcher and delivery as unused modules; they were never compiled at all, and
metrics.rs was unused too.
