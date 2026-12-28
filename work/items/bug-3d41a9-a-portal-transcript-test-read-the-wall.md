+++
id = "bug-3d41a9"
kind = "bug"
title = "A portal transcript test read the wall clock twice and expected one exact second, so a second ending between the two reads failed it"
status = "open"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["apps/portal"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
source = "audit flaky-tests FLK-09 (refactor round 3, 2026-12-22)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/flaky-tests.md#FLK-09"
anchors = ["apps/portal/src/components/stream/streamDesign.test.tsx", "apps/portal/src/components/stream/Transcript.tsx::Transcript"]
links = { depends_on = [], blocks = [], related = ["bug-ffb037"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qF \"vi.useFakeTimers({ toFake: ['Date'] })\" apps/portal/src/components/stream/streamDesign.test.tsx && cd apps/portal && npx vitest run src/components/stream/streamDesign.test.tsx"
+++

## Problem

The portal test `the transcript (§5) > counts how long the agent has worked in roko’s duration words (§6), as every
other time reads` (`apps/portal/src/components/stream/streamDesign.test.tsx`) rendered
`<Transcript working={{ sinceMs: Date.now() - 134_000 }} />` and expected `agent working · 2m 14s` exactly. The
test read the wall clock once and the component read it again in its effect (`Date.now() - working.sinceMs`), so a
second that ended between the two reads (a cold vitest worker, the first jsdom render, a loaded runner) made it
read `2m 15s` and fail. No fake timers were set in the file.

## Why it matters

A flaky portal check fails the Portal CI job and costs a rerun, and its failure reads like a duration-formatting
regression (bug-ffb037 added the wording it checks).

## Where

`apps/portal/src/components/stream/streamDesign.test.tsx` (the test and the file's `afterEach`), and
`apps/portal/src/components/stream/Transcript.tsx`, whose effect reads `Date.now()`.

## Current state

Fixed: the test fakes only `Date` (`vi.useFakeTimers({ toFake: ['Date'] })`) and sets one system time, so the test
and the component read the same instant; the file's `afterEach` calls `vi.useRealTimers()`, so a failed assertion
cannot leave the fake clock to the next test. The component is unchanged.

## Plan

Done as above. The alternative the audit offered, accepting `2m 1[45]s` as `runClock.accept.test.tsx` does,
would keep the wall clock in the test.

## Done when

The test reads `2m 14s` however long passes between the two reads: with a 1.5 s stall inserted between the
test's `Date.now()` and the render it passes, where the original fails with `2m 15s`. The `[[verify]]` runs it.

## Notes

Found by the round-3 flakiness audit (FLK-09). The stall used for the check is `Atomics.wait`, a real sleep that no
fake clock touches; it was never committed.
