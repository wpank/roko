+++
id = "bug-76085e"
kind = "bug"
title = "Two config sections set roko serve's port and serve_lifecycle picks between them by comparing server.port with the default 6677, so [serve].port is ignored whenever [server].port is set to anything else (CORE-05)"
status = "done"
triage = "verified"
severity = "p3"
goal = "core"
size = "S"
subsystem = ["roko-cli", "roko-core"]
created = 2026-12-14
updated = 2026-12-15
last_verified = 2026-12-15
last_verified_rev = "d093c5650"
source = "the refactor round's audits (tmp/refactor-2026-12-09/audit/), re-checked on main 0e1f86c01 on 2026-12-14"
discovered_from = "agent:team-lead (refactor round 2026-12-09)"
anchors = ["crates/roko-cli/src/serve_lifecycle.rs", "crates/roko-core/src/config/serve.rs"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qw 'fn listen_port_takes_the_flag_then_port_then_the_config' crates/roko-core/src/config/serve.rs && grep -qw 'fn serve_port_is_removed_and_server_port_sets_the_port' crates/roko-core/src/config/loader.rs && ! grep -rq 'DEFAULT_SERVE_PORT {' crates/roko-cli/src/serve_lifecycle.rs crates/roko-serve/src/terminal.rs && cargo test -p roko-core --lib -- listen_port_takes_the_flag_then_port_then_the_config serve_port_is_removed_and_server_port_sets_the_port"

[closed]
at = 2026-12-15
at_ts = "2026-12-15T14:10:10Z"
commit = "d093c5650"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-15T12:25:14Z"
forced = false
evidence = "[server].port is the one port key: ServeConfig.port is gone and serve.port is in REMOVED_CONFIG_KEYS; ServerConfig::listen_port (crates/roko-core/src/config/serve.rs) orders --port, PORT, [server].port (6677), and roko-serve binds through it; serve_lifecycle, roko-serve's terminal URL and roko serve's portal line no longer compare with 6677; the env registry's PORT entry says the same. Red first: serve_port_is_removed_and_server_port_sets_the_port failed on the old code; listen_port_takes_the_flag_then_port_then_the_config covers every combination; roko-core serve/loader/hot_reload tests (44) and roko-serve's port tests (5) pass; clippy clean."
+++

## Problem

`[server].port` and `[serve].port` both set the port `roko serve` listens on. `crates/roko-cli/src/serve_lifecycle.rs`
(near line 762) chooses with `if config.server.port == crate::DEFAULT_SERVE_PORT { config.serve.port.unwrap_or(..) }
else { config.server.port }`: `[serve].port` wins only while `[server].port` equals the default 6677, and a person who
sets both, or sets `[server].port = 6677` on purpose, gets a result that depends on the default's value.
`crates/roko-core/src/config/serve.rs` documents `serve.port` as "falls back to server.port", and the env registry
says "CLI --port > env > config serve.port > 6677": three statements of the rule, none matching the code.

## Why it matters

Goal core. A configured port that is silently ignored, and a precedence rule written three ways.

## Plan

Pick one key (or one documented precedence, e.g. `serve.port` over `server.port`, both `Option`), resolve it in one
function in roko-core's config, use it from serve_lifecycle, `roko serve` and roko-serve's state, and add the other key
to the removed-keys list if one goes. Test each combination.

## Done when

One resolver with tests for every combination; the env registry, the serve config doc and the code say the same thing.
