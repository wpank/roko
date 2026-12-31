+++
id = "bug-8c6119"
kind = "bug"
title = "Seven more writers of roko state stage through a fixed-name temp file that bug-c5c5c5's grep did not match, two of them for the same tasks.toml"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "M"
subsystem = ["roko-cli", "roko-learn", "roko-gate", "roko-fs", "roko-core"]
created = 2026-12-28
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "c0efcc7a1"
source = "found while fixing bug-c5c5c5 (work/r3-small-followups, 2026-12-28)"
discovered_from = "item:bug-c5c5c5"
anchors = ["crates/roko-cli/src/plan_authoring.rs::save_plan_source", "crates/roko-cli/src/task_parser.rs::write", "crates/roko-learn/src/efficiency.rs", "crates/roko-gate/src/audit/hidden.rs", "crates/roko-cli/src/state_hub_ipc.rs::write_owner_only", "crates/roko-fs/src/file_substrate.rs::compact", "crates/roko-core/src/layout.rs"]
links = { depends_on = [], blocks = [], related = ["bug-c5c5c5", "bug-4d81e5"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rnE 'join\\(\"\\.tasks\\.toml\\.tmp\"\\)|with_extension\\(\"tmp\"\\)|\\.\\{META_FILE\\}\\.tmp|tmp\\.push\\(\"\\.tmp\"\\)' crates/ --include='*.rs'"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T15:49:48Z"
commit = "c0efcc7a1"
executor = "claude-agent"
via = "work-batch"
size = "M"
claimed_at = "2026-12-30T13:36:54Z"
forced = false
evidence = "93972cdbf to c0efcc7a1, one commit per crate (roko-core, roko-fs, roko-gate, roko-learn, roko-cli): the seven fixed-name staging writers go through roko_core::io, contents, paths and permissions unchanged: the plan editor save (save_plan_source) and TasksFile::write, which shared <plan>/.tasks.toml.tmp, through atomic_write_bytes; the hub token and socket pointer (state_hub_ipc write_owner_only, which deleted a fixed <file>.tmp first) through atomic_write_owner_only; a hidden suite meta.json through atomic_write_owner_only; the efficiency gate_passed patch pass (efficiency.tmp) through atomic_write_bytes; FileSubstrate::compact (signals.jsonl.tmp) and the layout migration (episodes.jsonl.v3.tmp, VERSION.tmp and the quarantine <file>.tmp) through atomic_write_bytes_async, since no lock makes either single-writer (compaction runs outside the writer mutex; ensure_dirs runs the migration from every LearningRecorder::open_for_project). Red first: saving_a_plan_leaves_another_writers_staging_file_alone, writing_leaves_another_writers_staging_file_alone and hub_token_write_leaves_another_writers_staging_file_alone failed on main (the planted stage consumed or deleted) and pass now; the verify grep found 5 lines on main and finds none now. rcargo test: roko-core, roko-fs, roko-neuro, roko-learn, roko-gate, roko-dreams 4360 passed 0 failed; roko-cli 4426 passed 0 failed 23 ignored; roko-serve 1170 passed 0 failed; clippy -D warnings and nightly fmt clean. Not moved: the hand copies that already stage under unique names (item plan step 2, left for the lead)."
+++

## Problem

Seven more writers of roko state replace a file through a fixed-name staging file and a rename, outside the grep
bug-c5c5c5 used (`with_extension("<ext>.tmp")`), so it did not list them:

- `crates/roko-cli/src/plan_authoring.rs::save_plan_source` (the editor's save, `PUT /api/plans/{id}/source`) and
  `crates/roko-cli/src/task_parser.rs::TasksFile::write` both stage a plan's `tasks.toml` in the same
  `<plan>/.tasks.toml.tmp`, unsynced: two writers of one plan can rename each other's half-written file into place,
  and a power loss can leave an empty `tasks.toml`.
- `crates/roko-learn/src/efficiency.rs` (the patch pass over `efficiency.jsonl`): `path.with_extension("tmp")`.
- `crates/roko-gate/src/audit/hidden.rs::save` (a hidden suite's `meta.json`): `.meta.json.tmp` written owner-only,
  then renamed, unsynced.
- `crates/roko-cli/src/state_hub_ipc.rs::write_owner_only` (the hub token): deletes a fixed `<file>.tmp`, then
  `create_new` with mode 0600, the hand copy of `atomic_write_owner_only` that bug-4d81e5 removed from
  `endpoint.rs::write_token` (a second writer deletes the first's staging file).
- `crates/roko-fs/src/file_substrate.rs::compact` (`signals.jsonl.tmp`) and `crates/roko-core/src/layout.rs`'s
  migration (`episodes.jsonl.v3.tmp`, `VERSION.tmp`): check whether a lock already makes them single-writer before
  moving them.

## Why it matters

Goal tooling: the same weakness bug-4d81e5 and bug-c5c5c5 removed from thirty other writers. The two `tasks.toml`
writers share one staging name for the same file, the case the shared helper exists for.

## Where

The files above. The shared helper is `crates/roko-core/src/io.rs::atomic_write_bytes` (`atomic_write_owner_only`
for a file only its owner may read).

## Current state

Found while fixing bug-c5c5c5 (work/r3-small-followups, 2026-12-28) by a wider grep (`"\.tmp"`, `\.tmp\.\{`). Other
hand copies of the helper use unique staging names, so they do not share staging state, but they duplicate it:
`roko-serve` `routes/meta.rs`, `routes/registries.rs`; `roko-agent` `safety/taint_propagation.rs`; `roko-core`
`immune.rs`; `roko-cli` `commands/run_index.rs`, `runner/extension_registry.rs`,
`graph_task_dispatch/attempt_workspace.rs`; `roko-gate` `artifact_store.rs`. `roko-learn/src/wal.rs` stages a
segment under a unique name on purpose (it locks it before publishing it) and is not one of them.

## Plan

1. Move each fixed-name writer above onto `roko_core::io` (owner-only where the file is a secret), keeping its format
   and permissions; one commit per crate, as bug-c5c5c5 did.
2. Decide with the lead whether the unique-name copies move too (they duplicate the helper; none shares staging
   state).

## Done when

The `[[verify]]` grep finds none of the fixed staging names, and the crates' tests pass.
