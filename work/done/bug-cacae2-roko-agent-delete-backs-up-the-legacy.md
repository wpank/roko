+++
id = "bug-cacae2"
kind = "bug"
title = "roko agent delete backs up the legacy .roko/engrams.jsonl, which nothing writes, instead of the signal log .roko/signals.jsonl"
status = "done"
triage = "verified"
severity = "p3"
size = "S"
subsystem = ["roko-cli/agents"]
created = 2026-12-17
updated = 2026-12-22
last_verified = 2026-12-22
last_verified_rev = "679462e09"
source = "worker R2-20 (refactor round 2, 2026-12-17), seen while fixing bug-a615fd"
discovered_from = "bug-a615fd"
anchors = ["crates/roko-cli/src/agent_serve.rs::run_agent_delete"]
links = { depends_on = [], blocks = [], related = ["bug-a615fd"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -q 'for_project(&wd).engrams_path()' crates/roko-cli/src/agent_serve.rs && grep -q 'signals_path_with_fallback' crates/roko-cli/src/agent_serve.rs && grep -rqw 'fn agent_lifecycle_delete_backs_up_canonical_files' crates/roko-cli/src && cargo test -p roko-cli --bin roko agent_lifecycle_delete_backs_up_canonical_files"

[closed]
at = 2026-12-22
at_ts = "2026-12-22T19:04:32Z"
commit = "679462e09"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-22T18:20:22Z"
forced = false
evidence = "679462e09: run_agent_delete (crates/roko-cli/src/agent_serve.rs) backs up RokoLayout::signals_path_with_fallback() instead of engrams_path(), so the backup holds .roko/signals.jsonl, or engrams.jsonl only in a workspace whose only log it is. agent_lifecycle_delete_backs_up_canonical_files reads back three backups (signals.jsonl with the episodes, knowledge and confirmations; engrams.jsonl alone; both, where only signals.jsonl is saved): red before the fix (no signals.jsonl in the backup), green after. The verify passes (static part and cargo test -p roko-cli --bin roko agent_lifecycle_delete_backs_up_canonical_files); the 40 agent_serve tests pass; clippy -p roko-cli --no-deps -D warnings is clean"
+++

## Problem

`roko agent delete` stages a backup of the workspace's canonical files before it removes an agent (phase 2,
"Backup", `run_agent_delete` in `crates/roko-cli/src/agent_serve.rs`). The files it copies are
`RokoLayout::engrams_path()` (`.roko/engrams.jsonl`), the episodes, the knowledge store and its confirmations.
`engrams.jsonl` is the signal log's legacy name, which nothing writes any more: roko serve and the daemon write
`.roko/signals.jsonl` (`RokoLayout::signals_path`). So the backup holds no signal log in any workspace without a
leftover legacy file, though the phase reports success. Same class as bug-a615fd (daemon status counted the legacy
file), seen while fixing it.

## Why it matters

A backup that silently leaves out the signal log cannot restore it, and the phase's success says otherwise.

## Where

- `crates/roko-cli/src/agent_serve.rs`: `run_agent_delete`, the `backup_sources` array of phase 2.
- Test: `agent_lifecycle_delete_backs_up_canonical_files` in the same file.

## Plan

Back up `RokoLayout::signals_path_with_fallback()` (the canonical log, the legacy one only when it is the only
one), as `roko status`, `roko daemon status` and roko serve read it; extend the test with a workspace whose
`signals.jsonl` exists and no `engrams.jsonl`, whose backup must hold `signals.jsonl`.

## Done when

The verify passes: the backup reads the signal log through the fallback accessor, and the named test passes.
