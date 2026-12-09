+++
id = "find-41ffdc"
kind = "finding"
title = "The typed CLI-overrides contract (#262, resolved_overrides.rs) was computed and thrown away by roko run and test-only for plan run, a second model of the command line beside CliOverrides"
status = "open"
triage = "unverified"
severity = "p2"
goal = "core"
size = "M"
subsystem = ["roko-cli/commands"]
created = 2026-12-09
updated = 2026-12-09
source = "audit agent-cmd CMD-12 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RC3 (commands)"
anchors = ["crates/roko-cli/src/run.rs::CliOverrides", "crates/roko-cli/src/commands/research.rs::cmd_research", "crates/roko-cli/src/agent_serve.rs::run", "crates/roko-cli/src/commands/config_cmd.rs::config_set_target"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test ! -e crates/roko-cli/src/resolved_overrides.rs && ! grep -rqE 'ResolvedExecutionOverrides|GlobalCliFlags|global_cli_flags' crates/roko-cli/src && grep -rqw 'fn config_set_edits_the_global_config_unless_project_is_given' crates/roko-cli/src && cargo test -p roko-cli --bin roko config_set_edits_the_global_config_unless_project_is_given && cargo test -p roko-cli --bin roko serve_runtime_config_from_args"
+++

## Problem

`crates/roko-cli/src/resolved_overrides.rs` (#262, 1,242 lines: 526 production, 715 tests) promised that
"every accepted CLI flag is resolved to a typed value object before any side effects ... downstream code
consumes `ResolvedExecutionOverrides` instead of re-parsing clap state". The two main commands bypassed it:
`roko run` built it as `let _resolved = ResolvedExecutionOverrides::for_run(...)` and only logged it (the
run path takes `roko_cli::run::CliOverrides`, built from `cli` in `util::cmd_run` and `run_cmd`), and
`for_plan_run`, `PlanRunInput`, `ScreenshotPolicy`, `LearnTuneInput` and `resolve_tune_dry_run` had no
production caller. Its remaining consumers read one or two fields that are `cli`'s own: `research` (model,
resume, role defaulting to researcher, effort), `agent serve`/`agent chat` (the global model) and
`config set` (a bool mapped to an edit target through two enums).

## Why it matters

A reader trusts the doc and changes the resolver, and nothing happens; about 1,000 lines (with tests)
maintain a second, unused model of the command line beside `CliOverrides`.

## Where

`crates/roko-cli/src/resolved_overrides.rs` and its callers: `main.rs` (`run`/`research` dispatch,
`global_cli_flags`), `commands/research.rs`, `commands/agent.rs`, `agent_serve.rs`, `commands/config_cmd.rs`,
`main_tests.rs`.

## Current state

Deleted on work/refactor-cmd, which leaves one way: `roko run` resolves its overrides as
`roko_cli::run::CliOverrides` (its doc now says so), every other command reads the parsed `Cli`, and
`plan run` takes its flags as parameters. `research` reads `cli.model`/`resume`/`role`/`effort`, `agent`
passes the global model, `config set` maps `--project` with `config_set_target`.

## Plan

Delete the module, its tests and its re-export; inline the three live uses.

## Done when

The module is gone and the verify passes (the config-set target and agent model tests that replaced the
resolver tests pass).

## Notes

roko-execution keeps its own `ExecutionOverrides` (service construction, shared with serve and ACP); its
doc no longer points at the deleted type. `CMD-17` (`cmd_plan_run_engine`'s 23 positional parameters) is the
place to give `plan run` a typed options struct if one is wanted.
