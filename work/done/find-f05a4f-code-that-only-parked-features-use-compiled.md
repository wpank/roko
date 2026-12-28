+++
id = "find-f05a4f"
kind = "finding"
title = "Code that only parked features use compiled into the default build: roko-compose's arbitration and ComposeError, roko-daimon's somatic TA, roko-runtime's demurrage consumer and two relay-only helpers in serve"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["roko-compose"]
created = 2026-12-28
updated = 2026-12-29
last_verified = 2026-12-29
last_verified_rev = "a70df3268"
source = "audit orphans ORPH-11 (refactor round 3, 2026-12-28)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/orphans.md#ORPH-11"
anchors = ["crates/roko-compose/src/auction.rs::CrossCutArbitrator", "crates/roko-compose/src/error.rs::ComposeError", "crates/roko-daimon/src/somatic_ta.rs::SomaticRetrieval", "crates/roko-runtime/src/demurrage_consumer.rs::DemurrageConsumer", "crates/roko-serve/src/relay.rs::normalize_relay_base_url"]
lane = "rust-cold"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -B1 -E '^pub mod (auction|error);' crates/roko-compose/src/lib.rs | grep -c 'cross-cut-functors' | grep -qx 2 && grep -B1 '^pub mod somatic_ta;' crates/roko-daimon/src/lib.rs | grep -q 'cross-cut-functors' && grep -B1 '^pub mod demurrage_consumer;' crates/roko-runtime/src/lib.rs | grep -q 'knowledge-decay' && grep -B1 '^pub fn normalize_relay_base_url' crates/roko-serve/src/relay.rs | grep -q 'feature = \"relay\"' && cargo check -p roko-compose --features cross-cut-functors && cargo check -p roko-serve --features knowledge-decay,relay"

[closed]
at = 2026-12-29
at_ts = "2026-12-28T23:01:48Z"
commit = "7eef62242"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "7eef62242 (with f85c26356, which moved two roko-runtime README lines the hunk staging put one line early) parks the code only parked features use, deleting nothing: roko-compose auction.rs and error.rs behind cross-cut-functors (their 16 item cfgs gone); roko-daimon gets a cross-cut-functors feature for somatic_ta.rs, which roko-compose forwards; roko-runtime gets a knowledge-decay feature for demurrage_consumer.rs, which roko-serve forwards, and CI now checks roko-serve with knowledge-decay; relay.rs gates normalize_relay_base_url and DataFreshness mark_confirmed and check (and 3 tests) behind relay, its health types stay for the default GET /api/relay/health (9220). About 1,690 lines leave the default build; +128/-92 lines of code and docs. Verify passes (static gating greps). All parked builds CI runs plus knowledge-decay for roko-serve, roko-cli and roko-runtime and cross-cut-functors for roko-daimon: 0 warnings (19 checks incl. the chain workspace). Tests: roko-compose lib 161 and roko-daimon lib 100 with cross-cut-functors, roko-runtime demurrage 10 with knowledge-decay, roko-serve relay 51 with relay."
+++

## Problem

Decision 9201 parked behind off-by-default cargo features the code that nothing on the plan path uses, but some of
the code that only those parked features call still compiled into every default build (orphans audit ORPH-11):

- roko-compose's `auction.rs` (`CrossCutArbitrator` and the arbitration it runs: `resolve_by_priority`,
  `resolve_by_vcg`, `CrossCutRecommendation`, ...) and `error.rs` (`ComposeError`): only the cross-cut functors behind
  `cross-cut-functors` use them; `auction.rs` gated its own items one by one and left the rest compiled.
- roko-daimon's `somatic_ta.rs` (`SomaticRetrieval`, the oracle confidence bias, IIT Phi, synergy detection, 725
  lines): its one user is roko-compose's daimon functor, behind roko-compose's `cross-cut-functors`.
- roko-runtime's `demurrage_consumer.rs` (`DemurrageConsumer`, 475 lines): its one caller is roko serve's
  knowledge-demurrage timer, behind roko-serve's `knowledge-decay`.
- roko-serve's `relay.rs`: the audit listed the whole file, but re-checked, its registration code is already behind
  `relay` (9220) and its health types back the default build's `GET /api/relay/health` and the relay-stats feed
  agent (9220 kept them compiled on purpose). Only `normalize_relay_base_url` and `DataFreshness::{mark_confirmed,
  check}` serve the relay alone.

## Why it matters

Goal `tooling`: a parked feature's support code that still compiles ships in the binary and shows up in searches as
live code; the next reader takes it for a wired path.

## Where

`crates/roko-compose/src/{lib.rs,auction.rs,error.rs}`, `crates/roko-compose/Cargo.toml`,
`crates/roko-daimon/src/lib.rs`, `crates/roko-daimon/Cargo.toml`, `crates/roko-runtime/src/lib.rs`,
`crates/roko-runtime/Cargo.toml`, `crates/roko-serve/Cargo.toml`, `crates/roko-serve/src/relay.rs`.

## Current state

The parked features exist: roko-compose `cross-cut-functors`, roko-serve and roko-cli `knowledge-decay`, roko-serve
and roko-cli `relay`. roko-daimon and roko-runtime had no feature to gate on.

## Plan

1. Gate `pub mod auction;` and `pub mod error;` (and their re-exports) behind roko-compose's `cross-cut-functors`;
   drop the item-level cfgs inside `auction.rs`, now redundant.
2. Give roko-daimon a `cross-cut-functors` feature that compiles `somatic_ta`, and have roko-compose's
   `cross-cut-functors` turn it on.
3. Give roko-runtime a `knowledge-decay` feature that compiles `demurrage_consumer`, and have roko-serve's
   `knowledge-decay` turn it on. CI's parked-feature step did not build `knowledge-decay`: add
   `cargo check -p roko-serve --features knowledge-decay` there.
4. In `relay.rs`, gate `normalize_relay_base_url`, `DataFreshness::mark_confirmed` and `check` (and their tests) behind
   `relay`. Leave the health types and `GET /api/relay/health` compiled, as 9220 decided.
5. Delete nothing; fix the READMEs, docs/ARCHITECTURE.md's parked table and docs/v3 (00-INDEX, 06-COMPOSITION,
   33-CROSS-CUTS, the VCG auction depth page).

## Done when

The `[[verify]]` passes: the modules are gated, and the parked builds that use them compile with 0 warnings.

## Notes

Parked features stay (decision 9201): nothing is deleted. CLAUDE.md's parked table lists crates per feature; it needs
roko-daimon under `cross-cut-functors` and roko-runtime under `knowledge-decay` (the lead edits CLAUDE.md).
