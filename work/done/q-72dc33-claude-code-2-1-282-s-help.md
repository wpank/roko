+++
id = "q-72dc33"
kind = "question"
title = "Claude Code 2.1.282's --help lists --max-budget-usd but not --max-turns, which roko passes on every Claude CLI run"
status = "done"
triage = "verified"
severity = "p3"
goal = "core"
size = "S"
subsystem = ["roko-agent/claude-cli"]
created = 2026-12-28
updated = 2026-12-30
last_verified = 2026-12-30
last_verified_rev = "690b3f9f1"
source = "work/r3-spend-pricing worker, 2026-12-28 (claude --help, read-only, on Will's decision for SL-02/SL-04)"
anchors = ["crates/roko-agent/src/claude_cli_agent.rs::build_command_with"]
links = { depends_on = [], blocks = [], related = ["gap-e14344", "gap-a791b4"], supersedes = [], duplicate_of = "" }

[closed]
at = 2026-12-30
at_ts = "2026-12-30T15:51:48Z"
commit = "690b3f9f1"
executor = "claude-agent"
via = "manual"
size = "S"
claimed_at = "2026-12-30T13:41:43Z"
forced = false
evidence = "Answered read-only with no model call (scratch HOME and cwd, env -i, no credentials, updater and telemetry off, stdin from /dev/null, no prompt): Claude Code 2.1.282 still takes --max-turns, hidden from --help, not gone. Its binary registers new Option(\"--max-turns <turns>\") with a number parser and .hideHelp(), beside the hidden --max-thinking-tokens; claude --help lists --max-budget-usd and not --max-turns, and claude --max-turns 1 --help prints the same help (exit 0); claude --max-turns notanumber --version exits 1 (argument notanumber is invalid, must be a number); claude -p --max-turns 1 gets past option parsing to the print action (stops for want of input). An unknown option is refused before any run: claude -p --roko-unknown-flag-probe exits 1 with error: unknown option (only the hidden remote-control subcommand allows unknown options), so a CLI that dropped the flag would fail every run, never run uncapped. roko keeps passing --max-turns; no other turn-limit mechanism is needed. 690b3f9f1 records the version checked and these facts beside the flag in ClaudeCliAgent::build_command_with; the item body records the probe."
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

## Answer (2026-12-30)

Claude Code 2.1.282 still takes `--max-turns`: it is hidden from `--help`, not gone. Checked read-only with no model
call: a scratch HOME and working directory, `env -i` (no API key), the updater, telemetry and nonessential traffic
off, stdin from `/dev/null`, and no prompt.

- The binary registers `new Option("--max-turns <turns>", "Maximum number of agentic turns in non-interactive mode.
  This will early exit the conversation after the specified number of turns. (only works with --print)")` with a
  number parser and `.hideHelp()`, beside `--max-thinking-tokens` (hidden too) and `--max-budget-usd` (shown).
- `claude --help` lists `--max-budget-usd` and not `--max-turns`; `claude --max-turns 1 --help` prints the same help
  and exits 0.
- `claude --max-turns notanumber --version` exits 1 with `error: option '--max-turns <turns>' argument 'notanumber'
  is invalid. must be a number`: the option is parsed and its value checked. `claude -p --max-turns 1` gets past
  option parsing to the print action, which stops for want of input.
- An unknown option is refused before a run starts: `claude -p --roko-unknown-flag-probe` exits 1 with `error:
  unknown option '--roko-unknown-flag-probe'` (only the hidden `remote-control` subcommand allows unknown options).
  So if a later Claude Code dropped `--max-turns`, every roko Claude CLI run would fail at once with that error,
  never run uncapped.

roko keeps passing `--max-turns`, and its turn limit needs no other mechanism. The version checked and these facts
are recorded beside the flag in `ClaudeCliAgent::build_command_with`.
