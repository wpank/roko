+++
id = "bug-20a8f2"
kind = "bug"
title = "The bug-700d7c overlap test bounded its plans' shell waits by an iteration count and read a check that ran out as gamma never starting"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["roko-cli/graph_execution"]
created = 2026-12-28
updated = 2026-12-29
last_verified = 2026-12-29
last_verified_rev = "912276a63"
source = "audit flaky-tests FLK-08 (refactor round 3, 2026-12-22)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/flaky-tests.md#FLK-08"
anchors = ["crates/roko-cli/src/graph_execution/plan_runner.rs::a_plan_started_during_a_failing_check_does_not_build_on_its_merge"]
links = { depends_on = [], blocks = [], related = ["bug-700d7c"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -q 'const GIVE_UP_SECS: u64 = 300;' crates/roko-cli/src/graph_execution/plan_runner.rs && grep -q 'alpha-gave-up' crates/roko-cli/src/graph_execution/plan_runner.rs && cargo test -p roko-cli --lib a_plan_started_during_a_failing_check_does_not_build_on_its_merge"

[closed]
at = 2026-12-29
at_ts = "2026-12-28T23:15:47Z"
commit = "912276a63"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "912276a63: in plan_runner.rs a_plan_started_during_a_failing_check_does_not_build_on_its_merge, alpha whole-plan check and beta task check wait for each other by wall time (GIVE_UP_SECS, 300 s, via date +%s) and stop as soon as what they wait for exists; a loop that runs out touches alpha-gave-up or beta-gave-up, and the test asserts on those markers first with their own messages. Red first: with GIVE_UP_SECS at 0 the test fails with: beta check gave up after 0 s waiting for alpha whole-plan check to start (variant never committed). Green: passed through rcargo and 5 of 5 more runs of the lib test binary at 16 threads through the cargo runner, about 125 s each; main build of the test takes as long (144 s, run beside them). The verify static part passes."
+++

## Problem

`graph_execution::plan_runner::tests::a_plan_started_during_a_failing_check_does_not_build_on_its_merge` (roko-cli,
bug-700d7c's test) orders three plans with shell loops in their checks: 01-alpha's whole-plan check touches a
marker and polls for 03-gamma's first attempt branch, and 02-beta's task check polls for that marker. Both loops
were bounded by a count, `1200 × sleep 0.05` (alpha's with up to four `git rev-parse` calls per pass), not by
time: how long a pass takes depends on the machine's load. A loop that ran out simply exited 1, so on a loaded
runner the test failed with "gamma's first attempt did not start while alpha's check ran", which reads as the
scheduling regression the test guards against (bug-700d7c), not as a timeout. In CI runs 44545422280 and
44558280110 (2026-11-19) libtest reported the test running for over 60 s before the job hit its time limit.

## Why it matters

The test exercises a real race in plan delivery; a spurious failure would be read as that race coming back.

## Where

`crates/roko-cli/src/graph_execution/plan_runner.rs`, the test's `alpha_check` and `beta_verify` commands and
its assertions.

## Current state

Fixed: both loops are bounded by wall time (`GIVE_UP_SECS`, 300 s, read with `date +%s`) and end as soon as what
they wait for exists, so the deadline costs nothing when the run goes as it should. A check that runs out touches
a marker (`alpha-gave-up`, `beta-gave-up`), and the test asserts on the markers first, each with its own message
("beta's check gave up after 300 s waiting for alpha's whole-plan check to start", "alpha's whole-plan check gave
up after 300 s waiting for gamma's first attempt: gamma never started while alpha's check ran"), before anything
reads the run's outcome.

## Plan

Done as above (the audit's proposal). An event-driven handshake (a FIFO) was not used: alpha's check must not
block on beta, and the attempt branch it waits for is made by roko, not by a script the test controls.

## Done when

The test passes as before and as fast, and with the deadline at 0 s it fails with the gave-up message rather than
"gamma's first attempt did not start". The `[[verify]]` runs it.

## Notes

Found by the round-3 flakiness audit (FLK-08).
