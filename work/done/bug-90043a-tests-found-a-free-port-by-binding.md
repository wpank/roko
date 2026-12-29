+++
id = "bug-90043a"
kind = "bug"
title = "Tests found a free port by binding :0 and releasing it, then started a server on the number later, so any other socket could take the port in between"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["roko-cli/tests", "roko-serve"]
created = 2026-12-28
updated = 2026-12-29
last_verified = 2026-12-29
last_verified_rev = "541555450"
source = "audit flaky-tests FLK-04 (refactor round 3, 2026-12-22)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/flaky-tests.md#FLK-04"
anchors = ["crates/roko-cli/tests/common/mod.rs::spawn_roko_serve_on_random_port", "crates/roko-serve/src/lib.rs::run_server_with_state", "crates/roko-serve/tests/lifecycle.rs", "crates/roko-serve/src/jwks.rs"]
links = { depends_on = [], blocks = [], related = ["bug-b32a26"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rnE 'pick_unused_port|drop\\((listener|probe|dead_listener)\\)' crates/roko-cli/tests crates/roko-serve/tests crates/roko-serve/src/lib.rs crates/roko-serve/src/jwks.rs && grep -q 'pub async fn run_server_with_state(state: Arc<AppState>, listener: TcpListener)' crates/roko-serve/src/lib.rs && cargo test -p roko-serve --test lifecycle && cargo test -p roko-serve --lib -- run_server_with_state jwks::tests::partial_provider_failure_retains_working_provider jwks::tests::stale_keys_survive_network_failure_until_48_hour_limit && cargo test -p roko-cli --test smoke item_09_roko_serve_serves_api_status && cargo test -p roko-cli --test agent_serve --test run_serve_share && cargo test -p roko-cli --test serve_lifecycle sigterm_interrupts_the_running_plan_and_serve_exits"

[closed]
at = 2026-12-29
at_ts = "2026-12-28T23:15:22Z"
commit = "541555450"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "541555450: no test probes a port and passes the number on any more (grep finds no pick_unused_port, drop(listener) or drop(probe) in roko-cli tests, roko-serve tests, roko-serve lib.rs or jwks.rs). roko_serve::run_server_with_state takes the bound TcpListener (tests bind 127.0.0.1:0 and hand it over); spawn_roko_serve_on_random_port starts roko serve --port 0 and reads its URL from serve.json, spawn_roko_agent_serve_on_random_port starts roko agent serve --bind 127.0.0.1:0 and reads agents.json, the sigterm test reads serve.json, roko run --share gets PORT=0, and the jwks dead provider is http://127.0.0.1:0/jwks. Red first: the old helper with its port taken right after the release fails smoke item_09 (timed out waiting for the launch token); variant never committed. Green through the cargo runner: roko-serve lifecycle 3 (10 of 10 at 4 and at 16 threads), run_server_with_state and the two changed jwks tests; roko-cli smoke 9, agent_serve 3 (1 ignored), run_serve_share 1, serve_lifecycle 2, each binary 5 of 5 at 4 and at 16 threads. The verify static part passes."
+++

## Problem

Tests that start a server found it a "free" port by binding `127.0.0.1:0`, reading the port, releasing the
listener and passing the number on, so the server bound it later:

- `crates/roko-cli/tests/common/mod.rs::pick_unused_port`, used by `spawn_roko_serve_on_random_port` (smoke
  `item_09_roko_serve_serves_api_status`), `spawn_roko_agent_serve_on_random_port` (`tests/agent_serve.rs`),
  `tests/run_serve_share.rs` (`PORT` for `roko run --share`) and `tests/serve_lifecycle.rs`
  (`sigterm_interrupts_the_running_plan_and_serve_exits`);
- `crates/roko-serve/tests/lifecycle.rs` (three tests) and two roko-serve lib tests
  (`run_server_with_state_rejects_invalid_config_before_side_effects`,
  `run_server_with_state_persists_no_telemetry_and_shuts_down`), through `run_server_with_state(state, bind,
  port)`;
- two jwks tests used a released port as a provider that must not answer.

Between the release and the bind, the kernel can give the port to any other socket (the ephemeral range is
shared by every outgoing connection on the machine) or another test can take it. The server then fails to bind
and the test times out waiting for it ("timed out waiting for the launch token"), which reads as a server that
did not start.

## Why it matters

A low-probability flake on every run, rising with parallel test binaries and the several workers that run the
suite on one machine.

## Where

The helpers and tests above; `crates/roko-serve/src/lib.rs::run_server_with_state`.

## Current state

Fixed, with no port probed anywhere in these tests:

- `run_server_with_state` takes a bound `TcpListener` and validates the state before it serves on it; the tests
  bind `127.0.0.1:0`, read the port and hand the listener over. It has no production caller (`roko serve` and
  `roko daemon` start through `ServerBuilder`).
- `spawn_roko_serve_on_random_port` starts `roko serve --port 0` and returns once `serve.json` names the child,
  with the URL it records; `spawn_roko_agent_serve_on_random_port` starts `roko agent serve --bind 127.0.0.1:0`
  and returns once the workspace's `agents.json` records the URL it bound. The sigterm test reads `serve.json` the
  same way, and `roko run --share` gets `PORT=0`. `pick_unused_port` is deleted.
- The jwks "dead provider" is `http://127.0.0.1:0/jwks`: nothing can listen on port 0.

## Plan

Done as above. Not changed: `tests/serve_lifecycle.rs::free_port` and `src/serve_lifecycle.rs::free_test_port`
probe 6800-6849 because the port must be the one a config pins (filed separately).

## Done when

`grep -rn 'pick_unused_port\|drop(listener)\|drop(probe)' crates/roko-cli/tests crates/roko-serve/tests
crates/roko-serve/src/lib.rs crates/roko-serve/src/jwks.rs` finds nothing, and the affected tests pass repeatedly.
With the old helper and the port taken right after its release, `item_09` fails; with the new one there is no
port to take. The `[[verify]]` checks it.

## Notes

Found by the round-3 flakiness audit (FLK-04). The agent sidecar's `--serve-url` change in the same helper is
bug-b32a26's.
