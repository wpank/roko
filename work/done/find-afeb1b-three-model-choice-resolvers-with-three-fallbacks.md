+++
id = "find-afeb1b"
kind = "finding"
title = "Three model-choice resolvers with three fallbacks: model_selection (chat, roko run), agent_exec (research, plan generation; no role override, no cascade) and ModelRouter (Graph tasks)"
status = "done"
triage = "verified"
severity = "p2"
goal = "core"
size = "M"
subsystem = ["roko-cli/model_selection"]
created = 2026-12-09
updated = 2026-12-15
last_verified = 2026-12-15
last_verified_rev = "21bf6b325"
source = "audit cli-runner RUN-05 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RC2 (runner)"
anchors = ["crates/roko-cli/src/model_selection.rs::resolve_effective_model", "crates/roko-cli/src/agent_exec.rs::exec_model", "crates/roko-cli/src/dispatch/model_routing.rs::ModelRouter"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -q 'resolve_effective_model' crates/roko-cli/src/agent_exec.rs && cargo test -p roko-cli --lib agent_exec::tests"

[closed]
at = 2026-12-15
at_ts = "2026-12-15T13:26:50Z"
commit = "21bf6b325"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "M"
claimed_at = "2026-12-15T12:25:36Z"
forced = false
evidence = "agent_exec::exec_model resolves through model_selection::resolve_effective_model with the call's model and role; roko research passes --model through. resolve_effective_model lost its never-passed cascade parameter; model_selection.rs has a module doc saying which commands use it. exec_model_follows_flag_then_role_then_default shows a researcher override winning over [agent] default_model and --model over both."
+++

## Problem

One workspace answers "which model?" three ways:

1. `model_selection::resolve_effective_model` (chat, the one-task `roko run` path, planner selection): CLI model >
   `--provider` > task hint > role override > `CascadeRouter::select` > `agent.default_model` (or the first
   `[models]` key with a provider) > the built-in default.
2. `agent_exec::exec_model` (research, plan generation/authoring/brief): `opts.model` > `[agent] default_model`.
   Since bug-8b2e10 (2026-12-09) it no longer reads roko.toml's first `model =` line, but it still has no role
   override (`[agent.roles.researcher]`), no cascade and no provider-availability check.
3. `ModelRouter` (Graph tasks): Override > TaskHint > Ladder > Router (cascade with features) > Fallback.

## Why it matters

A role override set for the researcher or strategist is ignored by `roko research` and plan generation's
non-planner calls; the same workspace picks models differently per command.

## Where

- `crates/roko-cli/src/model_selection.rs::resolve_effective_model`
- `crates/roko-cli/src/agent_exec.rs::exec_model`
- `crates/roko-cli/src/dispatch/model_routing.rs::ModelRouter`

## Current state

Open. bug-8b2e10 made (2) read the loaded config; this item unifies (1) and (2).

## Plan

1. `agent_exec::exec_model` calls `model_selection::resolve_effective_model` with `opts.model` and `opts.role`
   (and a provider-availability check), so role overrides and the cascade's raw-context choice apply to direct
   agent runs; keep `ModelRouter` for Graph tasks.
2. Test: no `opts.model`, `[agent] default_model = "x"` and a `researcher` role override: the override wins.
3. Write at the top of model_selection.rs which commands use which resolver (RUN-14).

## Done when

The verify passes.

## Notes

- Risk: plan generation and research change model where a role override exists (intended).
- Source: tmp/refactor-2026-12-09/audit/cli-runner.md, RUN-05.
