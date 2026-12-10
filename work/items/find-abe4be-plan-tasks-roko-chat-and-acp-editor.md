+++
id = "find-abe4be"
kind = "finding"
title = "Plan tasks, roko chat and ACP editor sessions built system prompts three ways, and ACP dropped the working directory and session line from its prompt whenever a file was pinned"
status = "open"
triage = "verified"
severity = "p2"
goal = "core"
size = "M"
subsystem = ["roko-acp"]
created = 2026-12-10
updated = 2026-12-10
last_verified = 2026-12-10
source = "audit compose-acp COMP-07, COMP-02 and COMP-13 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RE2 (compose)"
anchors = ["crates/roko-compose/src/role_identity.rs::surface_identity_for", "crates/roko-compose/src/role_prompts.rs::RoleSystemPromptSpec", "crates/roko-acp/src/session.rs::build_system_prompt", "crates/roko-cli/src/chat_session.rs::build_chat_system_prompt"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn build_system_prompt_keeps_the_workdir_when_a_file_is_pinned' crates/roko-acp/src && ! grep -q '\"You are ' crates/roko-acp/src/session.rs && ! grep -q 'let role_identity = \"You are' crates/roko-cli/src/chat_session.rs && cargo test -p roko-acp --lib build_system_prompt && cargo test -p roko-compose --lib each_surface_opens_with_its_identity"
+++

## Problem

Three surfaces built system prompts three ways. Plan tasks went through `RoleSystemPromptSpec` (roko-compose
`role_prompts.rs`); `roko chat` (`chat_session.rs::build_chat_system_prompt`) and ACP editor sessions
(`AcpSession::build_system_prompt`) each drove `SystemPromptBuilder` by hand with their own inline identities (one
in chat, three keyed on the ACP mode string). Improvements to role_prompts.rs (conventions, anti-patterns, tool
policy, section effectiveness) reached plan tasks only, and readers could not tell which assembler a surface used.

ACP's hand-built prompt also had a bug (COMP-02): it set the domain layer to "Working directory: ... Session: ...
(mode, model)", then, when a file was pinned, called `with_domain` again with the pinned files. `with_domain` is a
setter, so pinning a file silently removed the working directory the model resolves relative paths with, and the
session's mode and model.

## Why it matters

One constructor means one place to change how roko prompts its agents, and the pinned-file bug cost editor users
the workdir line exactly when they added context. Audit findings COMP-07, COMP-02 and COMP-13
(tmp/refactor-2026-12-09/audit/compose-acp.md).

## Where

`crates/roko-compose/src/role_identity.rs` (`PromptSurface`, the editor and chat identities,
`surface_identity_for`), `crates/roko-compose/src/role_prompts.rs` (`RoleSystemPromptSpec::with_surface`,
`build_with_token_budget`), `crates/roko-acp/src/session.rs::build_system_prompt`,
`crates/roko-cli/src/chat_session.rs::build_chat_system_prompt`.

## Current state

Done. `RoleSystemPromptSpec` takes a `PromptSurface` (plan task, editor, chat). The surface picks the identity text:
the audit proposed reusing the plan roles' identities for ACP and chat, but those address an autonomous agent
working one plan task ("Only modify files listed in the task's `files` field", "Do not ask questions"), which is
wrong for a person in the loop, so the editor and chat identities keep their text and move into
`role_identity.rs` beside the plan identities. An interactive surface also keeps its sections whole (no per-role
caps tuned for plan inputs) and names no tools when no allowlist is supplied (its provider request carries the tool
definitions). ACP maps its mode to a role with the existing `acp_role_for_mode` and puts pinned files in the
declared-files layer, so the session line stays; chat fits the prompt to its token budget with
`build_with_token_budget`. ACP's unused gate-feedback parameter (always empty) is gone.

Not done here: serve's `SystemPromptBuilder::new(prompt).build()` around template prompts (it uses the builder
only to normalize whitespace), the `AcpMode` enum of COMP-13 (the mode string still feeds `acp_role_for_mode`,
`acp_contract_role_for_mode` and the workflow pipeline's safety layer), and renaming roko-cli's
`PromptAssembler` struct.

## Plan

Done as above.

## Done when

The verify passes: `build_system_prompt_keeps_the_workdir_when_a_file_is_pinned` (red before the change) and
the surface tests pass, and no inline identity is left in chat_session.rs or ACP's session.rs.

## Notes

ACP prompts gain the default conventions and anti-patterns lines; chat prompts too. Plan-task prompts are
byte-identical (the compose snapshot tests are unchanged).
