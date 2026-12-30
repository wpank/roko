# roko-acp

roko as a coding agent inside an editor: an Agent Client Protocol (ACP) server, JSON-RPC 2.0 over stdio.

## What it is

`roko acp` starts this server for an ACP editor (Zed, JetBrains, Neovim and others). It is a surface, layer 4. Its
one dependent is roko-cli, through roko-cli's `acp` feature, which is on by default. roko-cli starts the server before
it installs its own logging, because stdout carries the protocol.

ACP is a path of its own: it does not use the Graph engine. A prompt runs one of three ways:

- a slash command: most run a `roko` subprocess (`/plan-run` runs `roko plan run`), and `/build`, `/test` and
  `/clippy` run their cargo command;
- a workflow template, which runs this crate's own pipeline: implement, check, review, commit;
- otherwise one agent dispatch, with provider failover.

## Main types and functions

- `run_acp_server` (`src/handler.rs`): the entry point `roko acp` calls; serves until stdin closes.
  `run_acp_server_with_transport` takes any transport, which the tests use.
- `AcpConfig` (`src/config.rs`): workdir, profile, config paths and log file; `load_roko_config` reads `RokoConfig`
  through roko-core's unified loader. `ConfigWatcher` (`src/config_watch.rs`) notices when the file changes.
- `StdioTransport` (`src/transport.rs`): line-delimited JSON-RPC with bounded writes (`TransportError::WriteTimeout`).
- `SessionManager` and `AcpSession` (`src/session.rs`): per-session mode, model, history, pinned files, budget and
  permissions. `AcpSession::build_system_prompt` builds the system prompt with roko-compose's `RoleSystemPromptSpec`
  for the editor surface (`PromptSurface::Editor`).
- `AcpMode` (`src/mode.rs`): a session's mode, `code`, `plan` or `research`, read once from the editor's id. Its
  role (`AcpMode::role`) gives the system prompt's identity, and its contract role the `AgentContract` that gates the
  session's tools and checks.
- `handle_session_prompt` (`src/bridge_events/mod.rs`): answers one `session/prompt` and streams `session/update`
  notifications back (`stream_events_to_editor`). It runs the prompt in phases, a function each
  (`src/bridge_events/prompt.rs`): route, admit the content, run, settle. The dispatch task is
  `src/bridge_events/launch.rs`, and failover is in `src/bridge_events/failover.rs`.
- `BackgroundWork` (`src/background.rs`): the work prompts start and do not wait for, which the server waits for when
  stdin closes.
- `run_workflow_pipeline` (`src/runner.rs`) drives `PipelineState` (`src/pipeline.rs`), a state machine with no side
  effects. `WorkflowTemplate` picks the phases: `Express`, `Standard` or `Full`. The check phase runs the
  workspace's required `[[gates.rungs]]`, the checks `roko run` makes its task's verify steps; a Cargo workspace that
  declares none gets roko-gate's compile, test and clippy gates, and any other workspace no check. Each agent phase
  runs the Claude CLI under its role's contract, built by roko-agent's `ClaudeCliAdapter` as every Claude CLI agent
  is, so the role's tool denials and the MCP hook reach it (bug-1295b1): the session model's Claude CLI when its
  provider names a command, else `claude` from `PATH`. What each phase's CLI reports spending counts on the
  prompt's spend guard as the phase ends, so the prompt's cost row and the session's spend hold the pipeline's
  total; `/express` and `/full` write their pipeline's cost row too (gap-9580c8).
- `acp_builtin_tools` (`src/builtin_tools.rs`): the session's tools: roko-std's `read_file`, `write_file`,
  `edit_file`, `glob`, `grep`, `bash`, `ls` and `web_fetch`, run by roko-std's handlers, and ACP's own `retrieve`.
  `AcpBuiltinToolHandler` (`src/bridge_events/tools.rs`) adds what an editor needs: its approval before a tool that
  writes or runs a command, and the tool call it shows.
- `forward_slash_command_streams` (`src/bridge_events/slash_commands.rs`): turns a `roko` subprocess's
  `ROKO_PROGRESS:` lines into task cards in the editor. The writer is
  `crates/roko-cli/src/graph_execution/acp_progress.rs`, switched on by `ROKO_ACP_PROGRESS=1`.

## How a request flows

1. **Transport and sessions.** `run_acp_server` (`src/handler.rs`) reads line-delimited JSON-RPC from stdin through
   `StdioTransport` and answers `initialize`, `session/new` and the other session methods from the
   `SessionManager`, which keeps one `AcpSession` per editor session. `session/set_mode` takes the mode ids
   `session/new` lists and refuses any other (`INVALID_PARAMS`). A `session/prompt` takes its session out of the
   manager and runs as its own task (`start_prompt`, then `run_begun_prompt`, the body `handle_session_prompt`
   wraps). The loop keeps reading stdin: it routes that session's `session/cancel` and the editor's replies (to a
   permission request, say) to the task, holds the session's other requests until the prompt finishes, and serves
   other sessions beside it. A second prompt for a busy session is refused (`SessionBusy`).
2. **Provider runtime.** All sessions share the manager's `ProviderHealthRegistry`, loaded from
   `.roko/learn/provider-health.json`, and one `ProviderRateLimiter` built from the config's providers and gated by
   that registry (`build_provider_rate_limiter`, `src/session.rs`). A config reload that changes the providers
   rebuilds the limiter.
3. **Model** (`src/bridge_events/routing.rs`). The model is an explicit selection, which pins the prompt; else,
   only with the `ROKO_ACP_CASCADE_SELECT` switch on and an existing `.roko/learn/cascade-router.json`, the cascade
   router's choice among providers that are healthy and not near their rate limits (`cascade_select_model`; a
   prompt reads the router and trains none); else the session's configured model (`resolve_acp_dispatch_model`).
   Slash commands and workflow templates keep their configured model. A prompt draws no prompt-experiment arm: it
   is a capture, with no check to settle a trial, and prompt experiments run on Graph tasks (find-c4e0f8).
