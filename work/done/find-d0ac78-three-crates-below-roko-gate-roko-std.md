+++
id = "find-d0ac78"
kind = "finding"
title = "Three crates below roko-gate (roko-std's run_tests tool, roko-learn's failure_text, roko-conductor's diagnosis) still read libtest summaries with their own rules, since they cannot depend on roko-gate's tool_output"
status = "done"
triage = "verified"
severity = "p3"
goal = "truth"
size = "S"
subsystem = ["roko-gate"]
created = 2026-12-15
updated = 2026-12-16
last_verified = 2026-12-16
last_verified_rev = "966eb729a"
source = "agent:refactor-2026-12-09 round 2 R2-4 (engine), while doing find-03b24a"
discovered_from = "find-03b24a"
anchors = ["crates/roko-std/src/tool/builtin/run_tests.rs", "crates/roko-learn/src/failure_text.rs", "crates/roko-conductor/src/diagnosis.rs", "crates/roko-gate/src/tool_output.rs"]
links = { depends_on = [], blocks = [], related = ["find-03b24a"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn run_tests_reads_summaries_with_the_shared_reader' crates/roko-std/src && cargo test -p roko-std run_tests_reads_summaries_with_the_shared_reader"

[closed]
at = 2026-12-16
at_ts = "2026-12-16T19:38:40Z"
commit = "966eb729a"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-16T18:24:29Z"
forced = false
evidence = "libtest reader moved to roko_core::libtest (re-exported as roko_gate::tool_output::libtest); roko-std run_tests, roko-learn failure_text and roko-conductor diagnosis read summaries through it; run_tests_reads_summaries_with_the_shared_reader and test_failure_pattern_follows_the_shared_libtest_reader pass; Forge counts filed as bug-cb69cd"
+++

## Problem

find-03b24a gathered the readers of cargo, libtest, rustc, rustfmt, pytest and unittest output into
`roko_gate::tool_output` and ported every caller that can depend on roko-gate (roko-gate's gates, roko-cli's verify
steps, sibling blame, Rust checks and audit, roko-acp's gate classifier). Three crates below roko-gate keep their own
copies, because roko-gate depends on them:

- roko-std `src/tool/builtin/run_tests.rs` (the agents' `run_tests` tool): sums `test result:` lines itself;
- roko-learn `src/failure_text.rs:109`: treats a line starting with `test result:` as a failure signature;
- roko-conductor `src/diagnosis.rs:377`: a `test result: FAILED` needle in the diagnosis engine's pattern table.

(roko-cli's TUI `tui/widgets/gate_output.rs` matches `test result: ok` to colour a line; that is display, not a
verdict, but could read through `tool_output::libtest` too.)

## Why it matters

The same summary can still be read by different rules: the agent's `run_tests` tool and the gate that judges its work
could disagree on what a run's counts were. A fix to one reader does not reach these three.

## Where

The three files above, and `crates/roko-gate/src/tool_output.rs` (the shared readers).

## Current state

Found while doing find-03b24a (refactor round 2026-12-09, round 2, R2-4). roko-gate sits above roko-std, roko-learn
and roko-agent in the layer order, so the shared module cannot be reached from them as it is.

## Plan

Move the pure readers that lower crates need (libtest at least) down to a crate every caller can use (roko-core, or a
small new crate below roko-std), re-export them from roko-gate's `tool_output`, and port the three copies. Keep
rustc and locations in roko-gate unless a lower crate needs them.

## Done when

The verify passes: `rg -n '"test result: ' crates -g '!target' -g '!**/tests/**'` lists no production reader
outside the shared module (test fixtures aside).

## Notes

Mind the layer check (`crates/roko-layer-check`): a crate must not depend on a higher layer.
