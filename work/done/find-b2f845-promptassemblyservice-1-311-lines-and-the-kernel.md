+++
id = "find-b2f845"
kind = "finding"
title = "PromptAssemblyService (1,311 lines) and the kernel PromptAssembler trait were built into every serve ServiceBundle and never read"
status = "done"
triage = "verified"
severity = "p2"
goal = "truth"
size = "S"
subsystem = ["roko-compose", "roko-serve"]
created = 2026-12-10
updated = 2026-12-10
last_verified = 2026-12-10
last_verified_rev = "39f39a16b"
source = "audit compose-acp COMP-08 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RE3 (services)"
anchors = ["crates/roko-serve/src/service_factory.rs::ServiceBundle", "crates/roko-core/src/foundation.rs", "crates/roko-compose/src/lib.rs"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rqE 'PromptAssemblyService|dyn PromptAssembler|foundation::PromptAssembler|pub trait PromptAssembler' crates apps --include='*.rs' && ! grep -rqw 'PromptSpec' crates apps --include='*.rs' && cargo check -p roko-serve"

[closed]
at = 2026-12-10
at_ts = "2026-12-10T20:45:35Z"
commit = "39f39a16b"
by = "commit trailer"
executor = "claude-agent"
via = "manual"
forced = false
evidence = "39f39a16b on work/refactor-services. Deleted roko-compose's PromptAssemblyService, the kernel trait roko_core::foundation::PromptAssembler and PromptSpec with their roko-core and roko-runtime re-exports, ServiceBundle.prompt_assembler with its builder block, and tool_instructions_for_config and the context-window resolvers only it used. roko-serve, roko-core, roko-compose and roko-runtime build; clippy -D warnings clean on all four; roko-runtime tests pass."
+++

## Problem

roko-compose's `PromptAssemblyService` (1,311 lines) was built for every `ServiceBundle` serve made and stored in
`ServiceBundle.prompt_assembler`, which nothing read. It was the only implementation of the kernel trait
`roko_core::foundation::PromptAssembler` (with its `PromptSpec`), re-exported by roko-core and roko-runtime, and the
field was the trait's only `dyn` use. Serve's prompts go through other paths.

## Why it matters

Each `ServiceFactory::build` loaded the playbook store, `section-effects.json` and a routed context-window resolver
for nothing, and a kernel trait plus 1,311 lines suggested serve prompts go through them. Compose audit COMP-08.

## Where

- `crates/roko-compose/src/prompt_assembly_service.rs`, `crates/roko-compose/src/lib.rs`
- `crates/roko-core/src/foundation.rs` (`PromptAssembler`, `PromptSpec`), `crates/roko-core/src/lib.rs`,
  `crates/roko-runtime/src/lib.rs` (re-exports)
- `crates/roko-serve/src/service_factory.rs::ServiceBundle`

## Current state

Done on work/refactor-services: the service, the trait, `PromptSpec`, their re-exports, the bundle field, its
builder block and the helpers only it used (`tool_instructions_for_config`, the context-window resolvers) are
deleted.

## Plan

Delete. If serve should share the plan path's prompt, wire it to `RoleSystemPromptSpec` (COMP-07), not to this
service.

## Done when

The verify passes: none of the deleted names is left in `crates/` or `apps/`, and roko-serve builds.

## Notes

`ServiceBundle.gate_runner` and `.affect_policy` are also written and never read (see NOTES of
work/refactor-services).