4. **Context and system prompt**, for a single-agent prompt: knowledge from the durable store and the playbooks
   (`query_dispatch_knowledge`, `src/knowledge.rs`), resource blocks and, when prompt-time context is on,
   @-mentions, appended to the system prompt `AcpSession::build_system_prompt` builds. A workflow pipeline gets the
   user's text.
5. **Safety.** A `SafetyLayer` built for the session's mode runs `pre_dispatch_check_with_context` on the prompt; a
   missing contract fails closed, and a blocking violation ends the prompt with the reason before any provider
   starts. The session's `bash`, roko-std's, then applies roko's shell policy to every command it runs.
6. **Dispatch.** One spawned task runs the prompt: a slash command (`run_slash_command`), a workflow template's
   pipeline (`run_workflow_pipeline`, `src/runner.rs`), or one agent dispatch with failover
   (`src/bridge_events/failover.rs`): unless the model is pinned, a provider that cannot take the prompt is passed
   over, and one that refuses it hands it to the next usable model in the same turn (gap-28ceb9). Its events stream
   to the editor as `session/update` notifications (`stream_events_to_editor`).
7. **Learning writes.** Before `handle_session_prompt` returns, the prompt's episode (`.roko/episodes.jsonl`) and
   its efficiency row (`.roko/learn/efficiency.jsonl`) are written: every way a prompt ends passes through
   `settle_prompt`, which records it. The episode's distillation, and a dream when
   `[learning.dreams] trigger_on_acp_episodes` is on, go into the session's `BackgroundWork`, the server's: when
   stdin closes, the server waits for them, 30 seconds at most, before it returns, and aborts and logs what still
   runs then (gap-5f3c21).

## Invariants and files

- Nothing but JSON-RPC goes to stdout. Logs go to the log file, `.roko/acp.log` by default (`roko acp --log-file`).
- Model and user text is cut on character boundaries, never at a fixed byte offset.
- The built-in tools are roko-std's, so they refuse key files such as `.roko/.env`. `bash` runs with the gate
  policy's environment, refuses the git commands that discard work or move branches, and marks its processes as the
  session agent's (`ROKO_AGENT_ID`).
- An explicit model selection pins a prompt. Otherwise a provider that cannot take the
  prompt is passed over, and one that refuses it hands it to the next usable model in the same turn.
- A prompt's learning writes land before `handle_session_prompt` returns. The model-backed work it starts, its
  distillation and any dream, ends or is cut off before the server does.
- A mode is one of the ids `session/new` lists; no other id becomes a mode, and none becomes `code`.

Files under `.roko/`:

- It appends to `.roko/episodes.jsonl` and `.roko/learn/efficiency.jsonl`.
- It reads and writes these shared stores: `.roko/learn/provider-health.json` and
  `.roko/learn/gate-thresholds.json`. Gate thresholds are written under the same file lock that Graph runs use. It
  reads `.roko/learn/cascade-router.json` and trains no router (find-e6f156), and neither reads nor writes
  `.roko/learn/experiments.json` (find-c4e0f8).
- It reads `.roko/learn/playbooks/` and the knowledge store (`roko_neuro::KnowledgeStore`). After a turn it hands
  the episode to roko-neuro's background distillation (`roko_neuro::spawn_recorded_episode_distillation`), whose
  task the server waits for at shutdown.
- It keeps the workspace's "always allow" decisions in `.roko/trust/permissions.json`.
- It runs a dream consolidation into `.roko/dreams/` only when `[learning.dreams] trigger_on_acp_episodes` is on.

## Cargo features

None. roko-cli's `acp` feature (default) decides whether the binary includes this crate.

## Testing

```bash
cargo test -p roko-acp
cargo test -p roko-acp --test protocol_conformance
cargo test -p roko-acp --test provider_failover
```

- `tests/protocol_conformance.rs`: the protocol methods over an in-memory transport: initialize, new, list, prompt
  and cancel a session, set its mode, errors, and config warnings.
- `tests/provider_failover.rs`: failover between fake Claude CLIs, and a quarantined provider skipped next time.
- `tests/telemetry_integration.rs`: a prompt writes its episode and usage update and leaves the cascade router as it
  was; a failed dispatch still logs its episode.
- The unit tests in `src/bridge_events/tests.rs` check updates against `tests/fixtures/acp-v1-subset.schema.json`.

## Why it looks like this

- A workflow template runs this crate's pipeline directly. The graph controller it once fell back to was never
  driven (gap-38a529).
- Plan tasks, roko's chat (plain `roko`) and editor sessions build their system prompts with one constructor, so a
  pinned file keeps the working directory and session line in the prompt (find-abe4be, `8b113e7fe`).
- The crate does not depend on roko-serve, which it never used, so a serve change does not rebuild it
  (find-bd233f, `253671b1b`).
- A prompt fails over like a Graph task (gap-28ceb9).
- The session's tools are roko-std's, run by roko-std's handlers, so a tool-safety fix lands once and a model sees
  the same tools in an editor as in a plan run (find-b0ab90). What the dispatcher checks (the role's contract, the
  call's tool lists, the session's capabilities, the network policy) is not checked again here.
- Text slicing respects character boundaries, because byte slicing panicked on multibyte text (bug-24cffc).
- Gate thresholds are written under the lock with the Graph path's schema, so neither writer drops the other's
  observations (bug-7f0dc8, bug-35c901).
- `/plan-run` leaves the model choice to the ladder unless `--model` is given (backlog 3106, `a989cd094`).
