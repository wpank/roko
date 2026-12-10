# roko-std

roko's built-in agent tools, the path sandbox that guards them and the per-role tool profiles, plus the in-memory
and no-op implementations of the kernel traits.

## What it is

roko-std is layer 2 (`[package.metadata.roko] layer = 2`). It depends on roko-core and roko-fs, and on roko-chain
only with its parked `chain` feature. roko-agent, roko-cli, roko-serve and roko-acp depend on it; roko-compose,
roko-gate and roko-tests use it in tests. Agents reach its tools through roko-agent's tool dispatcher, which looks a
handler up with `handler_for`, and through the tool menus that roko-agent, roko-cli and roko-serve build from its
registry.

## Main types and functions

- `ROKO_BUILTIN_TOOLS` and `TOOL_COUNT` (`src/tool/builtin/mod.rs`): the tool catalog. One module per tool in
  `src/tool/builtin/` (`read_file`, `write_file`, `edit_file`, `bash`, `grep`, `run_tests`, `apply_patch` and the
  rest) defines its name, description and `tool_def`; `src/tool/builtin/github.rs` adds the GitHub MCP entries.
- `StaticToolRegistry` and `DynamicToolRegistry` (`src/tool/registry.rs`): `ToolRegistry` implementations over the
  catalog.
- `handler_for` (`src/tool/handlers.rs`): the `ToolHandler` that runs a tool, by name.
- `resolve_path` and `refuse_key_file_in_command` (`src/tool/builtin/sandbox.rs`): the one place that decides which
  file a path argument names and whether a tool may touch it. roko-agent's safety layer calls the same functions.
- `run_tests` (`src/tool/builtin/run_tests.rs`): runs the project's tests, or, with `build: "checks"`, the task's own
  checks mid-try (`src/tool/builtin/task_checks.rs`).
- `CheckoutState` (`src/tool/builtin/checkout_state.rs`) and `snapshot_tree` (`src/tool/builtin/checkout_tree.rs`):
  what a run changed in a checkout it should leave alone, and the git tree a try's checks judged. roko-cli's task
  dispatch uses both.
- `RoleToolProfile` and `denied_tools_for_role` (`src/roles.rs`): the tools each role may not use, for the task
  parser's role defaults, the Claude CLI tool menu and Graph dispatch.
- `SandboxConfig` (`src/tool/sandbox_config.rs`): declarative limits for plugin-declared tools, by plugin tier.
- `MemorySubstrate` (`src/memory.rs`): an in-memory `Store` for tests and ephemeral state.
- `NoOpScorer`, `NoOpGate`, `NoOpComposer` and `NoOpPolicy` (`src/noop.rs`): do-nothing implementations of the
  kernel's `Score`, `Verify`, `Compose` and `React`. `SumScorer`, `MulScorer` and `ConstScorer` (`src/scorer.rs`)
  combine scorers.
- `MockToolDispatcher` (`src/tool/mock_dispatcher.rs`): records tool calls and returns canned results.

```rust
use roko_core::{Context, Query, Store};
use roko_std::MemorySubstrate;

let store = MemorySubstrate::new();
store.put(signal).await?;
let hits = store.query(&Query::all(), &Context::now()).await?;
```

## Invariants and files

- No tool is advertised without a handler: without `chain`, the `chain.*` tools are absent from the catalog and
  `handler_for` returns `None` for them.
- Every file tool resolves its path argument with `resolve_path`, which follows each symlink the way the OS would,
  and opens the path it judged. It refuses provider key files, a config file that holds a secret and the audit vault,
  inside the worktree too, and anything outside the worktree. The tools check this themselves, so the block holds
  whichever dispatcher runs them.
- `write_file` stages its content in a uniquely named `O_EXCL` file (`roko_fs::atomic`), so a symlink planted in the
  worktree cannot redirect the write.
- The `bash` tool has no path confinement and there is no OS sandbox; it refuses a command that names, searches or
  reads a key file. Each tool command leads its own process group, dies with its call and carries `ROKO_AGENT_ID`.
- The profiles in `src/roles.rs` deny what roko-agent's bundled role contracts forbid; a test in roko-agent keeps the
  two in step.

Files: the tools act on the worktree they are given. `run_tests` with `build: "checks"` reads the attempt's checks
from `.roko/state/task-checks/<attempt>.json`, which roko-cli's dispatch writes outside the agent's checkout, and
appends each run to `.roko/state/task-checks/<attempt>.runs.jsonl` (`task_checks_path`, `task_check_runs_path`).

## Cargo features

- `chain` (off by default; parked, decision 9201): roko-chain, and the chain tools with their handlers in the catalog.
  The `chain` features of roko-agent, roko-cli and roko-serve turn it on.

## Testing

```bash
cargo test -p roko-std
cargo test -p roko-std --features chain chain_tools_have_handlers_when_feature_enabled
```

- `tests/builtin_handlers.rs`: each handler through `ToolHandler::execute`, with a real temporary directory as the
  worktree, so the sandbox checks run against a real filesystem.
- `tests/golden_tools.rs`: every built-in definition has a name, a description and an object schema.
- `tests/property_tests.rs`: proptest over tool inputs: no panics, write-read round trips, idempotent edits.
- `src/tool/builtin/sandbox/secret_read_cases.txt`: the commands that must not read a key file. The sandbox's tests,
  roko-agent's Claude CLI guard tests and the guard script (`crates/roko-agent/src/claude_cli_guard.py`) share it.

## Why it looks like this

- One resolver judges a path by the file it reaches, so the dispatcher's check and the handler's own check judge the
  same file, and `write_file` stages in a fresh `O_EXCL` file (fc9192317).
- The bash tool's key-file screen covers recursive searches and the guard's other search forms, and refuses what it
  cannot follow (bug-fa1537, bug-77413c, bug-bb3262). Commands get no path confinement because there is no OS
  sandbox to give it (gap-8f8544).
- A tool command in roko's own process group could take roko serve down with a cancel, so each one leads its own
  group (bug-c83c84, 0400e85c0). It carries `ROKO_AGENT_ID` so that `roko safety release` refuses to run under it
  (gap-31e8a7).
- `run_tests` can run a task's own checks so a compile error costs a turn, not a whole try (gap-770cb5).
- A role's denied tools were defined twice and disagreed by provider family; each role takes the stricter list and a
  test keeps the two in step (534e76fd8).
- Chain tools join the catalog only with `chain`, so no model is offered a tool that has no handler (decision 9201).
