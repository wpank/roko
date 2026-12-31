+++
id = "gap-d7ac85"
kind = "gap"
title = "CI's Linux runners have no firejail, so the plugin-confinement tests skip there and the Linux plugin sandbox never runs in a test"
status = "open"
triage = "verified"
severity = "p2"
goal = "release"
size = "S"
subsystem = ["roko-cli/runner", "ci"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "c95f4bfc7"
source = "audit test-quality TQ-03 (refactor round 4, 2026-12-30)"
discovered_from = "audit:tmp/refactor-2026-12-09/r4/audit/test-quality.md#TQ-03"
anchors = [".github/workflows/ci.yml", "crates/roko-cli/src/runner/extension_loader.rs::confinement_available", "crates/roko-cli/src/runner/extension_loader.rs::PluginConfinement"]
links = { depends_on = [], blocks = [], related = ["bug-3f3990", "gap-8f8544"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -q 'firejail' .github/workflows/ci.yml && grep -A12 'fn confinement_available' crates/roko-cli/src/runner/extension_loader.rs | grep -q 'var_os(\"CI\")'"
+++

## Problem

The five tests that run a declarative plugin under kernel confinement
(`crates/roko-cli/src/runner/extension_loader.rs`: `discovered_declarative_tool_is_advertised_and_executable`,
`declarative_handler_enforces_its_own_timeout`, `declarative_handler_only_inherits_allowlisted_environment`,
`declarative_handler_stops_at_combined_output_limit`, `declarative_handler_timeout_removes_descendant_processes`)
start with `if !confinement_available() { return; }`. On Linux, `PluginConfinement::detect()` finds a launcher only at
`/usr/bin/firejail` or `/usr/local/bin/firejail`, and no workflow installs firejail (`rg firejail .github/workflows`
is empty). So on CI's Ubuntu runners the five tests skip and count as passed: the Linux confinement path, its
environment allow-list included, has never run in a test. They run on macOS only, through Seatbelt.

Since the test-quality round (TQ-03, r4-test-asserts) a skipped test says so (`skipping <test>: Linux firejail with
seccomp is unavailable at a trusted system path`, shown with `--nocapture`), and the firejail argument list has a
test that runs on every OS (`firejail_args_confine_the_plugin_to_its_worktree`). Neither runs the sandbox.

## Why it matters

Goal release (CI): a CI "passed" for these tests is false on Linux, where deployments and workers run. bug-3f3990
(firejail ignores `allowed_paths` and `filesystem_write`) can be fixed and checked by argument tests, but nothing
shows the launched sandbox behaves as its arguments say.

## Where

- `.github/workflows/ci.yml`: the Test + Clippy job, which installs no firejail.
- `crates/roko-cli/src/runner/extension_loader.rs`: `PluginConfinement::detect` (the trusted launcher paths) and the
  test helper `confinement_available`.

## Current state

Audit finding TQ-03 (`tmp/refactor-2026-12-09/r4/audit/test-quality.md`). The round-4 worker did the parts that need
no CI experiment (the skip line and the cross-platform argument test) and left this part, as the lead asked.

## Plan

1. Install firejail in ci.yml's test job (`sudo apt-get install -y firejail`).
2. Make `confinement_available()` panic when `CI` is set and no launcher exists, so a missing launcher fails CI
   loudly; locally it keeps the skip line.
3. Check the five tests run in CI's log (their skip line gone).

Risk (from the finding): firejail inside GitHub's runner may need `--noprofile` (roko passes it already) and may not
run unprivileged on ubuntu-24.04 or 26.04 (user namespaces, AppArmor's `apparmor_restrict_unprivileged_userns` on
24.04+). Try it on a branch first; if firejail cannot run there, the alternative is a container job with the needed
privileges, or bubblewrap as the Linux launcher.

## Done when

- [ ] CI installs firejail and the five tests run on its Linux runner, with no skip line in the log.
- [ ] Under `CI`, a missing launcher fails the tests.
- [ ] The `[[verify]]` command passes.

## Notes

Will's rule: CI changes go through a branch and a PR; no push from a worker. Related: bug-3f3990, gap-8f8544.
