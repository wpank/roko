+++
id = "find-eaee09"
kind = "finding"
title = "roko-conductor exports the unused YerkesDodson and self-healing frameworks and keeps adapter.rs, which nothing compiles"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["roko-conductor"]
created = 2026-12-28
updated = 2026-12-28
last_verified = 2026-12-28
last_verified_rev = "0974b87ed"
source = "audit orphans ORPH-06 (refactor round 3, 2026-12-22)"
discovered_from = "audit:tmp/refactor-2026-12-09/r3/audit/orphans.md#ORPH-06"
anchors = ["crates/roko-conductor/src/lib.rs", "crates/roko-conductor/tests/property_tests.rs"]
lane = "rust-cold"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test ! -e crates/roko-conductor/src/yerkes_dodson.rs && test ! -e crates/roko-conductor/src/self_healing.rs && test ! -e crates/roko-conductor/src/adapter.rs && ! grep -rqwE 'YerkesDodson|SelfHealingPolicy|HealingAction' crates/ && cargo test -p roko-conductor --test property_tests"

[closed]
at = 2026-12-28
at_ts = "2026-12-28T16:44:07Z"
commit = "0974b87ed"
forced = false
evidence = "0974b87ed: deleted roko-conductor src/yerkes_dodson.rs (YerkesDodson), src/self_healing.rs (SelfHealingPolicy, SelfHealingState, HealingAction) and src/adapter.rs (never compiled: no mod line), their lib.rs lines and the YerkesDodson properties in tests/property_tests.rs: 769 lines out of crates/, 1 in. Re-checked at 6cc95ee07 with rg -w over crates and apps: only lib.rs re-exports and the property tests named them. Docs: README, docs/v3/30-CONDUCTOR.md source table, the Yerkes-Dodson and self-healing depth pages. rcargo check --workspace --all-targets: 0 warnings; rcargo test -p roko-conductor: lib 218 passed, property_tests 5 passed, doctests 4 passed."
+++

## Problem

roko-conductor exported two frameworks nothing calls and kept a file nothing compiles (orphans audit ORPH-06,
refactor round 3):

- `src/yerkes_dodson.rs` (`YerkesDodson`, the COND-04 pressure curve): used only by lib.rs's re-export and
  `tests/property_tests.rs`'s YerkesDodson properties.
- `src/self_healing.rs` (`SelfHealingPolicy`, `SelfHealingState`, `HealingAction`, COND-06): used only by lib.rs's
  re-export.
- `src/adapter.rs` (`ACTION_FAIL`, `ACTION_RESTART`, `TriggerCellOutput`): no `mod adapter` line anywhere, so it
  was never compiled.

docs/v3/30-CONDUCTOR.md listed all three as sources, and its depth pages called the curve and the self-healing
module exported but unused.

## Why it matters

Goal `tooling`: the conductor's real surface is the four watchers a Graph run feeds and the circuit breaker; dead
frameworks beside them read as recovery that runs.

## Where

`crates/roko-conductor/src/{lib.rs,yerkes_dodson.rs,self_healing.rs,adapter.rs}`,
`crates/roko-conductor/tests/property_tests.rs`, `crates/roko-conductor/README.md`, `docs/v3/30-CONDUCTOR.md`,
`docs/v3/depth/30-conductor/{yerkes-dodson-pressure,conductor-learning-federation}.md`,
`docs/v3/depth/16-coordination/13-conductor-integration.md`.

## Plan

Delete the three files, their lib.rs lines and the YerkesDodson property tests; fix the docs.

## Done when

The `[[verify]]` passes and roko-conductor builds and tests clean.
