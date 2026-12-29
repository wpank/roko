+++
id = "q-72dc33"
kind = "question"
title = "Claude Code 2.1.282's --help lists --max-budget-usd but not --max-turns, which roko passes on every Claude CLI run"
status = "open"
triage = "unverified"
severity = "p3"
goal = "core"
size = "S"
subsystem = ["roko-agent/claude-cli"]
created = 2026-12-28
updated = 2026-12-28
source = "work/r3-spend-pricing worker, 2026-12-28 (claude --help, read-only, on Will's decision for SL-02/SL-04)"
anchors = ["crates/roko-agent/src/claude_cli_agent.rs::build_command_with"]
links = { depends_on = [], blocks = [], related = ["gap-e14344", "gap-a791b4"], supersedes = [], duplicate_of = "" }
+++

## Problem

`claude --help` of Claude Code 2.1.282 (read 2026-12-28 from Will's PATH, `--help` only) lists
`--max-budget-usd <amount>` ("Maximum dollar amount to spend on API calls (only works with --print)") but no
`--max-turns`. roko passes `--max-turns` on every Claude CLI run (`ClaudeCliAgent::build_command_with`, default
`OperatingFrequency::Theta`, the tier's turn caps, FAST's `ROKO_FAST_MAX_AGENT_TURNS`), and reads the CLI's
`error_max_turns` result as a turn-cap stop.

## Why it matters

If the CLI dropped the flag rather than hid it, every turn cap roko sets on a Claude CLI run (the ladder's rung
bounds, FAST's 6 turns, the chat's) would be lost, or every run would fail on an unknown option.

## Where

`crates/roko-agent/src/claude_cli_agent.rs::build_command_with`, `error_max_turns` handling.

## Plan

1. With a scratch HOME and no prompt that reaches a model, check whether 2.1.282 accepts `--max-turns` (it
   errors on an unknown option before any API call), or read its changelog.
2. If it is gone, bound turns another way and say so in the provider docs; if hidden, note the version checked
   beside the flag.

## Done when

The flag's status for the pinned Claude Code version is recorded next to the code that passes it.
