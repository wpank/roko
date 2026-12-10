+++
id = "find-d23ce7"
kind = "finding"
title = "roko-compose's eleven role templates rendered prompts no run sends: only their identity strings were live, read through role_identity_for"
status = "done"
triage = "verified"
severity = "p2"
goal = "core"
size = "M"
subsystem = ["roko-compose"]
created = 2026-12-10
updated = 2026-12-10
last_verified = 2026-12-10
last_verified_rev = "b91b8b966"
source = "audit compose-acp COMP-01 and COMP-17 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RE2 (compose)"
anchors = ["crates/roko-compose/src/role_identity.rs::role_identity_for", "crates/roko-compose/src/role_prompts.rs::RoleSystemPromptSpec", "crates/roko-compose/src/budget.rs::budget_for", "crates/roko-compose/src/enrichment/step_prompts.rs"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test ! -e crates/roko-compose/src/templates && ! grep -rqE 'RolePromptTemplate|ImplementerInput|TaskImplTemplate|ReviewerTemplate|ScribeVariant' crates --include='*.rs' && grep -qw 'pub fn role_identity_for' crates/roko-compose/src/role_identity.rs && grep -rqw 'fn cache_prefix_stable_across_tasks' crates/roko-compose/tests && cargo test -p roko-compose --test cache_stability cache_prefix_stable_across_tasks && cargo test -p roko-cli --lib canonical_surface_used_in_assemble"

[closed]
at = 2026-12-10
at_ts = "2026-12-10T20:46:32Z"
commit = "b91b8b966"
forced = false
evidence = "b91b8b966 on work/refactor-compose. The twelve live identities moved literal for literal into crates/roko-compose/src/role_identity.rs (role_identity_for); templates/ is gone with RolePromptTemplate, every Template and Input type and their tests; the base budgets moved into budget.rs, MCP_TOOLS_STANZA into role_prompts.rs, the enrichment step prompts into enrichment/step_prompts.rs and the specification formatter into roko-cli TaskDef::specification_section. cargo test -p roko-compose (lib 318, cache_stability 1 against RoleSystemPromptSpec, property 12, snapshot 3); cargo test -p roko-cli --lib task_parser:: explain:: dispatch::prompt_builder:: (131, canonical_surface_used_in_assemble unchanged); clippy compose, execution, cli and serve clean."
+++

## Problem

`crates/roko-compose/src/templates/` held eleven role templates, each a typed `*Input` struct plus a `sections()`
body that renders a prompt (about 3,000 lines with their tests). No run renders them: the only production consumer
was `role_identity_for` (role_prompts.rs), which took each template's `role_identity()` string. The typed inputs
(`ImplementerInput`, `ScribeInput`, `StrategistInput`, `TaskImplInput`, `IntegrationInput`, `QuickFixInput`,
`QuickReviewerInput`, `ReviewerInput`, `FileSnippet`, `ImplementerLanguage`) were built only by the templates' own
tests and `tests/cache_stability.rs`. Readers of `templates/mod.rs` ("Each template takes a typed input struct ...
emits a Vec<PromptSection>") and of `roko explain` would believe the implementer prompt comes from
`ImplementerTemplate::sections`; it comes from `RoleSystemPromptSpec` + `SystemPromptBuilder`. Edits to the bodies
changed nothing and still passed their tests.

## Why it matters

Dead prompt text that looks live misleads every prompt change. Audit finding COMP-01
(tmp/refactor-2026-12-09/audit/compose-acp.md), with COMP-17 (the enrichment step prompts misfiled under
`templates/`).

## Where

`crates/roko-compose/src/role_identity.rs` (the identities), `crates/roko-compose/src/role_prompts.rs`
(`RoleSystemPromptSpec`, `role_identity_for`, `role_prompt_source_for`), `crates/roko-compose/src/budget.rs`
(the base budgets), `crates/roko-compose/src/enrichment/step_prompts.rs`.

## Current state

Done: the twelve live identity strings moved byte-for-byte into `role_identity.rs`, whose module doc says how a
role's system prompt is assembled; the template bodies, `RolePromptTemplate`, every `*Template`/`*Input` type and
their tests are deleted. What the templates directory held that has callers moved: the base budgets
(`PromptBudget`, `budget_for`, `adaptive_budget_for`, `AdaptiveBudget`, `REFERENCE_CONTEXT_WINDOW_TOKENS`) into
`budget.rs`, `MCP_TOOLS_STANZA` into `role_prompts.rs`, the task specification formatter (`TaskEnhancements`,
`format_enhancements`) into its one user, roko-cli's `task_parser.rs`, and the enrichment step prompts into
`enrichment/step_prompts.rs`. `tests/cache_stability.rs` checks the same property against `RoleSystemPromptSpec`.

## Plan

Done as above.

## Done when

The verify passes: no template type is left, the identity tests and roko-cli's `canonical_surface_used_in_assemble`
pass unchanged.

## Notes

`AdaptiveBudget`'s only user is `PromptAssemblyService`, which COMP-08 deletes (worker RE3); after both land it has
no caller.
