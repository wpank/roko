+++
id = "bug-cc24e9"
kind = "bug"
title = "A Hermes one-shot run starts in roko's own working directory instead of the attempt's, and Hermes and OpenClaw are not among the agents kept out of the shared checkout"
status = "done"
triage = "verified"
severity = "p2"
goal = "truth"
size = "S"
subsystem = ["roko-agent/hermes"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "84875123a"
source = "refactor round 3 adapter-contracts worker, 2026-12-28"
discovered_from = "work:bug-1c8d6f"
anchors = ["crates/roko-agent/src/hermes/oneshot_agent.rs::HermesOneShotAgent", "crates/roko-cli/src/graph_task_dispatch/failover.rs::UNGUARDED_CLI_KINDS"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn hermes_oneshot_runs_in_the_attempts_working_dir' crates/roko-agent/src && cargo test -p roko-agent --lib hermes_oneshot_runs_in_the_attempts_working_dir"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T22:14:58Z"
commit = "dc82d21f6"
executor = "claude-agent"
via = "manual"
model = "claude-opus-5-5"
forced = false
evidence = "dc82d21f6: HermesOneShotConfig has a cwd, as HermesAcpConfig does, and HermesProviderAdapter gives it the run working_dir, so a one-shot Hermes CLI and its terminal and file tools start in the attempt directory (it took std::env::current_dir, roko own directory). UNGUARDED_CLI_KINDS adds Hermes and OpenClaw, and runs_unguarded_tools exempts an OpenClaw infer run, which runs no tool, so Hermes on all three transports and an OpenClaw ACP session are passed over for a shared-checkout attempt unless [runner] allow_unguarded_agents_in_checkout is set. Red first on 72adfe066 production code: roko-agent hermes_oneshot_runs_in_the_attempts_working_dir (a stand-in hermes in a temp dir, never the real one, printed crates/roko-agent instead of the attempt dir) and roko-cli hermes_and_an_openclaw_acp_session_never_run_in_the_shared_checkout (unguarded_in_checkout gave None for a Hermes CLI target); both green after. rcargo test -p roko-agent: lib 2091 passed 0 failed 4 ignored, integration 165 passed 0 failed 15 ignored, doc 4 passed; -p roko-cli --lib dispatch routing 739 passed 0 failed 1 ignored; -p roko-core lib 1918 passed, doc 19 passed; -p roko-learn lib 1190 passed, doc 5 passed; clippy -D warnings on roko-agent, roko-cli, roko-core and roko-learn clean; nightly fmt --check clean."
+++

## Problem

A Hermes one-shot run starts in roko's own working directory, not the attempt's. `HermesProviderAdapter`
computes the run's `working_dir` and passes it only to the ACP transport; `HermesOneShotAgent::new` builds its
`ChildProcessRunner` with `std::env::current_dir()` and its config has no directory
(`crates/roko-agent/src/hermes/oneshot_agent.rs`). Hermes runs its own terminal and file tools, so they act on
whatever checkout roko was started in, not the attempt's worktree. Hermes and OpenClaw are also missing from
`UNGUARDED_CLI_KINDS` (`crates/roko-cli/src/graph_task_dispatch/failover.rs`), the agents with shells of their
own that run only in per-task worktrees (decision 1214).

## Why it matters

Goal `truth`: a task's agent works in its task's checkout, and an agent roko cannot guard never runs in the
operator's (1214, 1216). Since the contract check of `provider/contract_support.rs`, Hermes takes no task whose
contract restricts anything, so a Graph task no longer reaches it; a dispatch without a contract still does.

## Where

- `crates/roko-agent/src/hermes/oneshot_agent.rs::HermesOneShotAgent::new` and `HermesOneShotConfig`.
- `crates/roko-agent/src/provider/hermes.rs`: the one-shot branch of `create_agent`.
- `crates/roko-cli/src/graph_task_dispatch/failover.rs::UNGUARDED_CLI_KINDS`.

## Current state

Found while fixing the adapters' contract checks (round 3, 2026-12-28); not reproduced with a real Hermes.

## Plan

1. Give `HermesOneShotConfig` the run's directory and start the runner there.
2. Add `Hermes` and `OpenClaw` (its ACP transport runs the gateway's own tools) to `UNGUARDED_CLI_KINDS`, or say
   in a decision why not.

## Done when

`hermes_oneshot_runs_in_the_attempts_working_dir` passes (the `[[verify]]`): a stand-in `hermes` records its
working directory, which is the options' `working_dir`.

## Notes

OpenClaw's `infer` run uses roko's directory too, but it calls no tool.
