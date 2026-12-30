+++
id = "bug-5c85b4"
kind = "bug"
title = "roko-cli's serve-lifecycle tests probe 6800-6849 for a free port, release it and pin it in a config seconds later, so two copies of the suite running at once can pick the same port"
status = "open"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["roko-cli/tests", "roko-cli/serve_lifecycle"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
source = "found while fixing flaky-tests FLK-04 (refactor round 3, 2026-12-28)"
anchors = ["crates/roko-cli/tests/serve_lifecycle.rs::free_port", "crates/roko-cli/src/serve_lifecycle.rs::free_test_port"]
links = { depends_on = [], blocks = [], related = ["bug-90043a"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -qF -e 'fn free_port(' -e 'fn free_test_port(' crates/roko-cli/tests/serve_lifecycle.rs crates/roko-cli/src/serve_lifecycle.rs && grep -q 'struct ClaimedPort' crates/roko-cli/tests/serve_lifecycle.rs && cargo test -p roko-cli --test serve_lifecycle && cargo test -p roko-cli --lib -- serve_lifecycle::tests::restart_keeps"
+++

## Problem

Three roko-cli serve-lifecycle tests still find a port by probing and releasing it, in the fixed range 6800-6849
rather than at `:0`:

- `tests/serve_lifecycle.rs::free_port` picks the first port of the range that binds now, and
  `serve_detach_lifecycle_end_to_end` pins it in two projects' `roko.toml` and starts `roko serve --detach` on it
  seconds later (after `git init` and two `roko init`s). Another process that probes the same range in between
  (the same test in another worktree's suite, which this machine's parallel workers run) can take the port first;
  the detach then falls back to a port the OS picks, and the test fails on `first["port"] == pinned`.
- `src/serve_lifecycle.rs::free_test_port` does the same for
  `restart_keeps_a_legacy_serves_port_from_its_url`, which then binds the port itself with `.unwrap()`.
- `restart_keeps_what_the_serve_was_started_with` holds a `:0` listener, drops it and then expects
  `restart_options` to find that port free again.

## Why it matters

The same mechanism as FLK-04 (bug-90043a): a port free when probed can be taken before it is used. The window is
seconds wide in the end-to-end test, and the range is shared by every copy of the suite on the machine.

## Where

`crates/roko-cli/tests/serve_lifecycle.rs::free_port`, `crates/roko-cli/src/serve_lifecycle.rs::free_test_port`
and the three tests above.

## Current state

Open. These tests are about a configured port, so the FLK-04 fix (bind `:0` and read back the port) does not
apply as is: the port has to be in the config before the serve starts, and free when it does.

## Plan

Options: (1) pin the port just before the detach, not before the projects are made, to shrink the window to
milliseconds; (2) when the detach reports a port other than the pinned one, check whether the pinned port is
held by another process and retry the scenario once with a new port, saying so; (3) give each test process its
own slice of the range (for example by its pid) so two copies of the suite never probe the same ports. (3) with
(1) removes the cross-process collision and most of the window.

## Done when

Two copies of `cargo test -p roko-cli --test serve_lifecycle` started together pass, and the lib tests that use
`free_test_port` pass beside them.

## Notes

Found while fixing FLK-04 (refactor round 3, 2026-12-28); left as is there, since a configured port is what these
tests check.
