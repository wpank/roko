+++
id = "gap-a4ec20"
kind = "gap"
title = "roko agent serve answers nothing for about 4 s after it binds when no roko serve runs: its start hook tries to register three times, 2 s apart, before the sidecar serves or records its URL"
status = "done"
triage = "verified"
severity = "p3"
size = "S"
subsystem = ["roko-agent-server", "roko-cli/agent"]
created = 2026-12-28
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "3b3a1d899"
source = "found while fixing flaky-tests FLK-04 (refactor round 3, 2026-12-28)"
anchors = ["crates/roko-agent-server/src/lib.rs::serve", "crates/roko-cli/src/agent_serve.rs::build_server"]
links = { depends_on = [], blocks = [], related = ["bug-b32a26"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qw 'fn roko_agent_serve_serves_before_its_registration_is_answered' crates/roko-cli/tests/agent_serve.rs && grep -q 'tokio::spawn(register_with_serve(' crates/roko-cli/src/agent_serve.rs && cargo test -p roko-cli --test agent_serve -- roko_agent_serve_serves_before_its_registration_is_answered"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T15:30:29Z"
commit = "d94bda216"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-30T13:37:30Z"
forced = false
evidence = "d94bda216: the roko agent serve start hook records the bound URL in .roko/runtime/agents.json, spawns register_with_serve (the same three tries, each logged) and returns, so the sidecar serves at once; AgentServer::on_start says the server answers nothing until the hook returns. Red first: roko_agent_serve_serves_before_its_registration_is_answered (tests/agent_serve.rs), with a stand-in control plane that reads agents.json and the sidecar /health when the registration comes and before it answers, failed (recorded_url: None, 15.6 s); it passes after, 3 of 3 runs. roko-cli --test agent_serve: 4 passed, 1 ignored, in 2.6 s (about 4 s per sidecar before); --bin roko agent_serve: 41 passed; roko-agent-server: 120 passed. clippy (CI form) and nightly fmt clean. The verify static part passes."
+++

## Problem

`roko agent serve` binds its port and then answers nothing until it has tried to register with roko serve:
`AgentServer::serve` (roko-agent-server) awaits the `on_start` hook before `axum::serve`, and the CLI's hook
(`crates/roko-cli/src/agent_serve.rs`, `build_server`) posts `/api/agents/register` up to three times, 2 s apart,
with a 3 s timeout each, before it records the sidecar's bound URL in `.roko/runtime/agents.json`. With no roko
serve running the sidecar starts serving about 4 s after it binds; with a control plane that does not answer, up
to about 13 s. Meanwhile its TCP port accepts connections that get no reply, and `agents.json` lists only the
bind `roko agent start` asked for (`127.0.0.1:0` by default), so `roko agent list` and `chat` cannot reach it.

## Why it matters

A sidecar is usable only after a delay that depends on whether a control plane runs, and nothing says why. Tests
that start one wait those seconds too (`tests/agent_serve.rs`).

## Where

`crates/roko-agent-server/src/lib.rs::AgentServer::serve` (the order: bind, `on_start`, serve) and
`crates/roko-cli/src/agent_serve.rs::build_server` (the registration retries inside `on_start`).

## Current state

Open; read from the code on 2026-12-28.

## Plan

Record the bound URL in `agents.json` and start serving first, then register in a spawned task (the heartbeat
loop is spawned already), so registration's retries never hold the sidecar's own routes.

## Done when

`roko agent serve` answers `/health` as soon as it is bound, whether a roko serve runs or not, and `agents.json`
names its URL by then.

## Notes

Found while fixing FLK-04 (refactor round 3), whose agent_serve tests wait for `agents.json`.
