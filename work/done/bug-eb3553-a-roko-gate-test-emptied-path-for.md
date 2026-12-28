+++
id = "bug-eb3553"
kind = "bug"
title = "A roko-gate test emptied PATH for the whole test process while the tests beside it spawned sh, cargo and git through it"
status = "done"
triage = "verified"
severity = "p2"
goal = "tooling"
size = "S"
subsystem = ["roko-gate/compile"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "b27e91d68"
source = "audit flaky-tests FLK-01 (refactor round 3, 2026-12-22)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/flaky-tests.md#FLK-01"
anchors = ["crates/roko-gate/src/compile.rs::CompileGate", "crates/roko-gate/src/payload.rs::is_available_to"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rn 'set_var(\"PATH\"' crates/ --include='*.rs' && grep -q 'fn is_available_to' crates/roko-gate/src/payload.rs && grep -qw 'fn a_commands_own_path_decides_whether_its_program_is_available' crates/roko-gate/src/payload.rs && cargo test -p roko-gate --lib -- --test-threads 16 compile::tests payload::tests::a_commands_own_path_decides_whether_its_program_is_available"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T14:06:13Z"
commit = "086e78988"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "086e78988: BuildSystem::is_available_to(cmd) looks the program up on the PATH the command sets, or on the process PATH when it sets none, and CompileGate asks it after building its command and check environment. compile_gate_fails_when_build_tool_not_on_path gives its payload PATH=(an empty temp dir) through GatePayload::with_env, so no set_var(\"PATH\") is left in crates/ (grep finds none), and a unit test covers is_available_to. Red first: main compile tests beside a temporary canary test that spawned sh in a loop for 1.5 s, 80 runs at 16 threads: the canary failed in 17 runs (for example 23 of 243 spawns of sh failed). The same canary beside the new tests: 40 of 40 runs passed; the canary was never committed. The verify static part passes; its cargo step tests (compile::tests and the payload test) passed 40 of 40 and 10 of 10 runs at 16 threads. Suites under rcargo for roko-core, roko-gate, roko-runtime, roko-agent-server, roko-learn, roko-agent and roko-cli: 10945 passed, 0 failed, 60 ignored (163 binaries, doctests included); clippy -D warnings clean; nightly fmt."
+++

## Problem

`compile::tests::compile_gate_fails_when_build_tool_not_on_path` (roko-gate) set `PATH=""` for the whole test
process with `std::env::set_var`, ran the compile gate, then put `PATH` back. Its SAFETY comment said the test was
single-threaded. Its tokio runtime was, but libtest runs it beside the rest of roko-gate's lib tests on other
threads, and those spawn `sh`, `cargo` and `git` through `PATH` (the shell, test, clippy, rung and verify-chain
gates). While `PATH` was empty, any of those spawns failed with ENOENT, and that test reported a spurious gate
failure ("spawn failed: No such file or directory").

The test could not do otherwise: `CompileGate` asked `BuildSystem::is_available()`, which reads roko's own `PATH`,
not the `PATH` its command runs with.

## Why it matters

A nondeterministic failure in roko-gate's lib suite whose message points at the gate under test, not at the test
that caused it. The window was short (one gate check), but it opened on every run, and grew with every
process-spawning test added beside it. `setenv` racing a C `getenv` on another thread is also undefined behaviour
on glibc.

## Where

- `crates/roko-gate/src/compile.rs::CompileGate` (`verify`): checks the build tool is available.
- `crates/roko-gate/src/payload.rs::BuildSystem` (`is_available`, `is_available_to`).
- The test: `crates/roko-gate/src/compile.rs`, `compile_gate_fails_when_build_tool_not_on_path`.

## Current state

Fixed on branch `work/r3-flakes-env`. `BuildSystem::is_available_to(&std::process::Command)` looks the program up
on the `PATH` the command sets (the check environment always sets one), or on roko's when it sets none. The
compile gate builds its command and its check environment first, then asks that, so a payload that gives its check
a `PATH` of its own is checked against that one. In production nothing sets one, so the gate behaves as before
(an environment that cannot be set up now fails the gate before the availability check, with its own reason).

The test gives its payload `PATH=<an empty temp dir>` through `GatePayload::with_env`; the process's `PATH` is
never touched, and no `set_var("PATH"…)` is left in `crates/`. The other gates (test, clippy, property,
generated-test, integration) still ask `is_available()`: none of their tests changes `PATH`.

## Plan

1. `BuildSystem::is_available_to(cmd)`; `is_available()` shares its lookup.
2. `CompileGate::verify`: availability after `apply_env`, asked of the command.
3. The test sets the command's `PATH` through the payload; delete `#[allow(unsafe_code)]` and both `set_var` calls.
4. A unit test of `is_available_to` (own `PATH` with and without the tool, `PATH` removed, none set).

## Done when

`grep -rn 'set_var("PATH"' crates/` finds nothing, and the compile and payload tests pass. The `[[verify]]` checks
both.

## Notes

Found by the round-3 flakiness audit (FLK-01), which read the code statically; re-checked against 552af8dad. The
audit's first proposal (pass `PATH` in `extra_env`) did not work alone: the gate's availability check read the
process's `PATH`, not the command's, so the check had to move after the command's environment.
