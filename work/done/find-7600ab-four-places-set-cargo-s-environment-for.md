+++
id = "find-7600ab"
kind = "finding"
title = "Four places set cargo's environment for roko's children: gate_dispatch's own job count and an sccache RUSTC_WRAPPER forced whenever sccache is on PATH (against child_env's rule; bug-e7dd35's probe band-aid), and CARGO_BUILD_JOBS=2 hard-coded for agents"
status = "done"
triage = "verified"
severity = "p2"
goal = "core"
size = "M"
subsystem = ["roko-core/child_env"]
created = 2026-12-09
updated = 2026-12-09
last_verified = 2026-12-09
last_verified_rev = "0ddfb8744"
source = "audit cli-runner RUN-07 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RC2 (runner)"
anchors = ["crates/roko-core/src/child_env.rs::cargo_child_env", "crates/roko-cli/src/runner/gate_dispatch.rs::attempt_auto_fix"]
links = { depends_on = [], blocks = [], related = ["bug-e7dd35"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qw 'fn cargo_children_take_their_job_counts_from_one_rule' crates/roko-core/src/child_env.rs && ! grep -rqE 'sccache_available|env[(]\"RUSTC_WRAPPER\", \"sccache\"[)]' crates/ --include='*.rs' && ! grep -rqE 'env[(]\"CARGO_BUILD_JOBS\", \"2\"[)]|\"CARGO_BUILD_JOBS\"[.]into[(][)], \"2\"|env, \"CARGO_BUILD_JOBS\", \"2\"' crates/roko-agent/src crates/roko-cli/src && cargo test -p roko-core --lib child_env::tests::cargo_children_take_their_job_counts_from_one_rule && cargo test -p roko-cli --lib runner::gate_dispatch::tests::rung_and_fix_commands_get_the_check_environment"

[closed]
at = 2026-12-09
at_ts = "2026-12-09T22:18:46Z"
commit = "0ddfb8744"
by = "commit trailer"
executor = "claude-agent"
forced = false
evidence = "0ddfb8744 on work/refactor-runner. roko-core child_env::cargo_child_env(limits, CargoChild::{Check, Agent}) is the one rule (a check or fix command at the gate cap, nothing when it is off; an agent's own cargo at most AGENT_CARGO_JOBS = 2 jobs with CARGO_INCREMENTAL=0; no RUSTC_WRAPPER for either), applied by apply_cargo_child_policy in roko-gate's throttle, the roko-agent Claude CLI, Cursor CLI and ACP harness spawns, roko chat's CLI spawn and dispatch_v2's test-only builder; gate_dispatch's cargo_build_jobs and sccache_available are deleted. Red first: with the probe made strict (no rustc wrapper in a check's environment) and a stand-in sccache first on PATH, runner::gate_dispatch::tests::rung_and_fix_commands_get_the_check_environment failed (a rustc wrapper reached the rung's check) and passes after, with and without sccache on PATH. cargo_children_take_their_job_counts_from_one_rule passes; roko-core lib child_env (33), roko-gate lib gate_env/shell (41), roko-agent lib acp_client/claude_cli_agent/cursor_cli_agent (164), roko-cli lib check-environment probes and dispatch_v2::tests (48) pass; clippy -p roko-core -p roko-gate -p roko-agent -p roko-cli clean."
+++

## Problem

Several places decided cargo's environment for roko's children, each its own way:

1. roko-core `apply_gate_job_cap` (through roko-gate's `throttle`): `CARGO_BUILD_JOBS` and `RUST_TEST_THREADS` from
   `GateLimits` (`[gates] cargo_jobs`, default half the CPUs; `None` caps nothing), unless the command sets them.
2. runner/gate_dispatch.rs: its own `cargo_build_jobs()` (the same cap, but one job per CPU when the cap is off) set
   explicitly on auto-fix `cargo fix`/`cargo fmt` and on the rung payload (`gate_signal`), and its own
   `sccache_available()`, which set `RUSTC_WRAPPER=sccache` on those commands whenever an `sccache` was on `PATH`,
   whether or not the person used it. That contradicted child_env's documented rule (a person's own wrapper is
   inherited, roko adds none) and had already cost a band-aid: bug-e7dd35 taught the check-environment probe to
   accept a wrapper roko sets itself.
3. roko-agent's `claude_cli_agent.rs`, `cursor_cli_agent.rs` and `harness/acp_client.rs`, and `roko chat`'s CLI spawn
   (roko-cli `chat_session.rs`), hard-coded `CARGO_INCREMENTAL=0` and `CARGO_BUILD_JOBS=2` for agent processes,
   overriding even a caller's `[agent] env`.
4. dispatch_v2's (now test-only) CLI invocation builder hard-coded `CARGO_BUILD_JOBS=2` too.

(The audit also said `cargo fix` was not niced; it was: `inherit_gate_env` throttles.)

## Why it matters

Four job-count rules and a wrapper rule that contradicted the documented one; with a broken or cold sccache server,
auto-fix and rung builds failed or slowed down, and no config key turned it off.

## Where

- `crates/roko-core/src/child_env.rs::cargo_child_env` (the rule) and `apply_cargo_child_policy`
- `crates/roko-gate/src/gate_env.rs::throttle_std` (checks)
- `crates/roko-cli/src/runner/gate_dispatch.rs::attempt_auto_fix`
- `crates/roko-agent/src/claude_cli_agent.rs`, `cursor_cli_agent.rs`, `harness/acp_client.rs`, and
  `crates/roko-cli/src/chat_session.rs` (agents)

## Current state

Fixed on work/refactor-runner. `cargo_child_env(limits, CargoChild::{Check, Agent})` is the one rule: a check or fix
command at the gate cap (nothing when it is off), an agent's own cargo at most `AGENT_CARGO_JOBS` (2) jobs and
`CARGO_INCREMENTAL=0`; no `RUSTC_WRAPPER` for either. `apply_cargo_child_policy` keeps a value the command already
has. gate_dispatch's `cargo_build_jobs` and `sccache_available` are gone; auto-fix commands get their job counts from
the check environment like any check. Both probe copies assert a check gets no rustc wrapper at all, which reverts
bug-e7dd35's allowance.

## Plan

1. Red: the strict probe (no `RUSTC_WRAPPER` in a check's environment) on the rung path failed with an `sccache` on
   `PATH`.
2. The rule in child_env; every site calls it; gate_dispatch's copies go.

## Done when

The verify passes.

## Notes

- Builds that relied on roko turning sccache on lose that cache unless the person exports `RUSTC_WRAPPER` (a
  config key could bring it back, read in `cargo_child_env` alone).
- An agent's cargo now keeps a `CARGO_BUILD_JOBS` or `CARGO_INCREMENTAL` set by `[agent] env` (the hard-coded values
  overrode it); `[gates] cargo_jobs` below 2 lowers an agent's jobs too.
- RUN-08 (the two identical probe copies) is still open: both were edited here.
- Source: tmp/refactor-2026-12-09/audit/cli-runner.md, RUN-07.
