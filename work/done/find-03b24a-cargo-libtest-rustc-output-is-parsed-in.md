+++
id = "find-03b24a"
kind = "finding"
title = "cargo/libtest/rustc output is parsed in at least six places with different rules"
status = "done"
triage = "verified"
severity = "p2"
goal = "truth"
size = "M"
subsystem = ["roko-gate"]
created = 2026-12-10
updated = 2026-12-15
last_verified = 2026-12-15
last_verified_rev = "4f5506a9e"
source = "audit engine ENG-06 (refactor round 2026-12-09)"
discovered_from = "tmp/refactor-2026-12-09/audit/engine.md"
anchors = ["crates/roko-gate/src/test_gate.rs::parse_test_counts", "crates/roko-cli/src/graph_task_dispatch/test_runners.rs", "crates/roko-cli/src/graph_task_dispatch/sibling_settle.rs"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = ["bug-c049fb"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test -e crates/roko-gate/src/tool_output.rs && cargo build -p roko-gate"

[closed]
at = 2026-12-15
at_ts = "2026-12-15T15:10:47Z"
commit = "4f5506a9e"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "M"
claimed_at = "2026-12-15T12:25:46Z"
forced = false
evidence = "4f5506a9e on work/r2-engine: roko-gate's tool_output module holds the readers, moved with their tests: libtest (counts, failed, failed_tests), test_counts (parse_test_counts, re-exported at the crate root), python (unittest and pytest summaries and failed tests), rustc (parse_cargo_json, parse_plain_stderr, which now locates each error by its primary span, and diagnostics, JSON else text), rustfmt (diff_paths), locations (error_locations) and relative_to. The copies are gone from test_gate, property_test_gate, integration_gate, compile_errors and roko-cli's test_runners, sibling_settle and rust_checks; error_patterns, compile_errors, roko-cli's audit/b1 and roko-acp's gate classifier and narration read through it. The verify passes (tool_output.rs exists, roko-gate builds); rcargo test -p roko-gate lib 583, -p roko-acp lib 244 and roko-cli's graph_task_dispatch tests pass. Filed find-d0ac78 for the readers in roko-std, roko-learn and roko-conductor, which sit below roko-gate."
+++

## Problem

e.g. roko-agent lowercases and looks for `test result: failed`; roko-acp looks for case-sensitive `test result: FAILED`; test_gate.rs requires `starts_with("test result:")`; rustc spans are read by regex in sibling_settle.rs while compile_errors.rs parses the same diagnostics from JSON or plain stderr.

## Why it matters

a fix to one parser (bug-c049fb is one) does not reach the others; the same output can be judged passed by one path and failed by another, and the feedback an agent gets depends on which parser saw it. Engine audit ENG-06 (`tmp/refactor-2026-12-09/audit/engine.md`).

## Where

crates/roko-gate/src/test_gate.rs:245-300 (`parse_test_counts`/`parse_cargo_test_counts`/`extract_count`) and :466 (failure headers), crates/roko-cli/src/graph_task_dispatch/test_runners.rs:300-600 (libtest `Running`/ `Doc-tests`/`running N tests`/`test x ... FAILED`, pytest `Ran`/`OK (`/`FAILED (`), crates/roko-gate/src/compile_errors.rs:370 (`parse_cargo_json`), :476 (`parse_plain_stderr`), crates/roko-cli/src/graph_task_dispatch/sibling_settle.rs:527-580 (`parse_error_locations`: its own rustc `--> path:line:col` / tsc / eslint regexes), crates/roko-cli/src/graph_task_dispatch/rust_checks.rs:289-308 (`fmt_diff_paths`), crates/roko-acp/src/runner.rs:338,1087, crates/roko-agent/src/task_runner.rs:720 (`text.contains("test result: failed")`), crates/roko-gate/src/error_patterns.rs:175

## Current state

Not started: the 2026-12-09 refactor round's engine worker (RD4) did not reach it.

## Plan

one `roko_gate::tool_output` module with `libtest::{counts, failing_tests}`, `rustc::{spans(output) -> Vec<Location>}` (JSON when available, text otherwise), `rustfmt::diff_paths`, `pytest::counts`, and one `relative_to(workdir, path)` that canonicalizes both sides (ENG-07). Port test_runners.rs, sibling_settle.rs, rust_checks.rs, roko-acp and roko-agent onto it; delete their private parsers.

## Done when

The verify passes. The audit's check: move the existing parser tests (test_gate.rs, test_runners.rs, sibling_settle.rs, rust_checks.rs) into the new module unchanged and keep them green; `rg -n '"test result: ' crates -g '!target' -g '!**/tests/**'` lists only the new module and bench prompt strings.

## Notes

Risk: retry feedback text changes slightly (see memory note: retry feedback shows the last 30 raw lines).. Existing: bug-c049fb (rust:fmt only)        reverses: none.
