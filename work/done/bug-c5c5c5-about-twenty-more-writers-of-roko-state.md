+++
id = "bug-c5c5c5"
kind = "bug"
title = "About twenty more writers of roko state hand-roll a fixed-name temp file and rename instead of roko_core::io's atomic write"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "M"
subsystem = ["roko-serve", "roko-learn", "roko-core", "roko-runtime", "roko-cli", "roko-gate", "roko-conductor", "roko-agent"]
created = 2026-12-28
updated = 2026-12-29
last_verified = 2026-12-29
last_verified_rev = "89cd14415"
source = "found while fixing bug-4d81e5 (refactor round 3, 2026-12-28)"
discovered_from = "item:bug-4d81e5"
anchors = ["crates/roko-serve/src/state.rs", "crates/roko-serve/src/trigger_runtime.rs", "crates/roko-runtime/src/event_log.rs", "crates/roko-runtime/src/process.rs", "crates/roko-cli/src/credentials.rs", "crates/roko-learn/src/skill_library.rs", "crates/roko-gate/src/adaptive_threshold.rs", "crates/roko-agent/src/process/registry.rs"]
links = { depends_on = [], blocks = [], related = ["bug-4d81e5"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rnE 'with_extension\\(\"(json|token|snap|jsonl|toml)\\.tmp\"\\)' crates/ --include='*.rs'"

[closed]
at = 2026-12-29
at_ts = "2026-12-28T23:09:39Z"
commit = "89cd14415"
forced = false
evidence = "0e6bc030a to 89cd14415, one commit per crate (roko-agent, roko-cli, roko-conductor, roko-core, roko-gate, roko-learn, roko-runtime, roko-serve): the 17 hand-rolled fixed-staging-name writers the grep listed go through roko_core::io (atomic_write_json, atomic_write_bytes and its async form, atomic_write_owner_only for credentials.json), formats, paths and permissions unchanged; ThresholdLearner::save and load_or_new, which only their own test called, are deleted with it; AdaptiveThresholds::save stays (tests of roko-cli and roko-serve seed fixtures with it) and writes through the helper; the two tests that checked the old staging name look for any staging file. None was skipped: no file format or path an older binary depends on changed, since every scanner of these directories reads only .json or .toml files and nothing looks for the old staging names. Red first: the verify grep found 19 lines on main and finds none now; saving_a_binding_leaves_another_writers_staging_file_alone found another writer staging file consumed and passes now. rcargo test: roko-agent 2254, roko-cli 4448 (80 binaries, learning_wiring_census 4/4), roko-conductor 226, roko-core 2039, roko-gate 617, roko-learn 1219, roko-runtime 211, roko-serve 1167, roko-fs 161 passed, 0 failed; workspace clippy -D warnings and nightly fmt clean. Writers outside the grep are bug-8c6119; the dead SkillLibrary and PlaybookRules stores are find-2630b0."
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
