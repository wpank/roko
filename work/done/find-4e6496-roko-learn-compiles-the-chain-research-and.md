+++
id = "find-4e6496"
kind = "finding"
title = "roko-learn compiles the chain, research and selector oracles, which nothing calls, and oracles/mod.rs names the deleted Runner-v2 loop"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["roko-learn"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "19d6ba9db"
source = "audit orphans ORPH-07 (refactor round 3, 2026-12-22)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/orphans.md#ORPH-07"
anchors = ["crates/roko-learn/src/oracles/mod.rs"]
lane = "rust-cold"
links = { depends_on = [], blocks = [], related = ["gap-03d8bc"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test ! -e crates/roko-learn/src/oracles/chain.rs && test ! -e crates/roko-learn/src/oracles/research.rs && test ! -e crates/roko-learn/src/oracles/selector.rs && ! grep -rqwE 'ChainOracle|ResearchOracle|OracleSelector' crates/ && ! grep -q 'runner event loop' crates/roko-learn/src/oracles/mod.rs && test -e crates/roko-learn/src/self_model/ope.rs && cargo test -p roko-learn --lib oracles"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T16:59:56Z"
commit = "19d6ba9db"
forced = false
evidence = "19d6ba9db: deleted roko-learn src/oracles/chain.rs (ChainOracle, BollingerBands), research.rs (ResearchOracle) and selector.rs (OracleSelector, OracleArm) with their tests; oracles/mod.rs no longer names the deleted runner event loop and says what feeds CodingOracle: 1,190 lines out of crates/, 6 in. Re-checked at 6cc95ee07: outside roko-learn, rg finds only oracles::coding. self_model/ope.rs kept (gap-03d8bc). rcargo check --workspace --all-targets: 0 warnings; rcargo test -p roko-learn --lib: 1223 passed."
+++

## Problem

Three of roko-learn's oracles have no caller (orphans audit ORPH-07, refactor round 3): `oracles/chain.rs`
(`ChainOracle`, `BollingerBands`, chain-domain code compiled outside the parked `chain` feature),
`oracles/research.rs` (`ResearchOracle`) and `oracles/selector.rs` (`OracleSelector`, `OracleArm`). Outside
roko-learn, `rg -n 'oracles::' crates apps` finds only `oracles::coding` (the plan runner and Graph task dispatch).
`oracles/mod.rs`'s doc said "CodingOracle wired into runner event loop (P0-04)", a loop deleted on 2026-09-06.

## Why it matters

Goal `tooling`: dead oracles read as prediction that runs; the stale doc names a deleted loop.

## Where

`crates/roko-learn/src/oracles/{mod.rs,chain.rs,research.rs,selector.rs}`.

## Plan

Delete the three files and rewrite `oracles/mod.rs`'s doc to say what feeds `CodingOracle`. Keep
`self_model/ope.rs`: gap-03d8bc cites it, so it goes with that decision.

## Done when

The `[[verify]]` passes and roko-learn builds and tests clean.
