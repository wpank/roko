+++
id = "gap-52df4c"
kind = "gap"
title = "resources.worktree_max_age_secs is documented as worktree eviction, but nothing reads it"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["roko-core/config"]
created = 2026-10-08
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "fa64bbee0"
source = "stash-triage-2026-10-08 (roko-worktree-archive/2026-10-08-stash-triage/TRIAGE.md)"
discovered_from = "stash triage side finding"
anchors = ["crates/roko-core/src/config/schema.rs::ResourcesConfig", "roko.toml:561"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rn 'worktree_max_age_secs' crates/ --include='*.rs' | grep -v 'roko-core/src/config/schema.rs' | grep -q ."

[closed]
at = 2026-12-30
at_ts = "2026-12-30T16:52:14Z"
commit = "b338b3dfc"
forced = false
evidence = "b338b3dfc (bug-f6d1a3, merged into main as 2314a542f on 2026-12-30) wires the key: a plan run start calls repair_worktree_state with Duration::from_secs(roko_config.resources.worktree_max_age_secs) (crates/roko-cli/src/graph_execution/plan_runner/run_services.rs:478), which removes clean set-aside attempt checkouts of runs no current checkpoint names once untouched that long (orchestrator/worktree/cleanup.rs), and schema.rs now documents the key as exactly that (0 keeps them). The verify grep finds readers outside schema.rs."
+++

## Problem

`ResourcesConfig::worktree_max_age_secs` (`crates/roko-core/src/config/schema.rs`) is documented as the age after
which an idle worktree is evicted "at startup (orphan detection) and during periodic TTL-based eviction", default
86400, but no code reads it: setting it changes nothing.

## Why it matters

Worktrees pile up (285 were found on 2026-10-02, 147 more removed by hand on 2026-10-07). An operator who sets this
key expects eviction that never happens.

## Where

- `crates/roko-core/src/config/schema.rs::ResourcesConfig::worktree_max_age_secs`
- the orphan-worktree cleanup the doc names (post-plan cleanup and startup orphan detection in `roko-cli`).

## Current state

Found by the 2026-10-08 stash triage (`roko-worktree-archive/2026-10-08-stash-triage/TRIAGE.md`, side findings).
Nothing reads the field: `grep -rn worktree_max_age_secs crates/` hits only the schema.

## Plan

Either wire it into the orphan-worktree cleanup (evict clean, merged worktrees older than the age) or remove the key
and its documentation. Wiring it is preferable; removal needs a config migration note.

## Done when

- [ ] The key is read by the cleanup, or it is gone from the schema and docs.
- [ ] `[[verify]]` passes.

## Notes

- 2026-10-26 (roko-recovery, round v7): **crashes now feed this.**
  - Each start-over after a crash keeps the dead attempt's checkout as `.roko/worktrees/attempt-<id>-<run8>` (or
    `-graphrec`), with branch `roko/attempt/attempt-<id>-<run8>` and the dead try's edits. That covers `--fresh`,
    `--force-resume`, serve's resume when it can't continue, and the Run button.
  - Nothing removes them. The kill matrix (`tmp/hermes-roko-v7/roko-recovery/`) leaves one per start-over.
  - Wiring `worktree_max_age_secs` would clear them, once gap-36f3fb saves their edits as a patch.
  - bug-f6d1a3 (p3) tracks the other crash leftovers.

2026-12-22 sweep: still true at 0fce7fe60. f745cea90 (2026-12-10) removed the other unread [resources] cleanup keys and kept worktree_max_age_secs for this item. Its REMOVED_CONFIG_KEYS list (crates/roko-core/src/config/loader.rs:1504) now makes the removal option safe without a migration: an old roko.toml that sets a listed key still loads, with a "was removed" warning.
