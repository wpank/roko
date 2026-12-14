+++
id = "find-59b056"
kind = "finding"
title = "Six roko-core modules (quorum, forensic, cognitive_registry, polyglot, exoskeleton, catalyst; about 1,640 lines) had no reader outside their own file and lib.rs"
status = "done"
triage = "verified"
severity = "p3"
goal = "core"
size = "S"
subsystem = ["roko-core"]
created = 2026-12-10
updated = 2026-12-10
last_verified = 2026-12-10
last_verified_rev = "ce8b7938a"
source = "audit core CORE-09 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RD1 (core)"
anchors = ["crates/roko-core/src/lib.rs"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "for m in quorum forensic cognitive_registry polyglot exoskeleton catalyst; do test ! -e crates/roko-core/src/$m.rs || exit 1; done; ! grep -rqwE 'QuorumState|CognitiveRegistry|PolyglotProject|CatalystScorer|RouterDecisionRecord|McpCellPayload' crates --include='*.rs' && cargo build -p roko-core"

[closed]
at = 2026-12-10
at_ts = "2026-12-09T23:44:37Z"
commit = "ce8b7938a"
by = "commit trailer"
executor = "claude-agent"
forced = false
evidence = "ce8b7938a on work/refactor-core. Deleted roko-core's quorum, forensic, cognitive_registry, polyglot, exoskeleton and catalyst modules with their lib.rs declarations and re-exports (about -1,640 lines). rg across crates, apps and tests finds no deleted public name. Branch checks: clippy --workspace -D warnings and clippy -p roko-serve --features groups pass; test --workspace --no-fail-fast passed 17104 tests with one failure, the new CORE-15 test, fixed in cb0de2660 (roko-core lib then 1990 of 1990)."
+++

## Problem

Six roko-core modules had no reader anywhere outside their own file and roko-core's lib.rs: `quorum` (P4-22,
`QuorumState`, `ActionVote`, `QuorumCheck`; not even re-exported), `forensic` (SAFE-12, `ForensicReplay`,
`ForensicReplayLogger`, `RouterDecisionRecord`, ...), `cognitive_registry` (`CognitiveRegistry`), `polyglot`
(`PolyglotProject`, `detect_polyglot`), `exoskeleton` (`pub(crate)` MCP/A2A/x402 payload types behind a
`#![allow(dead_code)]` that said their callers "do not yet re-import these") and `catalyst` (`CatalystScorer`,
`CatalystSignalSource`). Each came from a backlog batch (2288814a1, 4008c015a, b1f05cda7, 244f564e1) and was never
wired (CLAUDE.md rule 2).

## Why it matters

roko-core is the most depended-on crate: about 1,640 lines that every binary and test build compiles, which readers
take for load-bearing kernel types.

## Where

`crates/roko-core/src/{quorum,forensic,cognitive_registry,polyglot,exoskeleton,catalyst}.rs` and
`crates/roko-core/src/lib.rs`.

## Current state

Deleted with their `pub mod` lines and re-exports. roko-gate's own `forensic` module (GATE-07) and
`wire_protocol::ExoskeletonStatus` are different code and stay.

## Plan

As above.

## Done when

The `[[verify]]` passes.

## Notes

None of these types was serialized to `.roko/` or sent over a wire.
