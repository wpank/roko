+++
id = "find-7c58e4"
kind = "finding"
title = "About 170 per-command --workdir and 14 per-command --json declarations duplicated the global flags, and five commands resolved the workspace from the cwd, ignoring --repo (plan generate wrote plans/ under the shell's cwd)"
status = "done"
triage = "verified"
severity = "p2"
goal = "core"
size = "L"
subsystem = ["roko-cli/commands"]
created = 2026-12-09
updated = 2026-12-09
last_verified = 2026-12-09
last_verified_rev = "e0fcbb3fb"
source = "audit agent-cmd CMD-13, CMD-06 (refactor round 2026-12-09)"
discovered_from = "agent:refactor-2026-12-09 RC3 (commands)"
anchors = ["crates/roko-cli/src/main.rs::resolve_workdir", "crates/roko-cli/src/main.rs::Cli", "crates/roko-cli/src/commands/server.rs::ServeCmd", "crates/roko-cli/src/commands/graph.rs::cmd_graph"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rqE 'current_dir\\(\\)\\.context\\(\"resolve cwd\"\\)' crates/roko-cli/src/commands/plan.rs && grep -rqw 'fn the_hermes_plugin_command_lines_parse' crates/roko-cli/src && grep -rqw 'fn the_global_workdir_is_read_wherever_it_is_written' crates/roko-cli/src && cargo test -p roko-cli --bin roko the_hermes_plugin_command_lines_parse && cargo test -p roko-cli --bin roko the_global_workdir_is_read_wherever_it_is_written"

[closed]
at = 2026-12-09
at_ts = "2026-12-09T22:24:53Z"
commit = "e0fcbb3fb"
by = "commit trailer"
executor = "unknown"
forced = false
evidence = "e0fcbb3fb on work/refactor-cmd. Cli has one global --workdir (as given, wins over --repo); resolve_workdir is --workdir, else --repo canonicalized, else cwd; every per-command workdir and json clap field is gone (acp included, via acp_workdir), handlers read resolve_workdir(cli) and cli.json, and the five current_dir resolutions (plan generate and regenerate, setup, graph run and inspection) use it. the_hermes_plugin_command_lines_parse pins the plugin spellings (serve --detach --json --workdir --idle-exit/--port, serve status/stop/restart --workdir --json, serve link, the launchd serve --workdir --port, --version, serve --help with --detach); the_global_workdir_is_read_wherever_it_is_written passes. cargo test -p roko-cli: 79 targets green, 5 lib safety tests fixed and re-run green; clippy -p roko-cli clean."
+++

## Problem

roko-cli declared about 170 per-command `--workdir` and 14 per-command `--json` fields beside the global
`--repo` and `--json`. Handlers combined them differently: `json || cli.json` in some, only `cli.json` or only
the local flag in others; `workdir.unwrap_or_else(|| resolve_workdir(cli))` in most, and
`std::env::current_dir()` in five (CMD-06), so `roko --repo /x plan generate "..."` wrote `./plans/<slug>/`
under the shell's cwd while rebuilding `/x`'s plan index, and `roko setup`, `graph run/validate/show` and the
`agent` lifecycle commands ignored `--repo`. A local arg with the id of a global one also changes clap's
propagation, so whether `roko --json X` printed JSON depended on clap internals no test pinned. `main.rs`
re-parsed the whole command line (`invoked_subcommand_workdir`) to find the deepest `--workdir` for its log.

## Why it matters

Hundreds of lines of boilerplate that every new subcommand copied, and a class of wrong-directory writes.

## Where

`crates/roko-cli/src/main.rs` (`Cli`, `resolve_workdir`, `resolve_repo`, `acp_workdir`, dispatch) and every
subcommand enum and handler under `crates/roko-cli/src/commands/`, plus `agent_serve.rs`.

## Current state

Fixed on work/refactor-cmd. `Cli` has one global `--workdir <DIR>` (used as given; it wins over `--repo`);
`resolve_workdir(cli)` is `--workdir`, else `--repo` canonicalized, else cwd. No subcommand declares
`--workdir` or `--json` any more (`roko acp` too, whose default stays the current directory); handlers read
`resolve_workdir(cli)` and `cli.json`. Every spelling keeps working because a global flag is accepted after
the subcommand: the Hermes plugin's `roko serve --detach --json --workdir <dir> --idle-exit N`,
`roko serve status|stop|restart --workdir W --json [--timeout 20] [--force]`, `roko serve link` and the
launchd job's `roko serve --workdir <dir> --port P` are pinned by a parse test, with `roko --version` and the
`--detach` in `roko serve --help` it probes for. `serve status|stop|restart --all` still conflicts with
`--workdir`. The global-flags tables in docs/v2/CLI-REFERENCE.md and docs/v3/28-CLI.md list `--workdir`.

## Plan

As above.

## Done when

No clap field named `workdir` or `json` outside `Cli`, the parse tests pass, and `roko-cli`'s suites pass.

## Notes

`roko serve --json` without `--detach` used to be a usage error (`requires = "detach"` on the local flag);
it is now the global flag, which foreground serve ignores, as `roko --json serve` already did.
