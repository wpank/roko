+++
id = "find-961425"
kind = "finding"
title = "default_registry's `gate.compile`/`gate.test`/`gate.clippy` are hard-coded `cargo ... --workspace` ShellCells, a third copy of the compile/test/lint rungs that ignores `[gates]`, the compile lock and timeouts, and is documented as `CompileGate`/`TestGate`/`ClippyGate`"
status = "done"
triage = "verified"
severity = "p3"
goal = "truth"
size = "S"
subsystem = ["roko-graph/cells"]
created = 2026-12-10
updated = 2026-12-15
last_verified = 2026-12-15
last_verified_rev = "627d636cc"
source = "audit engine ENG-03 (refactor round 2026-12-09)"
discovered_from = "tmp/refactor-2026-12-09/audit/engine.md"
anchors = ["crates/roko-graph/src/engine.rs::default_registry"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -q '\"check\", \"--workspace\"' crates/roko-graph/src/engine.rs && cargo build -p roko-graph"

[closed]
at = 2026-12-15
at_ts = "2026-12-15T14:05:45Z"
commit = "627d636cc"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-15T12:25:46Z"
forced = false
evidence = "627d636cc on work/r2-engine: gate.compile, gate.test and gate.clippy are ShellExecCell::cargo_gate cells (shell_exec.rs CARGO_GATES, register_cargo_gates): shell.exec with the kind's cargo command and an hour as the defaults a node's own command and timeout_secs replace, run in the workspace by roko-cli's graph_registry, under the gate env allow-list, failing the node on a non-zero exit as before; ShellCell is deleted and the doc says what runs (no [gates] read). cargo_gates_run_their_command_in_the_workspace pins it. The verify passes (no hard-coded check --workspace in engine.rs; roko-graph builds); rcargo test -p roko-graph lib 496 and the example-graph suites, -p roko-execution 55, roko-cli graph_entry_cells and commands::graph tests pass."
+++

## Problem

`registry.register("gate.compile", |_config| Box::new(ShellCell::new("gate.compile", "CompileGate", "cargo", &["check", "--workspace"])))`; the factory ignores `_config`. The real gates live in roko-gate (compile.rs `CompileGate`, test_gate.rs `TestGate`, clippy_gate.rs `ClippyGate`), and plan runs use the workspace's `[[gates.rungs]]` commands instead (verification.rs:1546-1560).

## Why it matters

three meanings of "the compile gate" (roko-gate struct, `[[gates.rungs]]` command, graph ShellCell). The ShellCell always checks the whole workspace (no package scoping, no `CARGO_TARGET_DIR`/env passthrough, no build-slot or compile lock), so a graph using it in a busy workspace contends with plan runs and is slow. Engine audit ENG-03 (`tmp/refactor-2026-12-09/audit/engine.md`).

## Where

crates/roko-graph/src/engine.rs:3223-3263 (doc says "`gate.compile` -- `CompileGate` (cargo check)"), examples/graphs/{single-gate,linear-gates,parallel-gates,observed-cost}.toml

## Current state

Not started: the 2026-12-09 refactor round's engine worker (RD4) did not reach it.

## Plan

re-implement the three kinds as thin factories over `verify.command` with the command taken from the matching `[[gates.rungs]]` entry (by name) when one exists, else today's default; or drop the three kinds and move the examples to `verify.command`. Fix the doc comment to say what runs.

## Done when

The verify passes. The audit's check: `roko graph validate examples/graphs/single-gate.toml` still passes; a unit test that `gate.compile`'s cell runs the configured rung command.

## Notes

Risk: graphs that rely on the exact `cargo check --workspace` default.. Existing: none        reverses: none.
