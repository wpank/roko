+++
id = "find-58fbad"
kind = "finding"
title = "roko-cli's main.rs keeps two functions over 150 lines: main (process setup) and dispatch_subcommand (a struct-variant arm per subcommand)"
status = "done"
triage = "verified"
severity = "p3"
goal = "core"
size = "M"
subsystem = ["roko-cli/commands"]
created = 2026-12-17
updated = 2026-12-17
last_verified = 2026-12-17
last_verified_rev = "55bde366b"
source = "worker R2-17 (refactor round 2, 2026-12-17), left by find-19efd2"
discovered_from = "find-19efd2"
anchors = ["crates/roko-cli/src/main.rs::main", "crates/roko-cli/src/main.rs::dispatch_subcommand"]
links = { depends_on = [], blocks = [], related = ["find-19efd2"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -q '^async fn dispatch_subcommand' crates/roko-cli/src/main.rs && awk '/^(async )?fn (main|dispatch_subcommand)[(]/ { start = NR } start && /^}/ { if (NR - start + 1 > 150) bad = 1; start = 0 } END { exit bad }' crates/roko-cli/src/main.rs"

[closed]
at = 2026-12-17
at_ts = "2026-12-17T17:07:47Z"
commit = "55bde366b"
executor = "claude-agent"
via = "work-batch"
size = "M"
claimed_at = "2026-12-17T15:42:57Z"
forced = false
evidence = "55bde366b: main is 43 lines over one documented function per setup step (install_crash_report_hook, load_startup_env, parse_command_line, commands::acp::run_and_exit before tracing, process_workdir, init_tracing, run_command); dispatch_subcommand is 96 lines, one short arm per command: the struct variants carry clap Args structs in their modules (InitArgs, StatusArgs, ShowArgs, DoctorArgs, ServeArgs, AcpArgs, DashboardArgs, VisionLoopArgs, ReplayArgs, LoginArgs, CompleteArgs) and the inline arms moved to init_cmd, server, dashboard, plan and new acp, demo and vision_loop modules. The verify (rewritten: the stored one-line heredoc could not run) fails on main and passes. Checks: help of all 271 commands identical before and after; bin tests 420 pass; full roko-cli suite 4388 passed 0 failed; clippy -D warnings and nightly fmt clean."
+++

## Problem

After find-19efd2, no function in `crates/roko-cli/src/commands/` is over ~150 lines, but the binary's root still
has two: `main` (about 270 lines: logging, signal and panic setup, config loading and the command dispatch around
it) and `dispatch_subcommand` (about 265 lines: one arm per subcommand, most of them a struct variant destructured
over several lines, with the larger arms, `acp`, `dashboard`, `vision-loop`, `serve` and `demo`, written inline).

## Why it matters

The same reasons find-19efd2 gave: a long function is reviewed and tested only as a whole, and every new subcommand
grows `dispatch_subcommand`. Struct variants also make each handler take its fields one by one, which is why
several handlers have six or more arguments.

## Where

`crates/roko-cli/src/main.rs`: `main`, `dispatch_subcommand`, and the `Command` enum's struct variants (`Show`,
`Doctor`, `Serve`, `Acp`, `Dashboard`, `VisionLoop`, `Replay`, `Inject`, `Login`, `Complete`, `New`).

## Plan

Give the struct variants `#[derive(Args)]` structs, as `Run(RunArgs)`, `plan validate` and `plan import` have, so
each arm is one line handing its args to its handler; move the inline arms into their command modules; split `main`
into its setup steps. Do it in a round where no other worker edits main.rs (R2-16 had the config commands in round
2).

## Done when

The verify passes: no function in main.rs is over 150 lines.
