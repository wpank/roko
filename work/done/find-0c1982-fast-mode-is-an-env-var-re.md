+++
id = "find-0c1982"
kind = "finding"
title = "FAST mode is an env var re-read in about eight places through four copies of one parser, with two turn-limit defaults"
status = "done"
triage = "verified"
severity = "p2"
size = "M"
subsystem = ["roko-cli/graph_execution"]
created = 2026-12-10
updated = 2026-12-15
last_verified = 2026-12-15
last_verified_rev = "432310ce7"
source = "tmp/refactor-2026-12-09/audit/cli-exec.md#EXEC-06"
anchors = ["crates/roko-cli/src/graph_execution/fast_lane.rs::FastAttemptBounds", "crates/roko-cli/src/plan_policy.rs", "crates/roko-cli/src/runner/gate_dispatch.rs"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test $(grep -rl 'ROKO_FAST_MODE' crates/roko-cli/src | wc -l) -le 1 && cargo test -p roko-cli --lib fast_lane"

[closed]
at = 2026-12-15
at_ts = "2026-12-15T13:44:38Z"
commit = "432310ce7"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "M"
claimed_at = "2026-12-15T12:25:26Z"
forced = false
evidence = "432310ce7: fast_lane.rs is the one reader of FAST's environment (FastMode::from_env for a run, fast_mode_on outside one, env_flag the crate's one switch parser); the run resolves FastMode once and carries it to its time limit, rung probes and dispatcher. grep -rl ROKO_FAST_MODE crates/roko-cli/src lists fast_lane.rs alone; the fast_lane, time_limit and gate_dispatch tests pass (roko-cli lib suite: 3651 passed)."
+++

## Problem

FAST mode (`ROKO_FAST_MODE`, set by `./dev.sh fast`) is an environment variable re-read in about eight places through
four private copies of one parser (`std::env::var(name).is_ok_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(),
"1" | "true" | "yes" | "on"))` in `graph_execution/fast_lane.rs`, `runner/agent_stream.rs` (if it still exists after
RC2's deletions), `plan_policy.rs` and `runner/gate_dispatch.rs`; about 11 copies of that literal workspace-wide).
`ROKO_FAST_MAX_AGENT_TURNS` was parsed twice with two constants (`DEFAULT_FAST_MAX_TURNS = 6` in fast_lane.rs,
`FAST_AGENT_TURN_LIMIT = 6` in agent_stream.rs) and applied twice. `FastAttemptBounds::from_env(workdir)` runs several
times per run (`plan_runner.rs`: the rung-probe switch, the dispatcher's bounds, the per-plan path), each reading
Cargo.toml for the `dev-fast` profile.

## Why it matters

A hidden global mode switch: one run can see FAST on in one module and off in another if the environment changes
mid-process (serve hosts several runs in one process, and tests set env vars), and one default changed in one place
silently disagrees with the other. Audit finding EXEC-06.

## Where

`crates/roko-cli/src/graph_execution/fast_lane.rs` (`FastAttemptBounds::from_env`, `arm_plan_deadline`),
`crates/roko-cli/src/plan_policy.rs`, `crates/roko-cli/src/runner/gate_dispatch.rs`, `plan_runner.rs`'s
`FastAttemptBounds::from_env` call sites.

## Current state

Unchanged (not reached in the 2026-12-09 refactor round, RD2); re-check `runner/agent_stream.rs` first, which RC2 may
have deleted.

## Plan

Resolve FAST once at run start into `Option<FastLane { deadline, max_turns, cargo_profile }>` (extend
`FastAttemptBounds`), carry it in `GraphPlanRunParams` / the dispatcher config, and pass it to `plan_policy`, gate
dispatch and the agent turn cap instead of reading the env. Put one `env_flag(name) -> bool` in roko-core (beside
`config::env_registry`) and replace the copies. `PlanPolicy::generated_for_environment` runs outside a plan run: call the
resolver there too. Keep `ROKO_FAST_MODE` as the only entry point (`dev.sh`).

## Done when

`rg -n 'ROKO_FAST_MODE' crates/roko-cli/src -g '!**/tests*'` returns one hit (the resolver),
`rg -n '"1" \| "true" \| "yes" \| "on"' crates/ -g '!target'` returns one, and the fast_lane tests pass.

## Notes

EXEC-07 (the FAST deadline and `[timeouts] plan_total_secs` are one timer written twice) builds on the resolver.
