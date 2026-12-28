+++
id = "find-8ce846"
kind = "finding"
title = "roko-neuro appends every affect-tuned context assembly to .roko/learn/context-tuning.jsonl, which nothing reads"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["roko-neuro"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "a9dbfd7cf"
source = "audit orphans ORPH-31 (refactor round 3, 2026-12-22)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/orphans.md#ORPH-31"
anchors = ["crates/roko-neuro/src/context.rs::ContextAssembler::gather"]
lane = "rust-cold"
links = { depends_on = [], blocks = [], related = ["gap-cd657c"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rqwE 'log_context_tuning|ContextTuningRecord|context_tuning_path' crates/roko-neuro/src && cargo test -p roko-neuro --lib context"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T16:45:47Z"
commit = "a9dbfd7cf"
forced = false
evidence = "a9dbfd7cf: deleted roko-neuro context.rs log_context_tuning (the per-assembly append to .roko/learn/context-tuning.jsonl, write errors dropped), ContextTuningRecord, context_source_label (only the writer used it) and the test that checked the log: 164 lines out of crates/. Re-checked at 6cc95ee07 with rg over crates, apps, tools, docs and tests: no reader of the file. gather returns the same chunks. RokoLayout::context_tuning_path (roko-core) left to gap-cd657c; implementation-pr.json out of scope. rcargo check --workspace --all-targets: 0 warnings; rcargo test -p roko-neuro: lib 256, knowledge_workflows 8, property_tests 7 passed."
+++

## Problem

Every context assembly with an affect state appended a line to `.roko/learn/context-tuning.jsonl`
(`ContextAssembler::gather` → `log_context_tuning`, `crates/roko-neuro/src/context.rs`), and nothing reads the file:
`rg -n 'context_tuning|context-tuning|ContextTuningRecord' crates tools docs` found only the writer, its record type,
its test and `RokoLayout::context_tuning_path` (orphans audit ORPH-31, refactor round 3). The write's errors were
dropped (`let _ =`), so a failure was invisible too.

ORPH-31's other file, `.roko/implementation-pr.json` (written by `roko worker`), is out of scope here: the cloud
control plane may read it outside the repo, which needs the deploy owner's answer.

## Why it matters

Goal `tooling`: an unread per-assembly log grows in every workspace.

## Where

`crates/roko-neuro/src/context.rs` (`log_context_tuning`, `ContextTuningRecord`, `context_source_label`, which only
the writer used, and the test `gather_logs_somatic_influence_when_affect_is_present`);
`crates/roko-core/src/layout.rs::context_tuning_path` (roko-core: left for its owner, see Notes).

## Plan

Delete the writer, its record type, its helper and its test. Older workspaces keep their file; nothing reads it.

## Done when

The `[[verify]]` passes and roko-neuro builds and tests clean.

## Notes

`RokoLayout::context_tuning_path` loses its last caller; roko-core was another round-3 worker's crate, so the
accessor is left to gap-cd657c with the other accessors these deletions orphan.
