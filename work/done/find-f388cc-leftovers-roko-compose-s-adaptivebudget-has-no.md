+++
id = "find-f388cc"
kind = "finding"
title = "Leftovers: roko-compose's AdaptiveBudget has no caller, five crate descriptions describe code that is not there, and tests/endpoint_smoke.py asks for a route serve does not have"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["workspace"]
created = 2026-12-11
updated = 2026-12-11
last_verified = 2026-12-11
last_verified_rev = "d2b1fa4d6"
source = "refactor round 2026-12-09, workers' reports to the lead"
discovered_from = "agent:refactor-2026-12-09 RG4 (xcut)"
anchors = ["crates/roko-compose/src/budget.rs::adaptive_budget_for", "crates/roko-core/Cargo.toml", "crates/roko-runtime/Cargo.toml", "tests/endpoint_smoke.py"]
links = { depends_on = [], blocks = [], related = ["gap-3cbd8d"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rq 'AdaptiveBudget' crates/ && ! grep -q 'six universal traits' crates/roko-core/Cargo.toml && ! grep -q 'Bardo' crates/roko-runtime/Cargo.toml && ! grep -q 'build system' crates/roko-lang-rust/Cargo.toml crates/roko-lang-go/Cargo.toml crates/roko-lang-typescript/Cargo.toml && ! grep -q 'api/gates/history' tests/endpoint_smoke.py && grep -q 'api/gates/{gate_path}/history' tests/endpoint_smoke.py && cargo test -p roko-compose --lib budget"

[closed]
at = 2026-12-11
at_ts = "2026-12-11T01:53:04Z"
commit = "d2b1fa4d6"
by = "agent:refactor-2026-12-09 RG4 (xcut)"
executor = "claude-agent"
forced = false
evidence = "d2b1fa4d6 on work/refactor-xcut: AdaptiveBudget, its 3 tests and its re-export are deleted (roko-compose's suite passes); the descriptions of roko-core, roko-runtime and the three roko-lang crates follow their READMEs; tests/endpoint_smoke.py asks for /api/gates/{gate_name}/history (checked statically: the script needs a serve and a run to execute, gap-3cbd8d)."
+++

## Problem

Three leftovers the 2026-12-09 refactor round's workers reported:

- roko-compose's `AdaptiveBudget` (`crates/roko-compose/src/budget.rs`, re-exported from lib.rs) has no caller
  outside its own three tests; `adaptive_budget_for` is the adaptive budget prompt assembly uses.
- Crate descriptions describe code that is not there: roko-core's "six universal traits (Substrate, Scorer, Gate,
  Router, Composer, Policy)" (it has eight kernel traits: Store, ColdStore, Score, Verify, Compose, React, Bus,
  Connect), roko-runtime's "for Bardo", and the three roko-lang-* crates' "build system(s)" (each is only a
  `LanguageProvider`: imports and top-level symbols from source text), echoed by the workspace Cargo.toml comment.
- `tests/endpoint_smoke.py` checks `GET /api/gates/history`, a route serve does not have; serve keeps a history per
  gate at `/api/gates/{gate_name}/history`. tests/README.md said the check fails.

## Why it matters

Dead public API, and package metadata and a smoke check that mislead their readers.

## Where

`crates/roko-compose/src/budget.rs::AdaptiveBudget`, `crates/roko-core/Cargo.toml`, `crates/roko-runtime/Cargo.toml`,
`crates/roko-lang-rust/Cargo.toml`, `crates/roko-lang-go/Cargo.toml`, `crates/roko-lang-typescript/Cargo.toml`,
`tests/endpoint_smoke.py`.

## Current state

Done on work/refactor-xcut. The smoke script's fix is checked statically only: running it needs a serve and a run
(gap-3cbd8d).

## Plan

Delete `AdaptiveBudget`, its tests and its re-export; rewrite the descriptions from the crates' READMEs; have the
smoke script ask for the first `shell` gate's history.

## Done when

The `[[verify]]` passes.

## Notes

None.
