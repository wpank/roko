+++
id = "bug-b32a26"
kind = "bug"
title = "roko-cli's agent serve tests left the sidecar's --serve-url at its default, so each one registered its test agent with, and sent heartbeats to, whatever roko serve listened on localhost:6677"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["roko-cli/tests"]
created = 2026-12-28
updated = 2026-12-29
last_verified = 2026-12-29
last_verified_rev = "541555450"
source = "found while fixing flaky-tests FLK-04 (refactor round 3, 2026-12-28)"
anchors = ["crates/roko-cli/tests/common/mod.rs::spawn_roko_agent_serve_on_random_port", "crates/roko-cli/src/agent_serve.rs::build_server"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -q '\"--serve-url\", \"http://127.0.0.1:0\"' crates/roko-cli/tests/common/mod.rs && cargo test -p roko-cli --test agent_serve"

[closed]
at = 2026-12-29
at_ts = "2026-12-28T23:15:23Z"
commit = "541555450"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "541555450: spawn_roko_agent_serve_on_random_port (crates/roko-cli/tests/common/mod.rs) passes --serve-url http://127.0.0.1:0, where nothing can listen, so the sidecar registration and heartbeats never reach a roko serve on localhost:6677; the agent_serve tests (3 passed, 1 ignored) passed 5 of 5 runs at 4 and at 16 threads through the cargo runner on a machine whose :6677 serve they left alone. The verify static part passes."
+++

## Problem

`crates/roko-cli/tests/common/mod.rs::spawn_roko_agent_serve_on_random_port` started `roko agent serve` with its
`--serve-url` left at the default, `roko_cli::DEFAULT_SERVE_URL` (`http://localhost:6677`). On start the sidecar
posts `/api/agents/register` there (three tries, 2 s apart) and then posts heartbeats to `/api/heartbeats`, so
every `tests/agent_serve.rs` run on a developer machine sent its test agent (`demo-1`, `env-override`) to whatever
`roko serve` listens on :6677, the person's own included, and the tests' timing depended on whether one did.

## Why it matters

A test must not reach the person's running services (CONTRIBUTING.md, "No real providers, no personal files"): a
dashboard can list a test's agent, and a test that passes only when :6677 refuses or accepts is machine
dependent.

## Where

`crates/roko-cli/tests/common/mod.rs::spawn_roko_agent_serve_on_random_port`; the sidecar's registration and
heartbeats are in `crates/roko-cli/src/agent_serve.rs` (`build_server`'s `on_start`) and roko-agent-server.

## Current state

Fixed: the helper passes `--serve-url http://127.0.0.1:0`, where nothing can listen, so registration fails at once
and no heartbeat leaves the machine's loopback port 0.

## Plan

Done as above.

## Done when

The helper names a control plane nothing can answer, and the agent_serve tests pass with a `roko serve` on :6677
untouched. The `[[verify]]` checks the helper and runs the tests.

## Notes

Found while fixing FLK-04 (the same helper), when the agent_serve tests had to run on a machine whose :6677 serve
must not be touched.
