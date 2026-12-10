+++
id = "find-7574ec"
kind = "finding"
title = "gate-thresholds.json had two unlocked whole-file writers next to GateThresholds::update_locked (LearningRuntime's snapshot flush and runner/persist.rs's save wrappers), which only tests reached"
status = "done"
triage = "verified"
severity = "p2"
size = "S"
subsystem = ["roko-cli/runner"]
created = 2026-12-10
updated = 2026-12-10
last_verified = 2026-12-10
last_verified_rev = "fdf07ba5a"
source = "tmp/refactor-2026-12-09/audit/learn.md#LEARN-13"
anchors = ["crates/roko-cli/src/runner/persist.rs::GateThresholds::update_locked", "crates/roko-learn/src/runtime_feedback/records.rs::UpdateFrequency", "crates/roko-learn/src/wal.rs::WalEntry"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rqE 'flush_gate_thresholds_json|with_gate_thresholds|save_gate_thresholds|gate_thresholds_due|wal_append_gate_threshold|gate_thresholds_every_n' crates/ && cargo test -p roko-learn --lib runtime_feedback"

[closed]
at = 2026-12-10
at_ts = "2026-12-10T20:39:39Z"
commit = "fdf07ba5a"
by = "commit trailer"
executor = "claude-agent"
forced = false
evidence = "fdf07ba5a: the snapshot flush, its cadence and input field, the WAL append and the persist.rs save wrappers are deleted; GateThresholds::save, load and load_or_default are test-only, so update_locked is the one writer. A demonstration test showed the lost update first (left 1, right 2). The grep in [[verify]] is empty; roko-learn lib 1302 passed."
+++

## Problem

`.roko/learn/gate-thresholds.json` had one locked writer and two unlocked whole-file writers:

- live: `GateThresholds::update_locked` (roko-cli `runner/persist.rs`), a read-modify-write under the file's sibling
  lock, which Graph verify runs use (`graph_task_dispatch/gate_learning.rs`); roko-acp's locked transaction is the other
  locked writer;
- unlocked: `LearningRuntime::flush_gate_thresholds_json` with its cadence in `record_completed_run`
  (`UpdateFrequency::gate_thresholds_every_n`, `CompletedRunInput::with_gate_thresholds`), plus
  `wal_append_gate_threshold`, which journaled updates nothing replays;
- unlocked: `runner/persist.rs`'s `load_gate_thresholds`/`save_gate_thresholds` around `GateThresholds::save`.

Only tests reached the unlocked writers. A caller that picked one would overwrite the file whole and drop any update a
Graph run made since its snapshot. A demonstration test (not kept) showed it: a locked writer set rung 0's count to 2,
then the snapshot flush wrote the stale 1 back ("the locked update survives": left 1, right 2).

## Why it matters

A dead API that looks like the way to persist thresholds is a lost-update trap (the shape bug-9c88ac fixed for the
cascade router). Audit finding LEARN-13.

## Where

`crates/roko-learn/src/runtime_feedback/{mod.rs,records.rs}`, `crates/roko-learn/src/wal.rs` (`WalEntry::GateThresholdUpdate`),
`crates/roko-cli/src/runner/persist.rs`.

## Current state

Fixed on branch work/refactor-learn.

## Plan

Delete the snapshot flush, its cadence and input field, the WAL append and the `LearningUpdate` flags; delete the
persist.rs wrappers; make `GateThresholds::save` test-only. Keep `WalEntry::GateThresholdUpdate` so segments an older
binary wrote still parse (replay already skips it).

## Done when

The grep in `[[verify]]` finds none of the removed names and roko-learn's runtime_feedback tests pass.

## Notes

`gate-thresholds.json`'s format is unchanged.
