+++
id = "find-cba4a0"
kind = "finding"
title = "roko-cli compiles modules only tests or examples use: the projection module and seven inline primitives"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["roko-cli/inline"]
created = 2026-12-28
updated = 2026-12-29
last_verified = 2026-12-29
last_verified_rev = "a70df3268"
source = "audit orphans ORPH-12 (refactor round 3, 2026-12-28)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/orphans.md#ORPH-12"
anchors = ["crates/roko-cli/src/lib.rs", "crates/roko-cli/src/inline/primitives/mod.rs", "crates/roko-cli/examples/inline_demo.rs", "crates/roko-cli/examples/inline_autoplay.rs", "crates/roko-cli/tests/dispatch_feedback_projection_e2e.rs"]
lane = "rust-cold"
links = { depends_on = [], blocks = [], related = ["gap-aabeff", "find-efe653"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test ! -e crates/roko-cli/src/projection && ! ls crates/roko-cli/src/inline/primitives | grep -qE '^(error_block|replan_block|session_summary|cost_waterfall|diff_block|progress_tree|tool_call)[.]rs$' && cargo check -p roko-cli --examples"

[closed]
at = 2026-12-29
at_ts = "2026-12-28T23:02:31Z"
commit = "53a98ee10"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "53a98ee10 deleted roko-cli src/projection/ (CliProgressPrinter, DashboardProjection, the subscriber facade; only step 4 of tests/dispatch_feedback_projection_e2e.rs used them, and that step goes) and seven inline primitives only the two examples used: error_block, replan_block, session_summary, cost_waterfall (the audit four) and diff_block, progress_tree, tool_call (example-only since be05d29e0 deleted inline_output.rs); inline_demo and inline_autoplay keep the run and gate blocks, markdown and the spinner. -2,755 lines. src/transcript/ (the audit TranscriptProjection) has no user outside its own tests either, but stays: open p1 gap-aabeff recommends rendering the TUI from it. runner/projection.rs and RunConfig::projection are test-only too: filed find-efe653. Verify passes: the modules are gone and check -p roko-cli --examples has 0 warnings; dispatch_feedback_projection_e2e 3 passed, roko-cli lib 3620 passed (one known load flake, bug-5c77d6)."
+++

## Problem

roko-cli compiles modules that only tests or examples use (orphans audit ORPH-12). Re-checked against main
(72adfe066), the set differs from the audit's four primitives and two projections:

- `src/projection/` (`mod.rs`, `cli_progress.rs`, `dashboard.rs`; 767 lines): `CliProgressPrinter`,
  `DashboardProjection` and the subscriber facade. Only `tests/dispatch_feedback_projection_e2e.rs`'s step 4 uses
  them.
- `src/transcript/` (the audit's `TranscriptProjection` and the whole "shared semantic transcript model", 1,739
  lines) has no user outside its own tests either, but it stays: open p1 gap-aabeff recommends making the TUI render
  from it (its Option A, which reuses `transcript::projection` for fold state); its Option B deletes it. That choice is
  gap-aabeff's.
- `src/inline/primitives/`: `error_block`, `replan_block`, `session_summary`, `cost_waterfall` (the audit's four) and
  `diff_block`, `progress_tree`, `tool_call` (example-only since be05d29e0 deleted `inline_output.rs`, their last
  user). Only `examples/inline_demo.rs` and `examples/inline_autoplay.rs` show them.

## Why it matters

Goal `tooling`: they look like part of the chat, the run view and the TUI, but none of them renders anything a user
sees, and `rg` sends the next reader to them.

## Where

`crates/roko-cli/src/lib.rs`, `crates/roko-cli/src/projection/`, `crates/roko-cli/src/transcript/`,
`crates/roko-cli/src/inline/{mod.rs,primitives/}`, `crates/roko-cli/examples/{inline_demo.rs,inline_autoplay.rs}`,
`crates/roko-cli/tests/dispatch_feedback_projection_e2e.rs`.

## Plan

Delete `src/projection/` and the seven primitives with their own tests; drop step 4 from the e2e test (the dispatch and feedback steps stay; runner
projection publish/subscribe is covered by `tests/runner_integration.rs`); cut the deleted primitives' sections from the
two examples, which keep the run block, the gate block, markdown and the spinner.

## Done when

The `[[verify]]` passes: the modules are gone and the examples build. `src/transcript/` stays for gap-aabeff.

## Notes

`runner/projection.rs` (`Projection`, 643 lines) and `RunConfig::projection` are test-only too, but they sit in a
production type and two more integration tests: filed separately. The e2e test file keeps its name, which done items'
verify commands run.
