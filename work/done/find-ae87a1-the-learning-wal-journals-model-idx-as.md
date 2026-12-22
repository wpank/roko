+++
id = "find-ae87a1"
kind = "finding"
title = "The learning WAL journals model_idx as unwrap_or(0) for a model the router doesn't track, a field recovery never reads, so a future reader would credit model 0"
status = "done"
triage = "verified"
severity = "p3"
size = "S"
subsystem = ["roko-learn/wal"]
created = 2026-12-10
updated = 2026-12-16
last_verified = 2026-12-16
last_verified_rev = "6aad49787"
source = "tmp/refactor-2026-12-09/audit/learn.md#LEARN-12"
anchors = ["crates/roko-learn/src/wal.rs::WalEntry", "crates/roko-learn/src/runtime_feedback/mod.rs"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn wal_records_no_model_index_for_an_unknown_slug' crates/roko-learn/src && cargo test -p roko-learn --lib wal_records_no_model_index_for_an_unknown_slug"

[closed]
at = 2026-12-16
at_ts = "2026-12-16T19:23:15Z"
commit = "6aad49787"
executor = "claude-agent"
via = "manual"
size = "S"
claimed_at = "2026-12-16T18:23:50Z"
forced = false
evidence = "crates/roko-learn/src/wal.rs: CascadeObservation and ModelCallObservation carry model_idx as Option<usize> (serde default, skipped when None), so old segments parse, an entry with no index omits the field, and no writer can journal a made-up index 0; model_call_feedback.rs ModelCallJournal writes Some(index) for a tracked slug only (older binaries require the field, so it is kept where known); recovery still finds the index by slug. The unwrap_or(0) writer itself went with cac9b3b3a (find-e6f156). Verify: cargo test -p roko-learn --lib wal_records_no_model_index_for_an_unknown_slug (1 passed): an untracked slug journals nothing, a tracked one its own index, an unindexed entry serializes without the field, an old model_idx 0 line parses to Some(0). roko-learn lib 1255 and integration tests pass; clippy and fmt clean."
+++

## Problem

The learning WAL journals `model_idx: usize` on `CascadeObservation` and `ModelCallObservation`
(`crates/roko-learn/src/wal.rs`), written as `self.cascade_router.model_index_for_slug(&slug).unwrap_or(0)`
(`runtime_feedback/mod.rs`, the cascade update in `record_completed_run`). Recovery ignores the field: it matches
`{ model_slug, context_features, reward, success, category, .. }` and replays by slug. So a slug the router doesn't
track is journaled as index 0, which would credit model 0 if anything ever read the field.

## Why it matters

A write-only field with a wrong-on-miss default is a trap for the next WAL consumer. Audit finding LEARN-12
(`tmp/refactor-2026-12-09/audit/learn.md`).

## Where

`crates/roko-learn/src/wal.rs` (`WalEntry::CascadeObservation`, `WalEntry::ModelCallObservation`),
`crates/roko-learn/src/runtime_feedback/mod.rs` (the `unwrap_or(0)` writers and `recovered_observation`).

## Current state

Unchanged as of 2026-12-10 (de3698b09). 2026-12-16: the `unwrap_or(0)` writer went with cac9b3b3a (find-e6f156: the
capture path no longer trains the router), so nothing writes `CascadeObservation`; the one writer left,
`ModelCallJournal::journal_and_apply`, skips an untracked slug. The field was still a bare `usize` that recovery never
reads and that names an index in the writing router's own slug list.

## Plan

Make `model_idx` an `Option<usize>` with `#[serde(default, skip_serializing_if = "Option::is_none")]`: old WAL segments
keep parsing; write `Some(idx)` when the router knows the slug and omit it otherwise. Older binaries that read a new
segment need the field present, so keep writing it for known slugs. A WAL round-trip test with an unknown slug shows no
index 0 (`wal_records_no_model_index_for_an_unknown_slug`).

## Done when

`[[verify]]` passes and no writer uses `unwrap_or(0)` for a model index.

## Notes

`.roko/learn` WAL segments are read by older and newer binaries alike.
