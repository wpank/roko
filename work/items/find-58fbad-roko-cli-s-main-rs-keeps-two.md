+++
id = "find-58fbad"
kind = "finding"
title = "roko-cli's main.rs keeps two functions over 150 lines: main (process setup) and dispatch_subcommand (a struct-variant arm per subcommand)"
status = "open"
triage = "verified"
severity = "p3"
goal = "core"
size = "M"
subsystem = ["roko-cli/commands"]
created = 2026-12-17
updated = 2026-12-17
last_verified = 2026-12-17
source = "worker R2-17 (refactor round 2, 2026-12-17), left by find-19efd2"
discovered_from = "find-19efd2"
anchors = ["crates/roko-cli/src/main.rs::main", "crates/roko-cli/src/main.rs::dispatch_subcommand"]
links = { depends_on = [], blocks = [], related = ["find-19efd2"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -q '^async fn dispatch_subcommand' crates/roko-cli/src/main.rs && awk '/^(async )?fn (main|dispatch_subcommand)[(]/ { start = NR } start && /^}/ { if (NR - start + 1 > 150) bad = 1; start = 0 } END { exit bad }' crates/roko-cli/src/main.rs"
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
