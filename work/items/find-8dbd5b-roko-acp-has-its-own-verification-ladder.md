+++
id = "find-8dbd5b"
kind = "finding"
title = "roko-acp has its own verification ladder (CompileGate -> TestGate -> ClippyGate with ad-hoc `test result: FAILED` scraping) that ignores `[[gates.rungs]]`, authored verify steps and the compile lock"
status = "open"
triage = "unverified"
severity = "p2"
goal = "truth"
size = "M"
subsystem = ["roko-acp"]
created = 2026-12-10
updated = 2026-12-10
source = "audit engine ENG-05 (refactor round 2026-12-09)"
discovered_from = "tmp/refactor-2026-12-09/audit/engine.md"
anchors = ["crates/roko-acp/src/runner.rs::run_gates"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = ["find-c9245c"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -qF 'contains(\"test result' crates/roko-acp/src/runner.rs && grep -qw 'fn the_declared_rung_decides_the_check_phase' crates/roko-acp/src/runner.rs && cargo test -p roko-acp --lib the_declared_rung_decides_the_check_phase"
+++

## Problem

`&CompileGate::cargo()` (runner.rs:1583), `&TestGate::cargo()` (:1603), `&ClippyGate::cargo()` (:1625); `if output.contains("test result: FAILED")` (:338).

## Why it matters

an editor (ACP) session's "verified" means cargo-only checks with fixed commands, unlike `roko run` and plan runs (workspace rungs, pack rungs, scoped tests, compile lock, retry feedback); non-Rust workspaces get a cargo check that cannot pass. Failure text is parsed a fourth way (see ENG-06). Engine audit ENG-05 (`tmp/refactor-2026-12-09/audit/engine.md`).

## Where

crates/roko-acp/src/runner.rs:20, :1559-1630 ("Runs CompileGate, optionally TestGate, optionally ClippyGate"), :338-346 and :1087 (string scans for `test result: FAILED`)

## Current state

Not started: the 2026-12-09 refactor round's engine worker (RD4) did not reach it.

## Plan

route ACP's post-turn verification through the same verify-step path a one-task `roko run` uses (build the task's verify steps with `attempt_verify_steps` + `[[gates.rungs]]`, run them through `ShellGate` under `verify_compile_permit`), or, if ACP should stay light, call one shared `roko_gate` helper that runs the workspace's required rungs. Delete the string scans in favour of `roko_gate::parse_test_counts`/`classify_step_failure`.

## Done when

The verify passes. The audit's check: an ACP test with a workspace whose `[[gates.rungs]]` is `true`/`false` shows the configured rung decides the verdict; `rg -n 'test result: FAILED' crates/roko-acp/src` empty.

## Notes

Risk: ACP behaviour change visible to editor users; keep the "skip tests/clippy" options mapped onto rung selection.. Existing: none        reverses: none.

2026-12-16 (R2-6): the verify greps for code that scans for the summary (`contains("test result`), not for the string itself, which find-03b24a's reader test keeps as libtest output to read; and it runs the test that a declared rung decides the check phase.
