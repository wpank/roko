+++
id = "find-ef0c56"
kind = "finding"
title = "roko-learn's oracles/witness.rs (the witness verification pipeline) has no caller, and the orphans scan missed it"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["roko-learn"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "fcfd40d58"
source = "found while doing ORPH-07 (refactor round 3, 2026-12-28)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/orphans.md#ORPH-07"
anchors = ["crates/roko-learn/src/oracles/witness.rs::WitnessVerifier", "crates/roko-learn/src/oracles/mod.rs"]
lane = "rust-cold"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test ! -e crates/roko-learn/src/oracles/witness.rs && ! grep -rqwE 'WitnessVerifier|CodingWitness|WitnessConfig' crates/ && cargo test -p roko-learn --lib oracles"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T18:08:27Z"
commit = "fcfd40d58"
forced = false
evidence = "fcfd40d58: deleted roko-learn src/oracles/witness.rs (Witness, Observation, AnomalyLevel, TriageResult, TriagedObservation, CodingMetrics, CodingWitness, SignalStats, WitnessVerdict, WitnessConfig, WitnessVerifier) with its tests and its pub mod line: 705 lines out of crates/. rg -n oracles::witness over crates and apps was empty, and rg -w for its distinctive names found only the file; the orphans scan missed it because Witness, Observation, AnomalyLevel and TriageResult are also other crates types. A separate commit from ORPH-07 (19d6ba9db) so the lead can drop it. rcargo check --workspace --all-targets: 0 warnings; rcargo test -p roko-learn: lib 1190 passed, 10 integration binaries and doctests passed."
+++

## Problem

`crates/roko-learn/src/oracles/witness.rs` (704 lines: `Witness`, `Observation`, `AnomalyLevel`, `TriageResult`,
`TriagedObservation`, `CodingMetrics`, `CodingWitness`, `SignalStats`, `WitnessVerdict`, `WitnessConfig`,
`WitnessVerifier`) has no caller: `rg -n 'oracles::witness|WitnessVerifier|CodingWitness|WitnessConfig' crates apps tests`
finds only the file itself, and nothing in roko-learn uses it either. The orphans audit (ORPH-07) missed it because
four of its type names (`Witness`, `Observation`, `AnomalyLevel`, `TriageResult`) are also names of other crates'
types, so its token scan counted them as used.

## Why it matters

Goal `tooling`: a "witness verification pipeline for Oracle predictions" that nothing runs reads as a safety check
on the oracles; CLAUDE.md's rule 1 sends agents to it.

## Where

`crates/roko-learn/src/oracles/witness.rs`, `crates/roko-learn/src/oracles/mod.rs`.

## Plan

Delete the file and its `pub mod` line; `oracles/mod.rs` then holds `coding` alone.

## Done when

The `[[verify]]` passes and roko-learn builds and tests clean.
