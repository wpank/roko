# roko-execution

The workspace diagnostics and the authored-graph controller that roko-cli's surfaces share.

## What it is

Layer 3. It depends on roko-core and roko-graph, and only roko-cli depends on it. It holds two things:

- the diagnostic service behind `roko doctor`, `roko config doctor` and chat's `/doctor`;
- the controller `roko graph run` drives a user-written graph through.

The plan path does not go through it, and it holds no service bundle. Each surface assembles its own services
where it starts: the plan runner in `crates/roko-cli/src/graph_execution/plan_runner.rs`, `roko serve` in
`crates/roko-serve/src/service_factory.rs` and ACP in `crates/roko-acp/src/session.rs`.

## Main types and functions

- `DiagnosticService::run` (`src/diagnostics/service.rs`): runs the checks a `DiagnosticRequest` selects and
  returns a sorted `DiagnosticReport` of `DiagnosticFinding`s, each with a severity and a remediation command.
- `DiagnosticCheckId` (`src/diagnostics/types.rs`): config, credentials, disk, git, plans, toolchain, lock,
  workspace, schema version, providers and models.
- `checks` (`src/diagnostics/checks.rs`): one function per check id. `credentials_finding` is shared with
  `roko doctor`'s own report.
- `AuthoredGraphController` (`src/authored_graph.rs`): implements `ControllerLifecycle`. `preflight` checks the
  graph's declared capabilities against the workspace grant, each cell's capability needs and the graph's
  structure; `start` runs the graph on a `GraphEngine` with `default_registry` and returns an
  `AuthoredGraphReport`. `drive_controller` runs the two in order. A graph has no spend cap of its own: each entry
  cell that reaches a model (`agent.task`, `plan.run`) names its `max_usd`, and its run is held to `[budget]
  max_daily_usd` before each model call.
- Callers: `crates/roko-cli/src/doctor.rs` and `crates/roko-cli/src/chat_inline/commands/git.rs`
  (`/doctor`) call `DiagnosticService::run`. `graph_run_preflight` in
  `crates/roko-cli/src/commands/graph.rs` runs the controller's `preflight` for `roko graph run`, which then builds
  and runs the engine itself.

## Invariants and files

- A diagnostic run makes no repair: no check edits config or the workspace, or starts a long-lived server or
  provider process (`allow_repairs = false`). `apply_repair` is the separate entry point for repairs; it refuses
  without explicit approval and implements no automated repair.
- The probes are short commands: `git rev-parse` and `git --no-optional-locks status --porcelain -z`,
  `rustc --version`, `df -Pk`, `which` and `kill -0` for the lock's PID. None writes the checkout: a plain
  `git status` would write the stat data it refreshes back to `.git/index`.
- Authored graphs get `ReadFs` and `Bus` from the workspace grant alone. `WriteFs`, `Network`, `Shell`, `Llm` and
  `Secrets` need both the graph's declaration and the workspace grant (the matrix is in
  `crates/roko-graph/src/profile.rs`). A cell that needs more is refused before the graph starts, not at dispatch.
- Layer 3: the crate must never depend on roko-cli, roko-serve or roko-acp.
- It writes no `.roko/` file. The checks read `roko.toml`, `plans/` (or `.roko/plans/`),
  `.roko/runtime/roko.lock`, `.roko/VERSION`, and whether `.roko/state`, `.roko/learn` and `.roko/memory` exist.

## Cargo features

None.

## Testing

```bash
cargo test -p roko-execution
```

The tests are unit tests in `src/diagnostics/service.rs` (each check against temporary workspaces, and the fixed
adapter matrix of which caller runs which checks) and `src/authored_graph.rs` (preflight refusals and a full
`drive_controller` run). There is no `tests/` directory.

## Why it looks like this

- The checks used to be duplicated across roko-cli's doctor, preflight, config and chat code; one service runs
  them for every caller (#279).
- There is no shared service bundle. A RuntimeServices builder lived here without a production caller; it was
  removed, and each surface builds its own services (find-2ebc2a, `fcce1cf84`).
- The replan controller and the feedback settlement pipeline had no caller and were deleted: replanning is
  `crates/roko-graph/src/plan_mutation.rs`, and feedback settles through roko-cli's runtime feedback sinks
  (find-f7a624).
- The plan-generator types were deleted too: `plan_generate` in roko-cli is the only plan generator (gap-3eef6b).
- The authored-graph controller and its capability matrix come from the authored-graph runtime profile (#267).
- The `git_dirty` remediation names the uncommitted paths instead of suggesting `git add -A` (bug-8bafc0).
