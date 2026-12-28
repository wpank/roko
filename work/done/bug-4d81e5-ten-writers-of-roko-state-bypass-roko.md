+++
id = "bug-4d81e5"
kind = "bug"
title = "Ten writers of .roko state bypass roko_core::io's atomic write with weaker copies, and a Hot Graph checkpoint is set aside unjournaled"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "M"
subsystem = ["roko-learn", "roko-serve", "roko-graph", "roko-neuro", "roko-daimon", "roko-dreams", "roko-cli"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "e842ee91a"
source = "audit durability DUR-05 (refactor round 3, 2026-12-22)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/durability.md#DUR-05"
anchors = ["crates/roko-graph/src/hot.rs::archive_checkpoint_files", "crates/roko-graph/src/checkpoint_files.rs::CheckpointFiles", "crates/roko-serve/src/endpoint.rs::write_token", "crates/roko-learn/src/guarded_commit.rs", "crates/roko-learn/src/self_model/model.rs::save", "crates/roko-daimon/src/lib.rs::persist", "crates/roko-neuro/src/tier_progression.rs::rewrite_jsonl", "crates/roko-dreams/src/routing_advice.rs::save_dream_routing_advice_at", "crates/roko-cli/src/index.rs::rebuild_master_index"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -nE 'with_extension\\(\"(json|token|snap|jsonl)\\.tmp\"\\)' crates/roko-learn/src/prompt_experiment.rs crates/roko-learn/src/self_model/model.rs crates/roko-daimon/src/lib.rs crates/roko-serve/src/endpoint.rs crates/roko-learn/src/guarded_commit.rs crates/roko-neuro/src/tier_progression.rs && ! grep -q 'PAD_STATE_FILENAME' crates/roko-neuro/src/context.rs && ! grep -q 'pub fn save' crates/roko-learn/src/timeout_tracker.rs && grep -q 'atomic_write_bytes' crates/roko-cli/src/index.rs && grep -q 'atomic_write_bytes' crates/roko-dreams/src/routing_advice.rs && grep -q 'CheckpointFiles' crates/roko-graph/src/hot.rs && grep -q 'roko_graph::checkpoint_files' crates/roko-cli/src/graph_checkpoint/set_aside.rs && grep -rqw 'fn a_hot_set_aside_a_crash_cut_short_is_finished' crates/roko-graph/src/ && cargo test -p roko-graph --lib a_hot_set_aside_a_crash_cut_short_is_finished"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T18:08:02Z"
commit = "972e4d41e"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "972e4d41e: the ten writers DUR-05 named replace their files through roko_core::io (prompt overrides, the self-model state, the daimon state, serve.json and registry entries, the serve token through atomic_write_owner_only, guarded-commit snapshots, the heuristics JSONL, dream routing advice, the three indexes); TimeoutTracker::save/load and PadState::persist/load are deleted with their tests; the journaled set-aside moved from roko-cli graph_checkpoint/set_aside.rs into roko_graph::checkpoint_files (the same checkpoint.json.moving record) and Hot Graph checkpoints use it, finishing a move a crash cut short at start. Red first: a_hot_set_aside_a_crash_cut_short_is_finished failed with references missing Activity log; it passes now, as do the plan checkpoint set-aside, put-back and restore tests on the shared code. Checks: cargo test on roko-fs, roko-graph, roko-neuro, roko-learn, roko-daimon, roko-dreams, roko-compose, roko-acp and roko-serve: 4122 passed, 0 failed, 6 ignored (lib, integration and doctests); cargo test -p roko-cli, all 80 test binaries: 4426 passed, 0 failed, 23 ignored (learning_wiring_census 4/4); clippy -D warnings on the ten crates and nightly fmt clean. The other hand-rolled writers are bug-c5c5c5."
+++

## Problem

Ten writers of `.roko/` state replaced their files with hand-rolled copies of `roko_core::io::atomic_write_bytes`
that are weaker than it:

- a fixed staging name and no sync (`path.with_extension("json.tmp")` + `fs::write` + `rename`): prompt overrides
  (`prompt_experiment.rs`), the self-model state (`self_model/model.rs`), the daimon state (`roko-daimon`), and
  serve's `serve.json` and registry entries (`endpoint.rs::write_record`). Two writers of one file share the staging
  name, so one can rename the other's half-written file into place, and a power loss can leave an empty file;
- `endpoint.rs::write_token`, a hand copy of `atomic_write_owner_only` that first deletes the fixed staging file, so
  a second writer deletes the first's;
- a synced file but no directory sync: guarded-commit snapshots (`guarded_commit.rs`) and the heuristics JSONL
  (`tier_progression.rs::rewrite_jsonl`);
- in place: dream routing advice (`routing_advice.rs`) and the plans, research and master indexes (`index.rs`);
- `TimeoutTracker::save/load` and `PadState::persist/load` wrote in place too, with no caller outside their own tests.

roko-graph's Hot Graph checkpoint had its own manifest writer, and set its files aside by renaming them one by one,
unjournaled (`hot.rs::archive_checkpoint_files`): a kill between the renames split the manifest from its log, as
bug-6c84f4 fixed for plan checkpoints.

## Why it matters

Each copy is a place where a crash or a concurrent writer leaves a torn or mixed file that the shared helper already
handles, and the copies hide which files are crash-safe. Found by the round-3 durability audit (DUR-05).

## Where

The ten writers above; `crates/roko-graph/src/hot.rs::write_manifest_atomic`, `archive_checkpoint_files`;
`crates/roko-cli/src/graph_checkpoint/set_aside.rs`, the journaled move bug-6c84f4 added.

## Current state

At main 6cc95ee07 as described.

## Plan

1. Write each through `roko_core::io::atomic_write_bytes` / `atomic_write_json` (`atomic_write_owner_only` for the
   serve token), deleting the copies (`write_static_overrides`, `create_owner_only`).
2. Delete `TimeoutTracker::save/load` and `PadState::persist/load` (no caller but their own tests) with those tests.
3. Move the journaled set-aside into roko-graph (`roko_graph::checkpoint_files`: `PendingMove`, `CheckpointFiles`,
   same `<manifest>.moving` record format, manifest last) and have both plan checkpoints (roko-cli's `set_aside.rs`,
   which keeps only thin wrappers) and Hot Graph checkpoints use it; a Hot Graph start finishes a set-aside a crash
   cut short before anything else. Hot set-aside names become `<file>.bak.<unix ms>`, as plan checkpoints' are.

## Done when

None of the ten files has a hand-rolled staging name or in-place write; a Hot Graph start that finds a half-done
set-aside finishes it under the same stamp; the crates' tests pass. The `[[verify]]` checks the files and runs the Hot
Graph test.

## Notes

The audit's `rg 'with_extension("(json|snap|token)\.tmp")'` also finds about twenty other hand-rolled writers it did
not list (threshold learner, adaptive thresholds, deployments, the process registry, credentials, homeostasis, the
runtime event log, trigger events, team, jobs, serve state, trigger runtime, post-gate reflection, the skill library,
playbook rules); they are filed apart.
