+++
id = "find-34e176"
kind = "finding"
title = "model_selection.rs has no module doc and prompt_builder.rs does not say what it adds to roko-compose; readers look for prompt duplication where the duplication is in model choice"
status = "done"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "S"
subsystem = ["roko-cli/dispatch"]
created = 2026-12-09
updated = 2026-12-15
last_verified = 2026-12-15
last_verified_rev = "fac8bc58b"
source = "audit cli-runner RUN-14 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RC2 (runner)"
anchors = ["crates/roko-cli/src/model_selection.rs", "crates/roko-cli/src/dispatch/prompt_builder.rs"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "head -1 crates/roko-cli/src/model_selection.rs | grep -q '^//!' && grep -q 'roko-compose' crates/roko-cli/src/dispatch/prompt_builder.rs"

[closed]
at = 2026-12-15
at_ts = "2026-12-15T14:07:17Z"
commit = "fac8bc58b"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "S"
claimed_at = "2026-12-15T12:25:36Z"
forced = false
evidence = "model_selection.rs opens with a module doc (precedence, which commands use it, why Graph tasks use ModelRouter; commit 21bf6b325) and prompt_builder.rs says what roko-compose provides and what this layer adds (fac8bc58b). The verify passes."
+++

## Problem

`model_selection.rs` starts with `use` lines and no module doc, although it is one of three model resolvers (see the
RUN-05 item). `dispatch/prompt_builder.rs` builds on roko-compose (`SystemPromptBuilder`, `budget_for`,
`estimate_tokens`, `dynamic_placement`, `role_prompts::is_droppable_section`) and adds a prompt cache, pinned sections,
the `[prompt] composition_strategy` and a per-section bandit, but its doc does not say so.

## Why it matters

Workers asked to remove prompt duplication look in prompt_builder.rs first; the duplication is in model choice.

## Where

- `crates/roko-cli/src/model_selection.rs`, `crates/roko-cli/src/dispatch/prompt_builder.rs`

## Current state

Open.

## Plan

Module docs: model_selection.rs (which commands use it, its order, that Graph tasks use `ModelRouter` and direct
agent runs `agent_exec::exec_model`); prompt_builder.rs (what roko-compose provides and what the CLI layer adds).

## Done when

The verify passes.

## Notes

- Source: tmp/refactor-2026-12-09/audit/cli-runner.md, RUN-14.
