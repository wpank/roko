+++
id = "find-3cf07e"
kind = "finding"
title = "runner/preflight.rs (535 lines: run_preflight_checks, check_provider_connectivity) has no caller since the Runner-v2 loop and the runner::run() stub went"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["roko-cli/runner"]
created = 2026-12-09
updated = 2026-12-11
last_verified = 2026-12-11
last_verified_rev = "4cd0e05cf"
source = "audit cli-runner RUN-03 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RC2 (runner)"
anchors = ["crates/roko-cli/src/runner/preflight.rs", "crates/roko-cli/src/runner/mod.rs"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test ! -e crates/roko-cli/src/runner/preflight.rs && ! grep -rqE 'run_preflight_checks|check_provider_connectivity' crates/ && cargo build -p roko-cli"

[closed]
at = 2026-12-11
at_ts = "2026-12-11T01:52:15Z"
commit = "4cd0e05cf"
by = "agent:refactor-2026-12-09 RG4 (xcut)"
executor = "claude-agent"
forced = false
evidence = "4cd0e05cf on work/refactor-xcut: runner/preflight.rs and its pub mod line are deleted; nothing in crates/ names run_preflight_checks or check_provider_connectivity; spec-1ced1d notes where its impact check went. roko-cli's lib and bin tests pass."
+++

## Problem

`crates/roko-cli/src/runner/preflight.rs` (`run_preflight_checks`, `print_preflight_results`,
`check_provider_connectivity`, `PreflightCheck`) has no caller outside itself (`rg` over crates/ and apps/). Its
callers went with the Runner-v2 event loop (`6b5da8616`) and the `runner::run()` stub (`725f21e05`).

## Why it matters

It reads as if a plan run checks its providers before it starts; it does not.

## Where

- `crates/roko-cli/src/runner/preflight.rs`, `crates/roko-cli/src/runner/mod.rs` (`pub mod preflight;`)

## Current state

Open. Not reached in the 2026-12-09 refactor round (RC2 did RUN-01/02/04/07/09/10/11/12).

## Plan

Delete the module and its `pub mod` line, with its tests. A pre-run provider check, if wanted, belongs in
`roko doctor` (which has its own provider probes).

## Done when

The verify passes.

## Notes

- CLAUDE.md's "Runner support modules" row still lists preflight; drop it there too.
- Source: tmp/refactor-2026-12-09/audit/cli-runner.md, RUN-03.
