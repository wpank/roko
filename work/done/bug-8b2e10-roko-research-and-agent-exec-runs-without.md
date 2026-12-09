+++
id = "bug-8b2e10"
kind = "bug"
title = "roko research and agent_exec runs without a model ran on the first 'model =' line anywhere in roko.toml (here the data-screen model gpt-4o-mini), not on [agent] default_model"
status = "done"
triage = "verified"
severity = "p1"
goal = "truth"
size = "S"
subsystem = ["roko-cli/agent_exec"]
created = 2026-12-09
updated = 2026-12-09
last_verified = 2026-12-09
last_verified_rev = "da06876c8"
source = "audit cli-runner RUN-04 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RC2 (runner)"
anchors = ["crates/roko-cli/src/agent_exec.rs::exec_model", "crates/roko-cli/src/commands/research.rs::cmd_research"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qw 'fn exec_model_without_a_request_is_the_agent_default_model' crates/roko-cli/src/agent_exec.rs && ! grep -rqw 'model_from_config' crates/roko-cli/src && cargo test -p roko-cli --lib agent_exec::tests::exec_model_without_a_request_is_the_agent_default_model"

[closed]
at = 2026-12-09
at_ts = "2026-12-09T20:43:28Z"
commit = "da06876c8"
by = "commit trailer"
executor = "claude-agent"
forced = false
evidence = "da06876c8 on work/refactor-runner. agent_exec::exec_model resolves a direct agent run's model from the loaded config: the caller's model, else [agent] default_model (user, project and ROKO_CONFIG layers). agent_config.rs (the roko.toml line scanners model_from_config, command_from_config and load_gateway_env, and its unused synthesize_* helpers) is deleted; cmd_research propagates a config load error and takes [agent] command and [agent] env from the loaded config. Red first: exec_model_without_a_request_is_the_agent_default_model (roko.toml with [agent] default_model = model-a and [agent.data_llm] model = model-b, with and without providers) resolved model-b before and model-a after; roko-cli lib agent_exec::tests (14) pass; clippy -p roko-cli --no-deps -D warnings clean."
+++

## Problem

`roko research` without `--model`, and every `agent_exec` run whose caller names no model, ran on whichever
`model = ` line came first in `<workdir>/roko.toml`. `agent_config::model_from_config` scanned the file line by
line, blind to tables: in this repository the first such line is `[agent.data_llm] model = "gpt-4o-mini"`, the
data-screen model, so research ran on gpt-4o-mini instead of `[agent] default_model = "claude-sonnet"`. The scan's
`?` also gave up at the first line that started with `model` but was not `model =` (`models = [..]`), it read only
the project file (no `~/.roko/config.toml`, no `ROKO_CONFIG`), and `command_from_config` and `load_gateway_env`
scanned the same way for `command =` and `["ANTHROPIC_...", ".."]` lines. `cmd_research` also loaded the config
with `unwrap_or_default()`, so a broken roko.toml silently became the defaults.

## Why it matters

Research quality and cost followed whichever table happened to hold the first `model =`; adding a role, rung or
data-screen table silently changed the research model.

## Where

- `crates/roko-cli/src/agent_exec.rs::exec_model` (the one rule: the caller's model, else `[agent] default_model`
  of the loaded config)
- `crates/roko-cli/src/commands/research.rs::cmd_research`
- `crates/roko-cli/src/plan_generate/pipeline.rs` (the plan episodes' agent label)
- `crates/roko-cli/src/agent_config.rs` (deleted: the line scanners, and its synthetic-config helpers, which had
  no caller)

## Current state

Fixed on work/refactor-runner. `agent_exec` takes `opts.model`, else the loaded config's `[agent] default_model`
(the literal `claude-opus-4-6` fallback for a config without providers is gone); its test-default guard reads
`[agent] command` from the loaded config. `cmd_research` propagates a config load error, resolves its model with
`exec_model` (so its episodes record the model that ran), takes the agent command from `[agent] command` and the
child environment from `[agent] env`, as plan generation does.

## Plan

1. Red: `exec_model_without_a_request_is_the_agent_default_model` (roko.toml with `[agent] default_model =
   "model-a"` and `[agent.data_llm] model = "model-b"`, with and without providers) resolved `model-b`.
2. Resolve from the loaded config; delete the line scanners.

## Done when

The verify passes: the named test exists and passes, and no line scanner is left.

## Notes

- Research now runs on the configured default model (dearer than gpt-4o-mini here; intended).
- RUN-05 (one model resolver for non-plan calls, with role overrides) is the follow-up; this change only stops
  reading roko.toml's lines.
- Source: tmp/refactor-2026-12-09/audit/cli-runner.md, RUN-04.
