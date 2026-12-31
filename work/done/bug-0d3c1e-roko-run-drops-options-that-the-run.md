+++
id = "bug-0d3c1e"
kind = "bug"
title = "roko run drops options that the run it takes doesn't use (--effort, --role and --domain on a plan directory, --no-cascade and --context with --serve, --tui on a prompt) though it refuses others"
status = "done"
triage = "verified"
severity = "p3"
goal = "truth"
size = "S"
subsystem = ["roko-cli/run"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "debda99d1"
source = "audit cli-consistency CLI-12 (refactor round 4, 2026-12-30)"
discovered_from = "audit:tmp/refactor-2026-12-09/r4/audit/cli-consistency.md#CLI-12"
anchors = ["crates/roko-cli/src/commands/run_cmd.rs::unused_options", "crates/roko-cli/src/commands/run_cmd.rs::RunKind", "crates/roko-cli/src/commands/run_cmd.rs::run_with_control_plane", "crates/roko-cli/src/commands/run_cmd.rs::run_plan_dir"]
lane = "rust-hot"
links = { depends_on = [], blocks = [], related = ["bug-88325c"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -qw 'fn each_run_refuses_the_options_it_would_not_use' crates/roko-cli/src/commands/run_cmd.rs && grep -qw 'fn run_refuses_an_option_the_run_would_not_use_and_runs_nothing' crates/roko-cli/tests/graph_plan_callers.rs && ! grep -q 'cascade_enabled: None' crates/roko-cli/src/commands/run_cmd.rs && cargo test -p roko-cli --bin roko -- each_run_refuses_the_options_it_would_not_use an_effort_or_role_from_the_environment_is_not_refused && cargo test -p roko-cli --test graph_plan_callers run_refuses_an_option_the_run_would_not_use_and_runs_nothing"

[closed]
at = 2026-12-30
at_ts = "2026-12-30T18:40:19Z"
commit = "debda99d1"
forced = false
evidence = "debda99d1: one table, unused_options in run_cmd.rs, says which kind of run (RunKind: plan directory, served, one task, sized plan, --plan) uses each option. cmd_run and run_plan_dir check it before anything runs and refuse the rest by name with exit 1; it replaces the plan directory list, the --serve check, the --fresh/--resume-plan check and the --provider warning. --serve/--share pass --no-cascade on, and an --effort or --role equal to ROKO_EFFORT or ROKO_ROLE is not refused. each_run_refuses_the_options_it_would_not_use, an_effort_or_role_from_the_environment_is_not_refused, a_prompt_runs_as_its_route_says and the end-to-end run_refuses_an_option_the_run_would_not_use_and_runs_nothing pass. rcargo test -p roko-cli --bin roko 428 passed; the 8 integration files that run roko run 49 passed (7 ignored); clippy -p roko-cli -D warnings and nightly fmt clean; the built binary refuses as described (exit 1) at no cost."
+++

## Problem

`roko run` refused some options that don't apply to the run it takes and silently dropped others, exiting 0:

- a plan directory refused `--plan`, `--yes`, `--complexity`, `--context`, `--no-cascade`, `--provider`, `--serve`
  and `--share`, but ran without `--domain`, `--role` and `--effort` (`roko run plans/x --effort max --domain docs`
  ran with neither);
- `--serve`/`--share` refused `--plan` and `--dry-run` but ignored `--no-cascade` (`cascade_enabled: None`), and
  dropped `--context`, `--complexity` (its tier came from its own sizing), `--tui` and `--yes`;
- a prompt dropped `--tui`, `--yes` without `--plan`, and `--context` when it ran as one task;
- a prompt that got a plan dropped `--role` and `--domain`, and only warned about `--provider`, after writing the
  plan; with `--plan`, `--complexity` was dropped too.

## Why it matters

The refusals show the intended rule (an option that doesn't apply is an error), applied to half the options. A
person who passes `--effort max` to a plan run pays for one run and gets another, and nothing says so.

## Where

- `crates/roko-cli/src/commands/run_cmd.rs::unused_options`: the one table of which option applies to which run.
- `crates/roko-cli/src/commands/run_cmd.rs::RunKind`, `::cmd_run`, `::run_plan_dir`: the kinds of run and where the
  table is checked.
- `crates/roko-cli/src/commands/run_cmd.rs::run_with_control_plane`: the `--serve`/`--share` run, which dropped
  `--no-cascade`.

## Current state

Found by the round 4 CLI audit (`tmp/refactor-2026-12-09/r4/audit/cli-consistency.md`, CLI-12, read at b983bde81)
and re-checked at c95f4bfc7. `roko plan run` has refused `--effort` since gap-d60281 (a plan's tasks take their
effort from the plan and `[agent] default_effort`), and docs/v3/28-CLI.md already called `--role`, `--domain`,
`--serve` and `--share` one-task options and `--fresh`, `--resume-plan` and `--tui` plan-directory options.

## Plan

1. One table, `unused_options(args, kind, ambient)`: for each option, the kinds of run (`RunKind`: plan directory,
   served, one task, sized plan, `--plan`) that use it. It destructures `RunArgs` field by field, so a new option
   needs a row. It replaces the plan directory's list, the `--serve` check, the `--fresh`/`--resume-plan` check and
   the `--provider` warning.
2. Check it once the run is known and before anything runs (sizing is a heuristic, so this is free), the plan-name
   hint included; refuse the rest by name with exit 1, as the old refusals did.
3. `--serve`/`--share` pass `--no-cascade` on.
4. A dry run takes the options of the run it stands for.
5. An `--effort` or `--role` that only repeats `ROKO_EFFORT` or `ROKO_ROLE` is not refused: clap reads those
   variables into the flags, `ROKO_EFFORT` is also every run's `[agent] default_effort`, and `roko config export`
   writes it for deployments, so refusing it would stop every plan-directory run there.

## Done when

`each_run_refuses_the_options_it_would_not_use`, `an_effort_or_role_from_the_environment_is_not_refused` and the
end-to-end `run_refuses_an_option_the_run_would_not_use_and_runs_nothing` pass, and so does the `[[verify]]`.

## Notes

Scripts that passed a harmless extra option now fail with exit 1 naming it. None was found in `scripts/`, `tools/`,
`dev.sh`, the CLI integration tests, roko-serve, the ACP bridge or the Hermes plugin.
