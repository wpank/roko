+++
id = "find-a145ad"
kind = "finding"
title = "The firejail plugin launch's arguments had no test any OS could run, and a confinement test with no launcher skipped silently"
status = "open"
triage = "verified"
severity = "p2"
goal = "tooling"
size = "S"
subsystem = ["roko-cli/runner"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "c95f4bfc7"
source = "audit test-quality TQ-03 (refactor round 4, 2026-12-30)"
discovered_from = "audit:tmp/refactor-2026-12-09/r4/audit/test-quality.md#TQ-03"
anchors = ["crates/roko-cli/src/runner/extension_loader.rs::firejail_args", "crates/roko-cli/src/runner/extension_loader.rs::confinement_available"]
links = { depends_on = [], blocks = [], related = ["gap-d7ac85", "bug-3f3990"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn firejail_args_confine_the_plugin_to_its_worktree' crates/roko-cli/src/runner/ && grep -q 'skipping {test}' crates/roko-cli/src/runner/extension_loader.rs && cargo test -p roko-cli --lib firejail_args_confine_the_plugin_to_its_worktree"
+++

## Problem

The five plugin-confinement tests in `crates/roko-cli/src/runner/extension_loader.rs` return early, silently, when
the host has no confinement launcher (`confinement_available()`), and the firejail argument list was built inline in
the `cfg(target_os = "linux")` arm of `PluginConfinement::command`, so no test on macOS (where verifies run) could
check what Linux runs. bug-3f3990's verify names a firejail argument test that therefore matched nothing on macOS.

## Why it matters

A skip that reads as a pass hides that the Linux sandbox is untested; an argument list only Linux compiles cannot be
checked by the people who fix it on macOS.

## Where

`crates/roko-cli/src/runner/extension_loader.rs`: `PluginConfinement::command` (the Linux arm), the new
`firejail_args`, and the test helper `confinement_available`.

## Current state

Audit finding TQ-03 (`tmp/refactor-2026-12-09/r4/audit/test-quality.md`), confirmed at c95f4bfc7. Installing
firejail in CI and failing CI without a launcher need a CI experiment: that part is gap-d7ac85.

## Plan

1. Build the firejail arguments in `firejail_args`, compiled on Linux and in tests on every OS, which the Linux arm
   calls; test it (`firejail_args_confine_the_plugin_to_its_worktree`).
2. Make `confinement_available()` print `skipping <test>: <reason>` when it returns false; drop
   `PluginConfinement::is_supported`, which only it used.

## Done when

The argument test runs and passes on macOS and fails when an argument changes; a skipped confinement test says so;
the `[[verify]]` passes.

## Notes

bug-3f3990's fix can now test `firejail_args` on any OS.
