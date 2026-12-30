+++
id = "bug-3f3990"
kind = "bug"
title = "The Linux firejail plugin sandbox ignores sandbox.allowed_paths and filesystem_write, which macOS Seatbelt enforces"
status = "open"
triage = "verified"
severity = "p2"
goal = "release"
size = "M"
subsystem = ["roko-cli/runner", "roko-plugin"]
created = 2026-09-29
updated = 2026-12-30
last_verified = 2026-12-22
last_verified_rev = "0fce7fe60"
source = "tmp/cybernetic-harness/workstreams/PROGRESS.md"
discovered_from = "tmp/cybernetic-harness/workstreams/PROGRESS.md (wk-ci2's report on find-8cc7ac)"
anchors = ["crates/roko-cli/src/runner/extension_loader.rs::macos_seatbelt_profile", "crates/roko-cli/src/runner/extension_loader.rs::seatbelt_allowed_roots", "crates/roko-cli/src/runner/extension_loader.rs:297", "crates/roko-plugin/src/manifest.rs"]
lane = "rust-cold"
parent = "spec-ba7bea"
links = { depends_on = [], blocks = [], related = ["find-8cc7ac", "gap-585bd2"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -q -- '--read-only=' crates/roko-cli/src/runner/extension_loader.rs && grep -rqw 'fn firejail_command_enforces_allowed_paths_and_filesystem_write' crates/roko-cli/src/runner/ && cargo test -p roko-cli --lib firejail_command_enforces_allowed_paths_and_filesystem_write"
+++

## Problem

Plugin subprocesses run under kernel confinement (`crates/roko-cli/src/runner/extension_loader.rs`):

- **macOS.** The Seatbelt profile (`macos_seatbelt_profile`, :326-357) allows `file-write*` only when the plugin's capabilities include `filesystem_write`, and then only under the roots derived from `sandbox.allowed_paths` (`seatbelt_allowed_roots`).
- **Linux.** The firejail branch (:249-316) passes `--nonewprivs`, `--noroot`, `--caps.drop=all`, `--seccomp`, `--ipc-namespace`, an nproc limit, `--net=none` when there is no network grant, and `--private=<worktree>`. It never reads `sandbox.allowed_paths` or `capabilities.filesystem_write`.

So on Linux, a plugin that declares no write capability can still write inside its private home (the worktree) and anywhere else firejail leaves writable. Its declared `allowed_paths` limit nothing.

## Why it matters

Secrets and guard (epic spec-ba7bea): the plugin manifest's sandbox fields (`crates/roko-plugin/src/manifest.rs`) promise confinement that only macOS delivers. Linux is where CI and deployed workers run.

## Where

The firejail branch of the launcher in `extension_loader.rs`, next to `macos_seatbelt_profile` and `seatbelt_allowed_roots`.

## Current state

At ad391f99a the two platforms differ as described. No test covers the firejail arguments.

## Plan

1. Map the same policy onto firejail. With no `filesystem_write`, the worktree is read-only (`--read-only=<worktree>`, plus the private home). With `filesystem_write`, only the allowed roots are writable (`--read-only=/` with `--read-write=<root>` per allowed root, or whitelist rules).
2. Factor the policy (writable roots, network) into one function that both platforms render, so they can't drift apart again.
3. Add `firejail_command_enforces_allowed_paths_and_filesystem_write`, a unit test on the built argument list, plus a Linux-only integration test where firejail exists.

## Done when

- [ ] On Linux, a plugin without `filesystem_write` can't write, and one with it can write only under its `allowed_paths`.
- [ ] The `[[verify]]` command passes.

## Notes

- Check the flag semantics against the firejail version CI installs. `--private=` sets the home directory; it doesn't restrict writes elsewhere.

Checked 2026-10-27: 2026-10-26 sweep: still open; the two touching commits only changed manifest.rs doc comments and the PRD-pipeline removal, not the firejail launcher.

2026-12-22 sweep (HEAD 0fce7fe60): still open. The firejail arm is now crates/roko-cli/src/runner/extension_loader.rs:297-322 (inside the launcher's command method) and says outright that firejail gets no per-path write rules (`let _ = sandbox;`); the Seatbelt profile is at :332-361 and seatbelt_allowed_roots at :363.

2026-12-30 (bug-51ed38, round 4's test-quality finding TQ-11): the firejail arguments are built inside the launcher's `#[cfg(target_os = "linux")]` arm, so a test of them written there builds only on Linux, and on macOS, where verify runs, the filter would match no test and pass. `work.py verify` now fails a cargo test step that runs no test (bug-19ced9), so `firejail_command_enforces_allowed_paths_and_filesystem_write` must build on every OS: build the argument list in a plain function, as TQ-03 proposes, and test that. The verify also checks that the launcher passes firejail a `--read-only=` rule, which both cases of step 1 of the Plan need.

2026-12-30 (find-a145ad, r4-test-asserts): still open. The firejail arguments are now built by `firejail_args` in extension_loader.rs, compiled on Linux and in tests on every OS, so the `[[verify]]` test can call it and run on macOS; `firejail_args_confine_the_plugin_to_its_worktree` pins today's list, which carries no `allowed_paths` or `filesystem_write` rule. Running the sandbox itself in CI is gap-d7ac85.
