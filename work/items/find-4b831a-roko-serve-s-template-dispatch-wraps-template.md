+++
id = "find-4b831a"
kind = "finding"
title = "roko-serve's template dispatch wraps template prompts in SystemPromptBuilder only to normalise their whitespace"
status = "open"
triage = "verified"
severity = "p3"
goal = "core"
size = "S"
subsystem = ["roko-serve"]
created = 2026-12-10
updated = 2026-12-10
last_verified = 2026-12-10
source = "audit compose-acp COMP-07 part (c) (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RE2 (compose)"
anchors = ["crates/roko-serve/src/dispatch.rs"]
links = { depends_on = [], blocks = [], related = ["find-abe4be"], supersedes = [], duplicate_of = "" }
+++

## Problem

roko-serve's template dispatch wraps an agent template's system prompt in `SystemPromptBuilder::new(prompt).build()`
(`crates/roko-serve/src/dispatch.rs`), using the layered builder only for its whitespace normalisation
(`normalize_for_caching`). Every other system prompt goes through `RoleSystemPromptSpec` (find-abe4be), so this is
the one place that looks like a fourth prompt assembler.

## Why it matters

Readers counting prompt paths find one that is not one; the builder's other layers never apply there. Audit COMP-07
part (c) (tmp/refactor-2026-12-09/audit/compose-acp.md).

## Where

`crates/roko-serve/src/dispatch.rs` (the template dispatch's system prompt), `roko_compose::system_prompt_builder::normalize_for_caching`.

## Current state

Unchanged.

## Plan

Call `normalize_for_caching(&prompt)` directly (check first that `build()` of a builder holding only the identity
gives the same bytes, with a test), or, if serve's templates should share plan-task prompting, build them through
`RoleSystemPromptSpec` with a template-defined identity.

## Done when

`rg -n 'SystemPromptBuilder::new' crates -g '!*tests*'` lists only roko-compose; `cargo test -p roko-serve` passes.

## Notes

None.
