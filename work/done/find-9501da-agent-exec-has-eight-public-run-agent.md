+++
id = "find-9501da"
kind = "finding"
title = "agent_exec has eight public run_agent* entry points; six have no caller outside the file, so its echo_output and episode branches never run in production"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["roko-cli/agent_exec"]
created = 2026-12-09
updated = 2026-12-15
last_verified = 2026-12-15
last_verified_rev = "65a372c7f"
source = "audit cli-runner RUN-06 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RC2 (runner)"
anchors = ["crates/roko-cli/src/agent_exec.rs::run_agent_capture_silent_with_usage", "crates/roko-cli/src/agent_exec.rs::run_agent_capture_silent_recorded"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -qE 'pub async fn (run_agent_logged|run_agent_capture_logged|run_agent_logged_with_spend|run_agent_capture_silent)\\b' crates/roko-cli/src/agent_exec.rs && cargo test -p roko-cli --lib agent_exec::tests"

[closed]
at = 2026-12-15
at_ts = "2026-12-15T13:26:41Z"
commit = "65a372c7f"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-15T12:25:36Z"
forced = false
evidence = "agent_exec keeps one pub entry point, run_agent(opts, spend), which records the spend when given one; the seven other wrappers, the echo flag, the episode parameter and AgentExecEpisode are gone, and plan_authoring, plan_generate and research call run_agent. rcargo test -p roko-cli --lib agent_exec::tests passes."
+++

## Problem

`agent_exec.rs` exposes `run_agent`, `run_agent_logged`, `run_agent_capture`, `run_agent_capture_logged`,
`run_agent_logged_with_spend`, `run_agent_capture_silent`, `run_agent_capture_silent_with_usage` and
`run_agent_capture_silent_recorded`. Only the last two have callers outside the file (plan_authoring.rs,
plan_generate/pipeline.rs, commands/research.rs), both with `echo_output = false, episode = None`, so the
`if echo_output && ..` print and the `if let Some(episode) = episode { persist_capture_episode(..) }` branch of
`run_agent_capture_impl` never run in production; callers persist their episodes themselves.

## Why it matters

Eight names for one call with two flags; a reader assumes the echo and episode paths are used.

## Where

- `crates/roko-cli/src/agent_exec.rs` (the wrappers and `run_agent_capture_impl`)

## Current state

Open.

## Plan

Keep one `pub async fn run_agent(opts, spend: Option<&AuthoringSpend>) -> Result<AgentCapture>`; delete the other
wrappers, the `echo_output` flag and the `episode` parameter (and `AgentExecEpisode` if unused); update the three
callers.

## Done when

The verify passes.

## Notes

- Source: tmp/refactor-2026-12-09/audit/cli-runner.md, RUN-06.
