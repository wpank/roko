+++
id = "find-36bfdd"
kind = "finding"
title = "The chat's slash commands are one long match, with /help and completion kept in two other lists"
status = "done"
triage = "verified"
severity = "p3"
goal = "core"
size = "M"
subsystem = ["roko-cli/chat"]
created = 2026-12-16
updated = 2026-12-17
last_verified = 2026-12-17
last_verified_rev = "0cf1678e0"
source = "worker R2-12 (refactor round 2, 2026-12-16), left by find-ca7ccf (audit MISC-06)"
discovered_from = "find-ca7ccf"
anchors = ["crates/roko-cli/src/chat_inline/commands.rs::handle_slash_command", "crates/roko-cli/src/chat_inline/types.rs::SLASH_COMMANDS"]
links = { depends_on = [], blocks = [], related = ["find-ca7ccf"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn every_slash_command_is_in_help_and_completion' crates/roko-cli/src/chat_inline && cargo test -p roko-cli --lib every_slash_command_is_in_help_and_completion"

[closed]
at = 2026-12-17
at_ts = "2026-12-17T12:22:58Z"
commit = "0cf1678e0"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "M"
claimed_at = "2026-12-17T10:40:59Z"
forced = false
evidence = "chat_inline/commands/mod.rs: one SLASH_COMMANDS table (name, aliases, usage, help, section, run) that /help, completion and the palette read; one function per command in commands/{session,git,files,workflow}.rs; types::SLASH_COMMANDS and the hand-written /help deleted. every_slash_command_is_in_help_and_completion (the verify) and the slash_commands_* characterization tests pass; rcargo test -p roko-cli --lib chat_inline 100 passed"
+++

## Problem

The chat's slash commands are one `match` in `chat_inline::commands::handle_slash_command` (about 1,100 lines), with
aliases spelled inline (`/q`, `/quit`, `/exit`; `/h`, `/help`; `/v`, `/version`), `/help`'s text written apart from the
arms, and completion and the command palette reading a third list (`chat_inline::types::SLASH_COMMANDS`). The three
drift: `/help` lists commands the completion list does not, and the reverse.

## Why it matters

Unreviewable diffs, help text that drifts from the commands, and no way to test a command apart from the match.

## Where

`crates/roko-cli/src/chat_inline/commands.rs` (`handle_slash_command`), `crates/roko-cli/src/chat_inline/types.rs`
(`SLASH_COMMANDS`), `crates/roko-cli/src/chat_inline/input.rs` (completion and palette).

## Current state

find-ca7ccf (refactor round 2, work/r2-chat) merged the chat's two command sets into this one and moved the agent
session's settings (`/system`, `/model`, `/effort`, `/tools`, `/mcp`, `/context`, `/reset`, `/history`) into one
function each; the rest are still arms. Characterization tests (`chat_inline::tests::slash_commands_*`) pin what each
shows. This is find-ca7ccf's plan step 5 (audit MISC-06, tmp/refactor-2026-12-09/audit/cli-misc.md).

## Plan

A table, `SLASH_COMMANDS: &[SlashCommand { name, aliases, usage, help, section, run }]`, with one function per command
(grouped in `chat_inline/commands/{session,git,files,workflow}.rs`); `/help`, completion and the palette read the
table; delete the separate `SLASH_COMMANDS` list and the hand-written `/help` text.

## Done when

The verify passes: a test checks that every table entry appears in `/help` and in completion, and the
characterization tests still pass.
