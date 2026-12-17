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
command = "python3 - <<'EOF' import re, sys src = open('crates/roko-cli/src/main.rs').read().split('\\n') long = [] for i, line in enumerate(src):     if re.match(r'\\s*(pub(\\([^)]*\\))?\\s+)?(async\\s+)?fn\\s+(main|dispatch_subcommand)\\b', line):         depth, j = 0, i         while j < len(src):             depth += src[j].count('{') - src[j].count('}')             if depth <= 0 and '{' in ''.join(src[i:j+1]):                 break             j += 1         if j - i + 1 > 150:             long.append((line.strip(), j - i + 1)) sys.exit(1 if long else 0) EOF"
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
