+++
id = "bug-f61fca"
kind = "bug"
title = "A raised plan ceiling whose checkpoint commit failed stays in the shared committed state, so the next record's commit writes the raise that persist_raised_ceiling said was not kept"
status = "done"
triage = "verified"
severity = "p3"
goal = "core"
size = "S"
subsystem = ["roko-cli/graph_checkpoint"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "e842ee91a"
source = "found while fixing bug-4026d8 (refactor round 3, 2026-12-28)"
discovered_from = "item:bug-4026d8"
anchors = ["crates/roko-cli/src/graph_checkpoint/commit.rs::commit_cost", "crates/roko-cli/src/graph_checkpoint/cost.rs::persist_raised_ceiling"]
links = { depends_on = [], blocks = [], related = ["bug-4026d8"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn a_raise_whose_commit_failed_is_not_written_later' crates/roko-cli/src/ && cargo test -p roko-cli --lib graph_checkpoint::tests::a_raise_whose_commit_failed_is_not_written_later"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T18:07:57Z"
commit = "744474c98"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "744474c98: CheckpointCommits::commit_cost (crates/roko-cli/src/graph_checkpoint/commit.rs) keeps the spend, reservation and holds counted on a failed write but puts the previous raised ceiling back in the shared committed generation, so the next commit that lands (an Activity record) writes the ceiling as last committed; the module docs say a ceiling takes effect only once its write lands. Red first: a_raise_whose_commit_failed_is_not_written_later read Some(200000) from the manifest after the record commit; it reads None now, the spend still counted. Checks: cargo test -p roko-cli, all 80 test binaries: 4426 passed, 0 failed, 23 ignored (learning_wiring_census 4/4); clippy -D warnings on the ten crates and nightly fmt clean."
+++

## Problem

`GraphCostLedgerCheckpoint::persist_raised_ceiling` (`graph_checkpoint/cost.rs`) says "a raise that cannot be
committed is not kept": when the commit fails it puts the old ceiling back in the ledger. But
`CheckpointCommits::commit_cost` (`graph_checkpoint/commit.rs`) has already set
`state.committed.raised_ceiling_micro_usd` to the new ceiling before its manifest write, and a failed write leaves it
there. The next commit that succeeds (an Activity record's, usually) then writes the raised ceiling into the
manifest; the next cost commit writes the old one again. A crash in between leaves a checkpoint whose resume takes a
raise the operator was told failed (`roko plan budget raise`, backlog 2118).

## Why it matters

Goal core, low severity: the budget ceiling is a safety limit, and it should never be higher on disk than what the
operator saw accepted. Found while fixing bug-4026d8, which made a failed write leave the manifest's own changes
uncommitted but kept what `committed` counts (records and spend) on purpose.

## Where

- `crates/roko-cli/src/graph_checkpoint/commit.rs::commit_cost`: updates the shared committed cost before the write.
- `crates/roko-cli/src/graph_checkpoint/cost.rs::persist_raised_ceiling`: reverts only its own copy.

## Plan

In `commit_cost`, keep the spend, reservation and holds counted on a failed write (money spent stays spent), but
apply the raised ceiling only once the write lands: write a copy of `committed` with the new ceiling and store the
ceiling in `state.committed` after success, or restore the previous ceiling on error.

## Done when

A test raises the ceiling while the manifest cannot be written (a non-empty directory in its place, as
`a_mark_whose_write_failed_is_written_by_the_next_one` does), clears the way, commits a record, and reads the old
ceiling from the manifest; the `[[verify]]` runs it.
