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
- `handle_session_prompt` (`src/bridge_events/mod.rs`): answers one `session/prompt` and streams `session/update`
  notifications back (`stream_events_to_editor`). Failover is in `src/bridge_events/failover.rs`.
- `run_workflow_pipeline` (`src/runner.rs`) drives `PipelineState` (`src/pipeline.rs`), a state machine with no side
  effects. `WorkflowTemplate` picks the phases: `Express`, `Standard` or `Full`. The check phase runs roko-gate's
  compile, test and clippy gates.
- `acp_builtin_tools` and `execute_acp_builtin_tool` (`src/builtin_tools.rs`): the session's own file, search and
  `bash` tools.
- `forward_slash_command_streams` (`src/bridge_events/slash_commands.rs`): turns a `roko` subprocess's
  `ROKO_PROGRESS:` lines into task cards in the editor. The writer is
  `crates/roko-cli/src/graph_execution/acp_progress.rs`, switched on by `ROKO_ACP_PROGRESS=1`.

## Invariants and files

- Nothing but JSON-RPC goes to stdout. Logs go to the log file, `.roko/acp.log` by default (`roko acp --log-file`).
- Model and user text is cut on character boundaries, never at a fixed byte offset.
- The built-in tools refuse key files such as `.roko/.env`. `bash` runs with the gate policy's environment, refuses
  the git commands that discard work or move branches, and marks its processes as the session agent's
  (`ROKO_AGENT_ID`).
- An explicit model selection or an experiment's model pins a prompt. Otherwise a provider that cannot take the
  prompt is passed over, and one that refuses it hands it to the next usable model in the same turn.
- A prompt's learning writes land before `handle_session_prompt` returns.

Files under `.roko/`:

- It appends to `.roko/episodes.jsonl` and `.roko/learn/efficiency.jsonl`.
- It reads and writes these shared stores: `.roko/learn/cascade-router.json`, `.roko/learn/provider-health.json`,
  `.roko/learn/experiments.json` and `.roko/learn/gate-thresholds.json`. Gate thresholds are written under the same
  file lock that Graph runs use.
- It reads `.roko/learn/playbooks/` and the knowledge store (`roko_neuro::KnowledgeStore`). After a turn it hands
  the episode to roko-neuro's background distillation (`roko_neuro::spawn_recorded_episode_distillation`).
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
  and cancel a session, errors, and config warnings.
- `tests/provider_failover.rs`: failover between fake Claude CLIs, and a quarantined provider skipped next time.
- `tests/telemetry_integration.rs`: a prompt writes its episode, router observation and usage update; a failed
  dispatch still logs its episode.
- The unit tests in `src/bridge_events/tests.rs` check updates against `tests/fixtures/acp-v1-subset.schema.json`.

## Why it looks like this

- A workflow template runs this crate's pipeline directly. The graph controller it once fell back to was never
  driven (gap-38a529).
- Plan tasks, `roko chat` and editor sessions build their system prompts with one constructor, so a pinned file
  keeps the working directory and session line in the prompt (find-abe4be, `8b113e7fe`).
- The crate does not depend on roko-serve, which it never used, so a serve change does not rebuild it
  (find-bd233f, `253671b1b`).
- A prompt fails over like a Graph task (gap-28ceb9).
- Text slicing respects character boundaries, because byte slicing panicked on multibyte text (bug-24cffc).
- Gate thresholds are written under the lock with the Graph path's schema, so neither writer drops the other's
  observations (bug-7f0dc8, bug-35c901).
- `/plan-run` leaves the model choice to the ladder unless `--model` is given (backlog 3106, `a989cd094`).
