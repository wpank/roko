+++
id = "find-7f9c7d"
kind = "finding"
title = "A delivery resumed from Published, after its push and before Delivered, had no test that it publishes nothing again"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["roko-cli/graph_execution"]
created = 2026-12-30
updated = 2026-12-31
last_verified = 2026-12-31
last_verified_rev = "0cecee63a"
source = "audit test-quality TQ-10 (refactor round 4, 2026-12-30), part 1"
discovered_from = "audit:tmp/refactor-2026-12-09/r4/audit/test-quality.md#TQ-10"
anchors = ["crates/roko-cli/src/graph_execution/batch.rs::a_resumed_delivery_continues_after_its_merge", "crates/roko-cli/src/graph_execution/delivery.rs::advance_delivery"]
links = { depends_on = [], blocks = [], related = ["bug-f6d1a3"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -q 'publishes: AtomicUsize' crates/roko-cli/src/graph_execution/batch.rs && grep -rqw 'fn a_resumed_delivery_continues_after_its_merge' crates/roko-cli/src && cargo test -p roko-cli --lib graph_execution::batch::tests::a_resumed_delivery_continues_after_its_merge"

[closed]
at = 2026-12-31
at_ts = "2026-12-31T00:02:06Z"
commit = "0cecee63a"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "batch.rs a_resumed_delivery_continues_after_its_merge: CountingBackend counts publications and its publish succeeds; the table has a publish column and two publishing rows, one at RegressionPassed (moves and publishes once) and one seeded at Published (merges, checks, moves and publishes nothing). Passes; a publish call added to the Published arm of delivery.rs advance_delivery fails it (publishes 2 against 1), reverted. roko-cli suite 4419 passed 0 failed; clippy clean."
+++

## Problem

A delivery whose request publishes (`publish = true`) goes `RegressionPassed -> Published -> Delivered`: it moves the
target, pushes (`GitDeliveryBackend::publish`, a `git push`), records `Published`, then records `Delivered`. A run
that dies between the two records leaves `Published` in the plan's checkpoint, and its resume continues the receipt
(`BatchIntegration::deliver` -> `reconcile`). Nothing tested what that resume does: whether it pushes again (a second
push, or a second pull request once publication opens one) or only records `Delivered`. The batch resume table
(`a_resumed_delivery_continues_after_its_merge`) seeded `Merged`, `RegressionPassed`, `Delivered` and `Conflict`;
delivery.rs's `resume_from_prepared_state` seeds `Prepared`. No test seeded `Published`.

## Why it matters

TQ-10 (round 4 test-quality audit): the crash points between a side effect and its record are where a resume can
do a thing twice. Publication is the one delivery step outside the repository: a second push or pull request
cannot be taken back by roko.

## Where

- `crates/roko-cli/src/graph_execution/batch.rs`: `a_resumed_delivery_continues_after_its_merge` and its
  `CountingBackend`.
- `crates/roko-cli/src/graph_execution/delivery.rs::advance_delivery`: the `Published` arm, which only records
  `Delivered`.

## Current state

Production batch requests set `publish = false` (`BatchIntegration::request`, `partial_request`), so no run
publishes today; the state machine and the backend support it.

## Plan

Count publications on the test backend (`CountingBackend::publishes`; its `publish` succeeds), give the table a
`publish` column, and add two publishing rows: one whose check passed (it moves the batch and publishes once), and
one seeded at `Published` (it moves, merges, checks and publishes nothing).

## Done when

The table has the `Published` row and passes; a resume that publishes again from `Published` fails it. The
`[[verify]]` command passes.

## Notes

Mutation check: a `self.backend.publish(..)` call added to the `Published` arm fails the table (publishes 2
against 1 on the publishing `RegressionPassed` row, 1 against 0 on the `Published` row).
