+++
id = "bug-e59c3d"
kind = "bug"
title = "roko knowledge gc --dry-run removes entries and ignores --threshold; knowledge export and import ignore their filters"
status = "done"
triage = "verified"
severity = "p2"
goal = "core"
size = "S"
subsystem = ["roko-cli/commands"]
created = 2026-12-16
updated = 2026-12-16
last_verified = 2026-12-16
last_verified_rev = "a5f1b8207"
source = "worker R2-5 (refactor round 2, 2026-12-16), found removing NeuroCmd for find-d17472"
discovered_from = "find-d17472"
anchors = ["crates/roko-cli/src/commands/knowledge.rs::dispatch_knowledge", "crates/roko-neuro/src/knowledge_store/gc.rs::gc"]
links = { depends_on = [], blocks = [], related = ["find-d17472"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn knowledge_gc_dry_run_removes_nothing' crates/roko-cli/src/ && cargo test -p roko-cli --bin roko knowledge_gc_dry_run_removes_nothing"

[closed]
at = 2026-12-16
at_ts = "2026-12-16T16:22:29Z"
commit = "34cd63154"
forced = false
evidence = "34cd63154: dispatch_knowledge passes every flag to its operation; gc --dry-run reports KnowledgeStore::gc_candidates (the rule gc removes by) and removes nothing; export and import build their filters from --types and --min-confidence. Red on 69f2bf28c: gc --dry-run --threshold 0.5 removed the 0.02 entry at threshold 0.050. Green: bin test knowledge_gc_dry_run_removes_nothing (dry run keeps 3 entries, gc at 0.5 keeps 1); cargo test -p roko-cli --bin roko 422 passed."
+++

## Problem

`roko knowledge gc --dry-run` removes entries, and `--threshold` is ignored: the knowledge dispatch rebuilt
each command as an internal `NeuroCmd` (find-d17472) and passed `threshold: None, dry_run: false` for `gc`.
Seen on 69f2bf28c with a scratch HOME and a three-entry store (confidence 0.02, 0.3, 0.95):

```
roko knowledge gc --dry-run --threshold 0.5
Knowledge GC for .../.roko/neuro/knowledge.jsonl:
  threshold: 0.050
  before: 3
  after: 2
  removed entries: 1
```

The preview deleted the 0.02 entry, at the default threshold, not 0.5. The same mirror dropped `knowledge
export --min-confidence/--types/--exclude-tags` and `knowledge import --types/--min-confidence`: accepted,
then ignored.

## Why it matters

A person previews a GC to see what it would lose; the preview loses it. Knowledge is learned state that is
costly to rebuild. The ignored export/import filters export or import more than asked for.

## Where

`crates/roko-cli/src/commands/knowledge.rs::dispatch_knowledge` (the `Gc`, `Export` and `Import` arms) and
`cmd_neuro`; `crates/roko-neuro/src/knowledge_store/gc.rs::gc`.

## Current state

Fixed with find-d17472 (one dispatch, each operation its own function taking its flags).

## Plan

Pass every flag through; give `--dry-run` a preview that removes nothing (`KnowledgeStore::gc_candidates`, the
same rule `gc` applies).

## Done when

The verify passes: the test seeds a store, runs the gc dry run and finds every entry still there, then a real
gc at the threshold removes only those below it.

## Notes

Found by worker R2-5 while removing `NeuroCmd` (refactor round 2, 2026-12-16).
