+++
id = "find-5cea0b"
kind = "finding"
title = "roko-eval (2,160 lines) was a workspace member nothing depended on, documented as a live unified evaluation framework, beside stale workspace member comments"
status = "done"
triage = "verified"
severity = "p2"
goal = "truth"
size = "S"
subsystem = ["workspace"]
created = 2026-12-10
updated = 2026-12-10
last_verified = 2026-12-10
last_verified_rev = "365d45447"
source = "audits COMP-05, REPO-10 and XCUT-01 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RE3 (services)"
anchors = ["Cargo.toml"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = ["gap-cf91cf"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! test -e crates/roko-eval && ! grep -q 'roko-eval' Cargo.toml && ! grep -rq 'roko_eval' crates --include='*.rs' && cargo metadata --no-deps --format-version 1 > /dev/null"

[closed]
at = 2026-12-10
at_ts = "2026-12-10T20:47:09Z"
commit = "365d45447"
by = "commit trailer"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "365d45447 on work/refactor-services. Deleted crates/roko-eval (no dependent: no manifest named it, no Rust file used roko_eval) and its workspace member entry, and rewrote the stale member comments (orphan Orchestration layer heading, Agent backends, roko-cli). cargo metadata resolves the workspace without it; the default workspace builds (roko-cli lib tests and clippy on the touched crates). gap-cf91cf (parked) records where the phase-1 code was; the docs/v3 rows are RE6's."
+++

## Problem

`crates/roko-eval` (2,160 lines, one file) was a workspace member that nothing depended on: no `Cargo.toml` in the
repository named it, and no Rust file outside it used `roko_eval`. Its own doc called it "the initial Phase 1
implementation"; phases 2-4 never happened, and the gate pipeline its bridge targeted (Runner-v2's) was deleted on
2026-09-06. The workspace comment called it the "Unified evaluation framework" and docs/v3 rows called it "Wired".
The workspace `Cargo.toml` also carried stale member comments: an orphan "Orchestration layer" heading with no
member, "Agent backends (MockAgent, ExecAgent, future: ClaudeAgent, ...)" and a roko-cli comment describing the
old one-shot loop.

## Why it matters

It was compiled and tested in every `cargo test --workspace` and `clippy --workspace`, and offered a fourth
vocabulary for "a check" (EvidenceCollector, Criterion, Profile) beside roko-gate's gates, the kernel `Verify`
trait and the rung pipeline. Audits COMP-05, REPO-10 and XCUT-01.

## Where

`crates/roko-eval/` (deleted), the workspace `Cargo.toml` members list. The docs/v3 rows are RE6's
(work/refactor-docs).

## Current state

Done on work/refactor-services: the crate and its member entry are deleted and the stale member comments rewritten.
gap-cf91cf (parked) records where the phase-1 code was.

## Plan

Delete. The git history keeps the design if anyone wants it.

## Done when

The verify passes: the crate is gone and nothing in `crates/` or the workspace `Cargo.toml` names it.

## Notes

None.
