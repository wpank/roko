+++
id = "find-f855ec"
kind = "finding"
title = "ROKO_AGENT_SHARED_TARGET is registered and documented as a grant of the shared Cargo target, but no live code reads it"
status = "done"
triage = "verified"
severity = "p3"
size = "S"
subsystem = ["roko-core/config"]
created = 2026-12-15
updated = 2026-12-16
last_verified = 2026-12-16
last_verified_rev = "d974a2638"
source = "refactor round 2026-12-15, R2-3 dispatch, while deleting the CLI invocation builder (find-30598f)"
discovered_from = "find-30598f"
anchors = ["crates/roko-core/src/config/env_registry.rs", "docs/v2/29-FAST-DEVELOPMENT.md"]
links = { depends_on = [], blocks = [], related = ["find-30598f"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rq 'ROKO_AGENT_SHARED_TARGET' crates/roko-core/src/config/env_registry.rs && ! grep -q 'ROKO_AGENT_SHARED_TARGET=1' docs/v2/29-FAST-DEVELOPMENT.md"

[closed]
at = 2026-12-16
at_ts = "2026-12-16T16:58:41Z"
commit = "d974a2638"
by = "R2-9 sec (refactor round 2)"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-16T15:15:58Z"
forced = false
evidence = "d974a2638: ROKO_AGENT_SHARED_TARGET's registry entry is gone (docs/v2's FAST page was already a stub); registry_covers_every_variable_roko_reads and roko-core lib pass."
+++

## Problem

`roko config env` lists `ROKO_AGENT_SHARED_TARGET` ("In an agent's environment, `1` gives a CLI agent the
repository's own target/ instead of one in its worktree"), and docs/v2/29-FAST-DEVELOPMENT.md ("Advanced
Shared-Target Opt-In") tells an operator to run `ROKO_AGENT_SHARED_TARGET=1 ./dev.sh fast plans/my-plan` to let a
Codex task agent write the repository's shared Cargo target with incremental builds. No live code reads the variable:
its only reader was `shared_target_dir` in dispatch_v2.rs's test-only CLI invocation builder (Runner-v2's spawn path),
which find-30598f deleted (last at 69f2bf28c). Setting it changes nothing; an agent's cargo keeps
`CARGO_INCREMENTAL=0` (`roko_core::child_env::cargo_child_env`, `CargoChild::Agent`).

## Why it matters

A documented operator knob that does nothing; the doc also describes a widening of a Codex sandbox that roko-agent's
`codex_writable_roots` decides on its own terms.

## Where

- crates/roko-core/src/config/env_registry.rs (the `ROKO_AGENT_SHARED_TARGET` entry)
- docs/v2/29-FAST-DEVELOPMENT.md ("Advanced Shared-Target Opt-In")

## Current state

Dead since Runner-v2's `runner/agent_stream.rs` went (RUN-11); the builder that still parsed it was deleted with
find-30598f.

## Plan

Delete the registry entry and the doc section (docs/v2 is not canonical; say there that the opt-in is gone), unless
someone wants the grant back, in which case implement it in roko-agent's CLI adapters with the containment checks the
deleted `shared_target_dir` had (canonical repository `target/`, no symlink escape).

## Done when

The verify passes: the variable is neither registered nor documented as working.

## Notes

roko-core config belongs to another worker in the 2026-12-15 round (R2-1); this item was filed instead of editing it.
