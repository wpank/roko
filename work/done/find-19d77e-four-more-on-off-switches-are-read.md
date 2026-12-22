+++
id = "find-19d77e"
kind = "finding"
title = "Four more on/off switches are read with their own rules: ROKO_TIMING, ROKO_LOG_RAW and ROKO_QUIET take only 1 or true, ROKO_ACP_CASCADE_SELECT only 1"
status = "done"
triage = "verified"
severity = "p3"
size = "S"
subsystem = ["roko-core/config"]
created = 2026-12-16
updated = 2026-12-16
last_verified = 2026-12-16
last_verified_rev = "e4b51c071"
source = "refactor round 2, R2-9 sec, 2026-12-16"
discovered_from = "find-4172b5"
anchors = ["crates/roko-cli/src/main.rs", "crates/roko-acp/src/bridge_events/experiments.rs"]
links = { depends_on = [], blocks = [], related = ["find-4172b5"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rqE 'v == \"1\" \\|\\| v.eq_ignore_ascii_case\\(\"true\"\\)|val == \"1\" \\|\\| val.eq_ignore_ascii_case' crates/roko-cli/src/main.rs"

[closed]
at = 2026-12-16
at_ts = "2026-12-16T19:37:41Z"
commit = "e4b51c071"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-16T18:24:29Z"
forced = false
evidence = "ROKO_TIMING, ROKO_LOG_RAW and ROKO_QUIET (crates/roko-cli/src/main.rs) and ROKO_ACP_CASCADE_SELECT (roko-acp bridge_events/experiments.rs) read through roko_core::config::env_flag; the static verify passes; cascade_select_model_reads_its_switch_with_the_shared_rule shows yes and TRUE now turn ACP routing on and 0 and off keep it off"
+++

## Problem

find-4172b5 gave roko one switch parser, `roko_core::config::env_flag` (`1`, `true`, `yes`, `on`, any case, trimmed).
Four readers still have their own rule: `ROKO_TIMING`, `ROKO_LOG_RAW` and `ROKO_QUIET` in `crates/roko-cli/src/main.rs`
(`1` or `true`, so `yes` and `on` read as off), and `ROKO_ACP_CASCADE_SELECT` in
`crates/roko-acp/src/bridge_events/experiments.rs` (only `1`). The env registry types them all as `Bool`.

## Why it matters

One rule for what turns a switch on (find-4172b5).

## Where

The anchors.

## Current state

Left out of find-4172b5 in refactor round 2 because `main.rs` and roko-acp belonged to other workers. `ROKO_ACP_PROGRESS`
reads only `1` too, and its registry entry says so on purpose.

## Plan

Read the four through `roko_core::config::env_flag`.

## Done when

The verify passes and `grep -rn 'ROKO_ACP_CASCADE_SELECT' crates/roko-acp/src` shows it read through `env_flag`.
