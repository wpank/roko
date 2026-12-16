+++
id = "find-4172b5"
kind = "finding"
title = "Five copies of the on/off environment-switch parser across roko-core, roko-cli, roko-agent and roko-fs; one reads TRUE as off"
status = "done"
triage = "verified"
severity = "p3"
size = "S"
subsystem = ["roko-core/config"]
created = 2026-12-15
updated = 2026-12-16
last_verified = 2026-12-16
last_verified_rev = "012adc0ab"
source = "refactor round 2026-12-15, worker R2-2 (exec), closing find-0c1982"
discovered_from = "find-0c1982"
anchors = ["crates/roko-core/src/config/schema.rs::parse_bool_env", "crates/roko-agent/src/claude_cli_agent.rs", "crates/roko-fs/src/target_cleanup.rs"]
links = { depends_on = [], blocks = [], related = ["find-0c1982"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test $(grep -rl '\"1\" | \"true\" | \"yes\" | \"on\"' crates/ --include=*.rs | wc -l) -le 2"

[closed]
at = 2026-12-16
at_ts = "2026-12-16T16:58:49Z"
commit = "012adc0ab"
by = "R2-9 sec (refactor round 2)"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-16T15:15:58Z"
forced = false
evidence = "012adc0ab: roko_core::config::parse_bool_env is public with env_flag beside it; fast_lane, ROKO_DEBUG, ROKO_DEMO_CACHE and ROKO_VERBOSE read through it (roko-fs's copy went with cargo_clean in d974a2638), roko-serve's build.rs keeps a commented copy. Red first: the_demo_cache_switch_reads_like_every_switch showed ROKO_DEMO_CACHE=TRUE read as off, passes now. main.rs and roko-acp readers filed as find-19d77e."
+++

## Problem

roko parses an on/off environment switch (`1`, `true`, `yes`, `on`, any case, trimmed) in five places:
`roko_core::config::schema::parse_bool_env` (crate-private, "the canonical boolean parser for all env var reads"),
roko-cli's `graph_execution::fast_lane::env_flag` (find-0c1982 made it roko-cli's one copy), `dispatch_v2.rs` (about line
532), roko-agent's `claude_cli_agent.rs` (about line 925, without the trim and lowercase), roko-fs's `target_cleanup.rs`
(about line 347), and roko-serve's `build.rs` (a build script, which cannot share a library function).

## Why it matters

One rule for what turns a switch on, in one place: a copy that drifts (claude_cli_agent.rs already reads `TRUE` as
off) makes one variable mean different things to different parts of roko.

## Where

The files above; `crates/roko-core/src/config/schema.rs::parse_bool_env`.

## Plan

Make `parse_bool_env` public with an `env_flag(name) -> bool` beside it in roko-core, and have roko-cli's fast_lane,
dispatch_v2 (or its successor in dispatch/), roko-agent and roko-fs call it. Leave roko-serve's build.rs its own copy,
with a comment saying why.

## Done when

`grep -rn '"1" | "true" | "yes" | "on"' crates/ --include=*.rs` finds roko-core's parser and roko-serve's build.rs only.
