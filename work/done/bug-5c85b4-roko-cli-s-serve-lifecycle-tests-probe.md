+++
id = "bug-5c85b4"
kind = "bug"
title = "roko-cli's serve-lifecycle tests probe 6800-6849 for a free port, release it and pin it in a config seconds later, so two copies of the suite running at once can pick the same port"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["roko-cli/tests", "roko-cli/serve_lifecycle"]
created = 2026-12-28
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "3b3a1d899"
source = "found while fixing flaky-tests FLK-04 (refactor round 3, 2026-12-28)"
anchors = ["crates/roko-cli/tests/serve_lifecycle.rs::free_port", "crates/roko-cli/src/serve_lifecycle.rs::free_test_port"]
links = { depends_on = [], blocks = [], related = ["bug-90043a"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -qF -e 'fn free_port(' -e 'fn free_test_port(' crates/roko-cli/tests/serve_lifecycle.rs crates/roko-cli/src/serve_lifecycle.rs && grep -q 'struct ClaimedPort' crates/roko-cli/tests/serve_lifecycle.rs && cargo test -p roko-cli --test serve_lifecycle && cargo test -p roko-cli --lib -- serve_lifecycle::tests::restart_keeps"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T15:30:37Z"
commit = "42f2ea7b2"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-30T13:38:15Z"
forced = false
evidence = "42f2ea7b2: serve_detach_lifecycle_end_to_end claims its configured port (ClaimedPort: a port of 6800-6849 taken only while the test holds a listener on its twin, 1000 up, which no other copy of the suite can bind) and pins it just before the first detach, after the projects are made; free_port and free_test_port are gone. restart_options takes the check of whether the old port comes free, so the two restart lib tests hold a port bound at :0 for the taken case and answer free themselves for the free case. A configured port cannot come from port 0 (it is in roko.toml before the serve starts, and a restart moves the serve back onto it); CONTRIBUTING.md Ports names the exception. Red first: two copies of the test, the second started once the first had made its first project: before, the second failed 3 of 3 (port 49352 against pinned 6800); after, both pass 3 of 3, and started together (serves on 6800 and 6801, twins on 7800 and 7801). cargo test -p roko-cli --test serve_lifecycle: 2 passed; --lib serve_lifecycle: 17 passed. clippy (CI form) and nightly fmt clean. The verify static part passes."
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
