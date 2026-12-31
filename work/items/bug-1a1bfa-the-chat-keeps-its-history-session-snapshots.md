+++
id = "bug-1a1bfa"
kind = "bug"
title = "The chat keeps its history, session snapshots and summary, and runs some slash commands, in the current directory, not in --workdir; bare roko builds its agent session there"
status = "open"
triage = "verified"
severity = "p3"
goal = "tooling"
size = "M"
subsystem = ["roko-cli/chat_inline"]
created = 2026-12-30
updated = 2026-12-30
last_verified = 2026-12-30
source = "found while doing bug-ed20cf (refactor round 4 wave 3, work/r4-cli-small, 2026-12-30)"
discovered_from = "item:bug-ed20cf"
anchors = ["crates/roko-cli/src/chat_inline/session.rs::history_path", "crates/roko-cli/src/chat_inline/session.rs::sessions_dir", "crates/roko-cli/src/chat_inline/event_loop.rs::run_unified_inline", "crates/roko-cli/src/chat_inline/event_loop.rs::save_chat_summary"]
lane = "rust-cold"
links = { depends_on = [], blocks = [], related = ["bug-ed20cf"], supersedes = [], duplicate_of = "" }

[[verify]]
command = "grep -rqw 'fn chat_writes_its_history_in_the_workdir' crates/roko-cli && cargo test -p roko-cli chat_writes_its_history_in_the_workdir"
+++

## Problem

The chat front end keeps its own files, and runs some slash commands, in the process's current directory, not in
the workspace it chats in. `roko --workdir ~/code/app agent chat` (bug-ed20cf fixed its agent, config and sidecar
registry) still reads and writes its input history, session snapshots and the `roko history` summary in whatever
directory the shell is in, and bare `roko` builds its whole agent session there: `roko --workdir ~/code/app` chats
with the current directory's model and config.

- `chat_inline/session.rs`: `history_path()` and `sessions_dir()` use `std::env::current_dir()`
  (`.roko/chat_history`, `.roko/sessions/`), read by `load_history`, `save_history_entry`, `save_session` and
  `load_last_session_summary`.
- `chat_inline/event_loop.rs`: `run_unified_inline` builds the agent session in `current_dir()`;
  `save_chat_summary` writes `.roko/sessions/` there.
- Slash commands: `chat_inline/commands/git.rs` (the git commands' workdir), `commands/session.rs` (two sites),
  `commands/mod.rs` (two sites).

## Why it matters

CLAUDE.md says every command takes the global `--workdir`. A chat host that starts a chat for a project and passes
`--workdir` finds the chat's history and `roko history` summary in another directory, and a directory that is no
roko workspace gets a `.roko` it never asked for.

## Where

`crates/roko-cli/src/chat_inline/session.rs` (`history_path`, `sessions_dir`), `chat_inline/event_loop.rs`
(`run_unified_inline`, `save_chat_summary`), `chat_inline/commands/`; `crates/roko-cli/src/unified.rs`
(`cmd_unified_chat`, which starts bare `roko`'s chat without the workdir); `main.rs` (its call).

## Current state

`roko agent chat` resolves its agent, config and sidecar registry in `--workdir` (bug-ed20cf), and the in-process
backend (`--provider`) builds its agent session there (`build_agent_session(workdir, …)`). Nothing else in the
front end knows the workdir: `ChatSession` has no field for it.

## Plan

Give `ChatSession` the workspace it chats in (set by `run_agent_chat` from its `workdir`, and by
`run_unified_inline` from the workdir `cmd_unified_chat` resolves with `resolve_workdir`), and use it in place of
`current_dir()` in every site above. Add a test that a chat started with `--workdir` writes its history and summary
there and nothing in the current directory.

## Done when

`chat_writes_its_history_in_the_workdir` passes.
