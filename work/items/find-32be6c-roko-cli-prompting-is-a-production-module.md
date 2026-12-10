+++
id = "find-32be6c"
kind = "finding"
title = "roko_cli::prompting is a production module kept for one smoke test"
status = "open"
triage = "verified"
severity = "p3"
goal = "core"
size = "S"
subsystem = ["roko-cli"]
created = 2026-12-10
updated = 2026-12-10
last_verified = 2026-12-10
source = "audit compose-acp COMP-09 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RE2 (compose)"
anchors = ["crates/roko-cli/src/prompting.rs", "crates/roko-cli/tests/smoke.rs"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test ! -e crates/roko-cli/src/prompting.rs && ! grep -rq 'build_role_system_prompt' crates && cargo test -p roko-cli --test smoke"
+++

## Problem

`crates/roko-cli/src/prompting.rs` (`build_role_system_prompt`, `build_role_system_prompt_validated`) is called only
by `tests/smoke.rs`; the validated variant has no caller. The live path, `dispatch/prompt_builder.rs`, builds
`RoleSystemPromptSpec` itself.

## Why it matters

A wrapper nobody uses, which a smoke test keeps alive. Audit COMP-09 (tmp/refactor-2026-12-09/audit/compose-acp.md).

## Where

`crates/roko-cli/src/prompting.rs`, its `pub mod` in `crates/roko-cli/src/lib.rs`, `crates/roko-cli/tests/smoke.rs`.

## Current state

Unchanged. The doc comments that called it canonical were corrected when the role templates went (find-d23ce7,
explain.rs and prompt_builder.rs's test comment).

## Plan

Delete prompting.rs and its `pub mod`; point smoke.rs's identity check at `RoleSystemPromptSpec` (or drop it:
prompt_builder.rs's `canonical_surface_used_in_assemble` covers the identity).

## Done when

The verify passes.

## Notes

None.
