+++
id = "bug-e7dd35"
kind = "bug"
title = "The check-environment probe fails on a machine with sccache on PATH: assert_check_env refuses any RUSTC_WRAPPER, and a rung's gate payload sets RUSTC_WRAPPER=sccache itself, so rung_and_fix_commands_get_the_check_environment fails cargo test --workspace on a Mac with Homebrew's sccache"
status = "done"
triage = "verified"
severity = "p2"
goal = "tooling"
size = "S"
subsystem = ["roko-cli", "roko-gate"]
created = 2026-12-07
updated = 2026-12-09
last_verified = 2026-12-07
last_verified_rev = "729de18f7"
source = "the lead's local pre-commit run for bug-7139cc on 2026-12-07 (macOS, Homebrew sccache on PATH)"
discovered_from = "agent:team-lead (round v8)"
anchors = ["crates/roko-cli/src/check_env_probe.rs::assert_check_env", "crates/roko-gate/src/check_env_probe.rs::assert_check_env", "crates/roko-cli/src/runner/gate_dispatch.rs::sccache_available"]
lane = "rust-cold"
links = { depends_on = [], blocks = [], related = ["bug-62b77a", "bug-7139cc"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -q \"the stand-in cargo-llvm-cov run_child set\" crates/roko-cli/src/check_env_probe.rs && grep -q \"the stand-in cargo-llvm-cov run_child set\" crates/roko-gate/src/check_env_probe.rs && grep -q \"fn rung_and_fix_commands_get_the_check_environment\" crates/roko-cli/src/runner/gate_dispatch.rs && d=$(mktemp -d) && touch \"$d/sccache\" && chmod +x \"$d/sccache\" && PATH=\"$d:$PATH\" cargo test -p roko-cli --lib -- --exact runner::gate_dispatch::tests::rung_and_fix_commands_get_the_check_environment"
superseded = "2026-12-09: 0ddfb8744 (find-7600ab) replaced the probe's allowance for a wrapper roko sets with a strict assertion that a check gets no rustc wrapper at all, since roko no longer sets RUSTC_WRAPPER=sccache; the string this greps went with the allowance. The rung probe with sccache on PATH is the new verify."
superseded_by = "0ddfb8744"

[[verify]]
command = "grep -q \"a rustc wrapper reached the check\" crates/roko-cli/src/check_env_probe.rs && grep -q \"a rustc wrapper reached the check\" crates/roko-gate/src/check_env_probe.rs && grep -q \"fn rung_and_fix_commands_get_the_check_environment\" crates/roko-cli/src/runner/gate_dispatch.rs && d=$(mktemp -d) && touch \"$d/sccache\" && chmod +x \"$d/sccache\" && PATH=\"$d:$PATH\" cargo test -p roko-cli --lib -- --exact runner::gate_dispatch::tests::rung_and_fix_commands_get_the_check_environment"

[closed]
at = 2026-12-07
at_ts = "2026-12-07T11:30:50Z"
commit = "729de18f7"
forced = false
evidence = "729de18f7: assert_check_env (crates/roko-cli/src/check_env_probe.rs and its roko-gate twin) now asserts that the check RUSTC_WRAPPER is not the stand-in cargo-llvm-cov run_child set, instead of refusing any wrapper; a rung payload sets RUSTC_WRAPPER=sccache itself where sccache is on PATH. Red first: with a stand-in sccache on PATH the old helper failed runner::gate_dispatch::tests::rung_and_fix_commands_get_the_check_environment, and the [[verify]] passes now. A mutant rung payload passing the inherited wrapper through still fails it. With Homebrew sccache on PATH every check_env probe passes: roko-cli 14, roko-gate 6. fmt passes."
+++

## Problem

On a machine with `sccache` on `PATH` (Homebrew puts it in `/opt/homebrew/bin`), `cargo test --workspace` fails two
roko-cli tests: `runner::gate_dispatch::tests::rung_and_fix_commands_get_the_check_environment` and the child test it
runs, `rung_and_fix_check_env_child`. Both fail with "a rung's verify step: cargo-llvm-cov's rustc wrapper reached the
check" (`check_env_probe.rs`, `assert_check_env`).

The wrapper the check saw is not cargo-llvm-cov's. A rung's gate payload sets `RUSTC_WRAPPER=sccache` itself whenever
`sccache` is on `PATH` (`gate_dispatch.rs`, `sccache_available()`), and `assert_check_env` asserts that no
`RUSTC_WRAPPER` reached the check at all. With `/opt/homebrew/bin` taken off `PATH`, both tests pass. Linux CI has no
sccache, so CI passes.

## Why it matters

- `cargo test --workspace` is a mandatory pre-commit check (CLAUDE.md). On a Mac with Homebrew's sccache it fails
  every time, so a real failure is easy to miss among the expected ones.
- The probe exists to check bug-62b77a's rule: no check inherits cargo-llvm-cov's wrapper. A wrapper that roko picks
  for its own gates, such as sccache, is allowed by that rule; `is_coverage_wrapper` keeps a person's sccache too.
- Goal: tooling. Related: bug-62b77a (the rule), bug-7139cc (the run that found this).

## Where

- `crates/roko-cli/src/check_env_probe.rs::assert_check_env` and its twin
  `crates/roko-gate/src/check_env_probe.rs::assert_check_env`, identical apart from the first doc line: the
  `!env.contains_key("RUSTC_WRAPPER")` assertion.
- `crates/roko-cli/src/runner/gate_dispatch.rs`: the rung payload's `with_env("RUSTC_WRAPPER", "sccache")` when
  `sccache_available()`. Only that path sets a wrapper, so only the gate_dispatch probe fails.

## Current state

`sccache_available()` only checks that a file named `sccache` is on `PATH`, so an empty stand-in reproduces it on any
machine. The other probes (bench, spec red-on-base, plan verify, delivery, audit, and roko-gate's shell and gate_env)
set no wrapper of their own and pass.

## Plan

Assert what bug-62b77a promises: the check's `RUSTC_WRAPPER` is not the stand-in cargo-llvm-cov that `run_child` set
(read from the child's own environment), the way the same function already checks the shared cargo build dirs. Make
the same change in both copies.

## Done when

- With a stand-in `sccache` on `PATH`, the gate_dispatch probe passes (the `[[verify]]` command).
- It still fails when the stand-in cargo-llvm-cov reaches the check.

## Notes

Found by the lead's local pre-commit run for bug-7139cc on 2026-12-07: 18,175 passed and 11 failed. The failures were
these two, plus nine roko-agent doctests that failed to link rustls ("required to be available in rlib format") and
passed when run again.
