+++
id = "find-8b5295"
kind = "finding"
title = "Commands and flags past their one-release deprecation window still shipped (do, prd, tune, dev, up, layer-check, learn tune, plan run --engine, show --live, replay --as-of); --engine legacy exited 1 silently"
status = "done"
triage = "verified"
severity = "p2"
goal = "core"
size = "M"
subsystem = ["roko-cli/commands"]
created = 2026-12-09
updated = 2026-12-09
last_verified = 2026-12-09
last_verified_rev = "fa909619c"
source = "audit agent-cmd CMD-01, CMD-02, CMD-03, CMD-04 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RC3 (commands)"
anchors = ["crates/roko-cli/src/main.rs::Command", "crates/roko-cli/src/commands/plan.rs::PlanCmd", "crates/roko-cli/src/commands/learn.rs::LearnCmd", "crates/roko-cli/src/commands/config_preset.rs"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "test ! -e crates/roko-cli/src/commands/dev.rs && test ! -e crates/roko-cli/src/commands/tune.rs && ! grep -rqE 'PlanEngine|TuneCmd|fn cmd_up|LayerCheck|fn removed_command[(]|resolve_engine_flag' crates/roko-cli/src && ! grep -q 'roko-layer-check' crates/roko-cli/Cargo.toml && grep -rqw 'fn removed_commands_and_flags_are_usage_errors' crates/roko-cli/src && cargo test -p roko-cli --bin roko removed_commands_and_flags_are_usage_errors && cargo test -p roko-cli --test cli_fallback removed_commands_are_usage_errors"

[closed]
at = 2026-12-09
at_ts = "2026-12-09T21:19:35Z"
commit = "fa909619c"
forced = false
evidence = "fa909619c on work/refactor-cmd. Deleted Command::Do, Prd, LayerCheck, Tune, Dev, Up and removed_command; LearnCmd::Tune and cmd_learn_inspect_legacy; PlanEngine with plan run --engine, its RunnerV2 arm and the engine parameter; show --live; replay --as-of; cmd_up; commands/dev.rs; TuneCmd (tune.rs is commands/config_preset.rs); resolve_engine_flag and graph_execution/workflow_caller.rs; roko-cli dependency on and re-export of roko-layer-check. Tests: removed_commands_and_flags_are_usage_errors and cli_fallback removed_commands_are_usage_errors (exit 2) pass; cargo test -p roko-cli --bin roko 467 passed, --lib touched modules 110, cli_fallback 28, default_engine, graph_budget_resume, audit_canary_drill, attempt_diff_canary and roko-layer-check pass; clippy clean. The verify grep was too broad (fn removed_command matched the new test name) and was narrowed after the commit."
+++

## Problem

Commands and flags kept "for one release" outlived it by two releases (#87 on 2026-10-20, #89 on
2026-12-08), with nothing tracking the expiry:

- `roko do` (hidden, alias `d`, with 12 typed args nothing read) and `roko prd` (since 2026-10-02), which
  only printed a migration and exited 1;
- `roko tune`, `roko dev`, `roko up` and `roko layer-check`, deprecated on 2026-08-29 (`69824f63c`).
  `layer-check`'s warning said "use `roko doctor`", which never ran the check (the checker is its own crate
  now, `cargo run -p roko-layer-check`, as CI runs it). `roko up` started serve through a second config
  path (a raw `toml::from_str` of roko.toml, no global config or env overrides);
- `roko learn tune` (its deprecation warning went to the log file only), `show --live` and
  `replay --as-of` (hidden since 2026-09-04);
- `plan run --engine legacy|runner-v2`, which exited 1 with its message in `tracing::error!`, so a plain
  run printed nothing (tracing reaches stderr only with `-v`, `ROKO_LOG` or `RUST_LOG`), and an `engine`
  parameter threaded through `plan run` that could only be Graph.

## Why it matters

About 950 lines of clap surface, handlers and tests for commands gone months ago; a silent exit 1; a
deprecation pointing at a command that does nothing; a second serve start path.

## Where

`crates/roko-cli/src/main.rs` (`Command` variants and dispatch, `removed_command`), `commands/plan.rs`
(`PlanEngine`), `commands/learn.rs` (`LearnCmd::Tune`), `commands/server.rs` (`cmd_up`), `commands/dev.rs`,
`commands/tune.rs` (now `config_preset.rs`), `commands/util.rs` (`cmd_replay`'s `as_of`, `cmd_run`'s
`engine`), `run.rs` (`resolve_engine_flag`), `graph_execution/workflow_caller.rs`, roko-cli's
`roko-layer-check` dependency and re-export.

## Current state

Deleted on work/refactor-cmd; clap reports each as unknown (exit 2). `roko config preset` keeps its code in
`commands/config_preset.rs`. The docs' removed-command tables (docs/v2/CLI-REFERENCE.md, docs/v3/28-CLI.md)
list the replacement of each; CONTRIBUTING.md no longer mentions `roko layer-check`.

## Plan

As above.

## Done when

`main_tests::removed_commands_and_flags_are_usage_errors` and `cli_fallback::removed_commands_are_usage_errors`
pass, and the removed identifiers are gone from roko-cli; the verify passes.

## Notes

CLAUDE.md still says `do`/`prd` "for one release still parse and exit 1", that `--engine legacy` is parsed
(`PlanEngine`), and lists `roko learn tune`; those rows are the lead's to edit.
