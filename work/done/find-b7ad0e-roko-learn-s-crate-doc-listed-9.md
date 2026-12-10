+++
id = "find-b7ad0e"
kind = "finding"
title = "roko-learn's crate doc listed 9 of about 60 modules, highlighting internal helpers and none of what Graph runs use; the README described a nonexistent event_subscriber and dead modules"
status = "done"
triage = "verified"
severity = "p3"
size = "S"
subsystem = ["roko-learn"]
created = 2026-12-10
updated = 2026-12-10
last_verified = 2026-12-10
last_verified_rev = "ad6508cc5"
source = "tmp/refactor-2026-12-09/audit/learn.md#LEARN-14"
anchors = ["crates/roko-learn/src/lib.rs", "crates/roko-learn/README.md"]
links = { depends_on = [], blocks = [], related = ["find-e6f156"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -q 'Modules, by who uses them' crates/roko-learn/src/lib.rs && ! grep -q 'Size-based rotation helper' crates/roko-learn/src/lib.rs && ! grep -q 'event_subscriber' crates/roko-learn/README.md && ! grep -q 'roko-runtime has a .RunManifest' crates/roko-learn/src/telemetry/mod.rs"

[closed]
at = 2026-12-10
at_ts = "2026-12-10T21:21:56Z"
commit = "ad6508cc5"
by = "commit trailer"
executor = "claude-agent"
forced = false
evidence = "the roko-learn crate doc maps every module by who uses it; the README follows; the stray latency doc line and the RunManifest mentions are gone. The static [[verify]] passes."
+++

## Problem

roko-learn's crate doc (`src/lib.rs`) listed 9 of about 60 modules: it highlighted internal helpers
(`context_pack_cache`, `pareto`) and named none of the modules Graph runs use (`cascade_router`, `telemetry`,
`self_model`, `homeostasis`, `loop_audit`, `runtime_feedback`). A leftover doc line from a deleted module sat on
`pub mod latency;` ("Size-based rotation helper for append-only JSONL logs."). The README described the crate as
consuming "the orchestrator's signal stream" through an `event_subscriber` module that does not exist, `bandits` as
"Thompson sampling for model/prompt selection", and `routing_extras` as live. Two telemetry doc sentences named
roko-runtime's `RunManifest`, which RE3's XCUT-04 deletes.

## Why it matters

A new reader or agent learned the wrong map of the crate. Audit finding LEARN-14.

## Where

`crates/roko-learn/src/lib.rs` (crate doc), `crates/roko-learn/README.md`,
`crates/roko-learn/src/telemetry/{mod.rs,records.rs}`.

## Current state

Done on branch work/refactor-learn: the crate doc maps every module by who uses it (Graph runs, capture episodes,
views and roko serve, other crates, internal helpers), from a scan of non-test `roko_learn::` imports per crate;
the README follows; the stray line and the `RunManifest` mentions are gone (the latter at RE3's request).

## Plan

Done as above. The audit's other two points are elsewhere: the "P4-xx" labels went with find-f8889a, and the
`wal` doc line was already right on main. CLAUDE.md's long-term priority 2 still says the remaining loops are
staged in spec-7a71d6, which is closed; find-e6f156 now tracks the learning pipelines, and the lead can point that
sentence at it.

## Done when

`[[verify]]` passes and the crate doc reads as a map.

## Notes

The README's usage snippet is older than this item and was not checked against the API.
