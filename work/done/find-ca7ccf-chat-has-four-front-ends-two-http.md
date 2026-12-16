+++
id = "find-ca7ccf"
kind = "finding"
title = "Chat has four front ends, two HTTP chat clients and two live slash-command sets for one feature"
status = "done"
triage = "verified"
severity = "p2"
size = "L"
subsystem = ["roko-cli/chat"]
created = 2026-12-11
updated = 2026-12-16
last_verified = 2026-12-16
last_verified_rev = "d2453235d"
source = "tmp/refactor-2026-12-09/audit/cli-misc.md#MISC-03"
anchors = ["crates/roko-cli/src/chat.rs::run_chat_repl", "crates/roko-cli/src/chat.rs::run_direct_provider_chat", "crates/roko-cli/src/chat_session.rs::handle_slash_command", "crates/roko-cli/src/chat_inline/dispatch.rs::send_and_receive", "crates/roko-cli/src/unified.rs::cmd_unified_chat"]
links = { depends_on = [], blocks = [], related = [], supersedes = [], duplicate_of = "" }

[[verify]]
command = "! grep -rqE 'fn (run_chat_repl|run_direct_provider_chat)[(]' crates/roko-cli/src && ! grep -q 'pub fn handle_slash_command' crates/roko-cli/src/chat_session.rs && cargo test -p roko-cli --lib chat"

[closed]
at = 2026-12-16
at_ts = "2026-12-16T20:22:28Z"
commit = "d2453235d"
by = "commit trailer"
executor = "claude-agent"
via = "work-batch"
size = "L"
claimed_at = "2026-12-16T18:24:09Z"
forced = false
evidence = "d2453235d (characterization tests bcee5ff38): chat_inline is the one front end for bare roko and roko agent chat over a ChatBackend (ChatAgentSession or serve_client::HttpChatBackend, the one HTTP client: non-2xx ends the turn, deadline, unknown usage stays None); --provider runs ChatAgentSession; a line view for pipes/--text; one slash-command set (the session's eight are functions answering as before; /model and /history fixed); chat.rs, run_chat_repl, run_direct_provider_chat and ChatAgentSession::handle_slash_command deleted. Verify passes; smoke vs stand-ins: agent chat piped over HTTP, --provider --text, roko hi, bare roko on a pty (expect), roko history. Plan steps 4-5 filed as find-5304cc and find-36bfdd."
+++

## Problem

Chat has four front ends, two HTTP chat clients and two live slash-command sets for one feature (lines as of
2026-12-11, main 1242a776c):

- `roko` (no args) -> `unified.rs::cmd_unified_chat` (:28) -> chat_inline, in process through `ChatAgentSession`;
- `roko "<prompt>"` -> `unified.rs::cmd_oneshot_inline` (:136) -> `ChatAgentSession::send_turn_oneshot`;
- `roko agent chat --provider X` -> `agent_serve.rs` (:956) -> `chat::run_direct_provider_chat` (chat.rs:238), a third
  in-process turn loop with its own history rendering (`render_history_prompt`);
- `roko agent chat` on a TTY -> `chat_inline::run_chat_inline` over HTTP (agent_serve.rs:974);
- `roko agent chat` otherwise -> `chat::run_chat_repl` (chat.rs:88) over HTTP (agent_serve.rs:977).

The HTTP clients are chat.rs (`resolve_backend`, `wait_for_run_completion`) and chat_inline/dispatch.rs
(`send_and_receive`), near copies. Slash commands: chat_inline/commands.rs handles about 40 in one 1,337-line function;
`ChatAgentSession::handle_slash_command` (chat_session.rs:904) handles 8 (`/context /effort /history /mcp /model
/reset /system /tools`), and the inline UI asks it first (`chat_inline::commands::handle_agent_session_slash_command`,
from event_loop.rs): when a session exists, chat_inline's own arms for `/context`, `/history`, `/reset`, `/tools` and
`/mcp` never run. The
interactive Claude path re-implements the Claude CLI adapter (`build_streaming_command` chat_session.rs:1265, with a
hard-coded `claude` binary and `claude-haiku-4-5` fallback; `send_turn_streaming_with_program` :1331) while the
one-shot path uses roko-agent's `ClaudeCliAgent`. (repl.rs, a third slash-command set, was deleted with MISC-01.)

## Why it matters

Every chat fix (history, cost line, model switch, error display) has to be made up to three times, and the copies
have drifted: MISC-04 (chat_inline's run poll ignores HTTP errors, has no deadline and invents token counts) and
MISC-05 (interactive chat ignores the configured Claude binary and fallback model) are both consequences.

## Where

`crates/roko-cli/src/unified.rs`, `chat.rs`, `chat_session.rs`, `chat_inline/` (dispatch.rs, event_loop.rs,
commands.rs), `agent_serve.rs` (the `roko agent chat` routing, about :940-980), `serve_client.rs`.

## Current state

Unchanged by the 2026-12-09 round except: `roko chat` system prompts are built by roko-compose's
`RoleSystemPromptSpec` with `PromptSurface::Chat` (keep that), and `chat::lookup_sidecar` reads the sidecar registry
through `agents_registry` (bug-2e0001). `ServingAgentDispatcher` uses `chat::extract_clean_text`
(agent_serve.rs:876): move that helper, don't delete it.

## Plan

1. One turn engine: `ChatAgentSession` (in process) plus one `HttpChatBackend` (the sidecar/serve client, moved out
   of chat.rs and chat_inline/dispatch.rs into serve_client.rs, with MISC-04's fixes: bail on non-2xx, a deadline
   from the agent timeout, `Option<u64>` tokens shown as unknown when absent); a `ChatBackend` enum over the two.
2. One front end: chat_inline, with a plain line mode as its non-TTY fallback on the same backend.
3. Delete `chat::run_direct_provider_chat` (route `--provider` through `ChatAgentSession` with the provider
   override) and `chat::run_chat_repl`; fold `ChatAgentSession::handle_slash_command`'s eight commands into the one
   command set (it answers first today, so keep its behaviour where the names overlap).
4. MISC-05: give `ClaudeCliAgent` a streaming entry point forwarding `AgentRuntimeEvent`s to an `mpsc::Sender`, call
   it from `send_turn_streaming`, delete `build_streaming_command` and `send_turn_streaming_with_program` (keep the
   `session_id` resume).
5. Then MISC-06: the slash commands as a table with one function per command; `/help` and completion read it.
6. CLAUDE.md's "TUI and chat" row: `roko` (no args) and `roko agent chat`, not a `roko chat` REPL.

About -2,500/+600 lines; L.

## Done when

`roko agent chat --agent x` (TTY and piped), `roko` and `roko "hi"` keep working against a fake provider (memory:
fake_provider_tests_background_calls, fake SSE provider harness); `rg -n 'run_chat_repl|run_direct_provider_chat'
crates` is empty.

## Notes

`roko agent chat` UX is the visible risk; keep its output shape. Source: tmp/refactor-2026-12-09/audit/cli-misc.md
MISC-03 to MISC-06.
