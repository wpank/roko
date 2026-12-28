+++
id = "bug-c5c5c5"
kind = "bug"
title = "About twenty more writers of roko state hand-roll a fixed-name temp file and rename instead of roko_core::io's atomic write"
status = "open"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "M"
subsystem = ["roko-serve", "roko-learn", "roko-core", "roko-runtime", "roko-cli", "roko-gate", "roko-conductor", "roko-agent"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
source = "found while fixing bug-4d81e5 (refactor round 3, 2026-12-28)"
discovered_from = "item:bug-4d81e5"
anchors = ["crates/roko-serve/src/state.rs", "crates/roko-serve/src/trigger_runtime.rs", "crates/roko-runtime/src/event_log.rs", "crates/roko-runtime/src/process.rs", "crates/roko-cli/src/credentials.rs", "crates/roko-learn/src/skill_library.rs", "crates/roko-gate/src/adaptive_threshold.rs", "crates/roko-agent/src/process/registry.rs"]
links = { depends_on = [], blocks = [], related = ["bug-4d81e5"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rnE 'with_extension\\(\"(json|token|snap|jsonl|toml)\\.tmp\"\\)' crates/ --include='*.rs'"
+++

## Problem

About twenty writers of roko state still replace their files by hand with a fixed staging name
(`path.with_extension("json.tmp")`, `"jsonl.tmp"`, `"toml.tmp"`) and a rename, instead of
`roko_core::io::atomic_write_bytes` / `atomic_write_json`. Two writers of one file share the staging name, so one can
rename the other's half-written file into place, and most skip the file and directory syncs, so a power loss can leave
an empty or missing file. `grep -rnE 'with_extension\("(json|token|snap|jsonl|toml)\.tmp"\)' crates/ --include='*.rs'`
lists them:

- roko-agent `process/registry.rs`; roko-conductor `threshold_learner.rs`; roko-gate `adaptive_threshold.rs`;
- roko-core `job.rs`, `trigger.rs`; roko-runtime `event_log.rs`, `process.rs`;
- roko-learn `homeostasis/controller.rs`, `playbook_rules.rs`, `post_gate_reflection.rs`, `skill_library.rs`
  (`self_model/gate.rs` and `tests/cascade_router_integration.rs` only assert the old staging name is gone);
- roko-serve `routes/deployments.rs`, `routes/learning/homeostasis.rs`, `routes/team.rs`, `state.rs`,
  `trigger_runtime.rs`; roko-cli `commands/trigger.rs`, `credentials.rs`.

## Why it matters

Goal tooling: the same weakness the round-3 durability audit's DUR-05 fixed for the ten writers it listed (bug-4d81e5);
its own `rg` check finds these too. Each is a place where a crash or a concurrent writer leaves a torn or mixed file,
and the copies hide which files are crash-safe.

## Where

The files above. The shared helper is `crates/roko-core/src/io.rs::atomic_write_bytes` (re-exported as
`roko_fs::atomic_write_bytes`/`atomic_write_json`); `atomic_write_owner_only` for files that hold secrets
(`credentials.rs`).

## Current state

Found while fixing bug-4d81e5 (refactor round 3, 2026-12-28) at main 6cc95ee07; not yet checked one by one for a
caller (some may have none, as `TimeoutTracker::save` had).

## Plan

1. For each writer, check it has a production caller; delete the ones that do not, with their tests.
2. Replace the rest with the shared helper, keeping each file's format (pretty or compact JSON) and permissions.
3. Update the tests that assert the old staging name is gone to look for any `.tmp` staging file instead.

## Done when

The grep above finds nothing, and the crates' tests pass; the `[[verify]]` is that grep.
