# Plan Execution Example

This guide walks through running a plan on roko's Graph engine, from writing
a `tasks.toml` to reading what its checks found.

## Prerequisites

```bash
# Build roko (requires Rust 1.91+)
cargo build -p roko-cli

# Initialize a workspace if you haven't already
cargo run -p roko-cli -- init

# Verify your setup
cargo run -p roko-cli -- doctor
```

You need at least one LLM provider configured in `roko.toml`. Run
`cargo run -p roko-cli -- config providers list` to check. Run plans inside a
git repository: each task works in a git worktree of its own.

## 1. The tasks.toml Format

Every plan lives in a directory under `plans/` and must contain a `tasks.toml`.
Here is a minimal example:

```toml
[meta]
plan = "my-first-plan"
total = 2
done = 0
status = "fixture"
max_parallel = 1
skip_enrichment = true
estimated_total_minutes = 5

[[task]]
id = "T01"
title = "Create a greeting module"
description = """Create `src/greeting.rs` with a public function
`pub fn hello(name: &str) -> String` that returns "Hello, {name}!"."""
status = "ready"
tier = "mechanical"
max_loc = 10
files = ["src/greeting.rs"]
role = "implementer"
depends_on = []

[[task.verify]]
phase = "structural"
command = "test -f src/greeting.rs"
fail_msg = "src/greeting.rs was not created"

[[task.verify]]
phase = "compile"
command = "cargo check --quiet"
fail_msg = "Code does not compile"

[[task]]
id = "T02"
title = "Add a test for the greeting module"
description = """Add a test in `src/greeting.rs` or `tests/greeting.rs` that
calls `hello("world")` and asserts the result equals "Hello, world!"."""
status = "ready"
tier = "mechanical"
max_loc = 15
files = ["tests/greeting.rs"]
role = "implementer"
depends_on = ["T01"]

[[task.verify]]
phase = "test"
command = "cargo test --quiet -- greeting"
fail_msg = "Greeting test does not pass"
```

### Key fields

| Field | Required | Description |
|---|---|---|
| `[meta].plan` | Yes | Plan identifier (used in logs and state) |
| `[meta].total` | Yes | Total task count |
| `[meta].max_parallel` | No | Maximum concurrent tasks (default 1) |
| `[meta].skip_enrichment` | No | Skip prompt enrichment for simple plans |
| `[[task]].id` | Yes | Unique task identifier within the plan |
| `[[task]].title` | Yes | Human-readable task title |
| `[[task]].description` | Yes | Full instructions for the agent |
| `[[task]].status` | Yes | Must be `"ready"` for executable tasks |
| `[[task]].tier` | Yes | Complexity: `mechanical`, `focused`, or `integrative` |
| `[[task]].max_loc` | No | Lines-of-code budget hint for the agent |
| `[[task]].files` | No | Files the task is expected to create or modify |
| `[[task]].role` | Yes | Agent role: `implementer`, `scribe`, `quick-reviewer`, etc. |
| `[[task]].depends_on` | Yes | List of task IDs that must complete first |
| `[[task.verify]]` | Yes | One or more verification commands |

### Verification phases

Each task should have at least one `[[task.verify]]` block. Common phases:

- `structural` -- file existence and structure checks
- `compile` -- compilation / syntax validation
- `test` -- test suite execution
- `evidence` -- cross-file traceability checks
- `acceptance` -- final acceptance criteria

### Optional context block

For tasks that need specific file context, add a `[task.context]` section:

```toml
[task.context]
read_files = [
    { path = "src/lib.rs", lines = "1-50", why = "Understand the module structure." },
]
symbols = [
    "pub fn hello — the function to implement",
]
anti_patterns = [
    "Do not modify any existing files.",
]
```

## 2. Validate the Plan

Before executing, validate the plan structure:

```bash
cargo run -p roko-cli -- plan validate plans/my-first-plan
```

It lists each problem once, under its task. A plan with none ends with
`✓ Ready to run` and a `Next` line naming the command that runs it.

## 3. Execute the Plan

```bash
cargo run -p roko-cli -- run plans/my-first-plan
```

This is the same run as `roko plan run plans/my-first-plan`, which takes
every plan-run option. On a terminal it shows the live view: a line per task
with what it is doing, and a footer of tasks done, time and spend. `--tui`
opens the full-screen dashboard instead, and `roko plan run --no-tui` prints
plain lines. It ends with a summary and one `Next` command.

### What happens during execution

1. roko loads `tasks.toml` and checks the task graph, as `plan validate` does.
2. Each task starts once the tasks it depends on have passed, at most
   `[meta].max_parallel` at a time, each in its own git worktree.
3. For each task, roko assembles the prompt from the task's role template and
   declared context, and sends it to the task's model: a `--model` pin or the
   task's model hint, else its rung on the model ladder, else the learned
   router's pick.
4. roko checks each try: first what the try changed (a try that weakens or
   edits its own checks is turned down), then the task's `[[task.verify]]`
   steps, then the workspace's `[[gates.rungs]]` from `roko.toml`
   (`workspace_rungs = false` in `[meta]` skips those).
5. A failed check goes back to the agent, with what it printed, for another
   try. After two failed tries on one model the task moves up the ladder to a
   stronger model, at most two steps.
6. When every task has passed, roko merges the work into the run's batch
   branch, `roko/work/<plan>`, and runs the plan's own check (`[meta] verify`)
   on the merged result. Your checkout is not changed: the run ends by
   printing the command that takes the work into it.
7. Progress is checkpointed after every task under `.roko/state/graph/<plan>/`
   (`checkpoint.json`, `activities.jsonl`, `costs.json`), and each try's
   verdict is recorded in `.roko/runs/<run>/attempts.jsonl`.

## 4. Resume an Interrupted Plan

If execution is interrupted (Ctrl+C, crash, network failure), resume from the
last checkpoint:

```bash
cargo run -p roko-cli -- plan run plans/my-first-plan --resume-plan
```

Passed tasks stay done: the run continues from the checkpoint under
`.roko/state/graph/<plan>/`. `--fresh` archives the old run state and starts
over.

## 5. Monitor Execution

### Interactive TUI

```bash
cargo run -p roko-cli -- dashboard
```

Use F1-F10 to switch between tabs. The Plans tab (F2) shows task progress,
gate results, and cost tracking in real time.

### CLI status

```bash
cargo run -p roko-cli -- plan status plans/my-first-plan   # the plan's last run, task by task
cargo run -p roko-cli -- status                            # every run: what is running, how runs ended
```

### HTTP API (if `roko serve` is running)

The `/api/` routes need the launch token `roko serve` writes to
`.roko/runtime/serve.token`, or an API key:

```bash
KEY=$(cat .roko/runtime/serve.token)

# Plan status
curl -s -H "X-Api-Key: $KEY" http://localhost:6677/api/plans/my-first-plan/status | jq .

# Gate results
curl -s -H "X-Api-Key: $KEY" http://localhost:6677/api/plans/my-first-plan/gates | jq .

# Real-time SSE event stream
curl -N -H "X-Api-Key: $KEY" http://localhost:6677/api/events
```

## 6. Inspect Results

After execution, check the learning data:

```bash
# Efficiency metrics
cargo run -p roko-cli -- learn efficiency

# Episode history
cargo run -p roko-cli -- learn episodes

# Cascade router state (model routing decisions)
cargo run -p roko-cli -- learn router
```

## 7. Common Troubleshooting

### No provider can run the task

If the run stops before any agent starts because no configured model can run,
`cargo run -p roko-cli -- doctor` names each rung of the model ladder that
cannot run on this machine, and why. To add a provider, add it to `roko.toml`:

```toml
[providers.anthropic]
kind = "anthropic_api"
api_key_env = "ANTHROPIC_API_KEY"

[models.sonnet]
provider = "anthropic"
slug = "claude-sonnet-4-5"
```

Then set the environment variable: `export ANTHROPIC_API_KEY=sk-ant-...`

### A task keeps failing its checks

A failed check goes back to the agent with what it printed, and after two
failed tries on one model the task moves up the model ladder. If the run still
ends with the task failed:

1. `cargo run -p roko-cli -- diagnose my-first-plan` shows each try of the
   failed task with its failing check and what the check printed, and ends with
   the command that runs it again.
2. Run the verify command yourself to see whether the check or the work is
   wrong.
3. Fix the task's description or its `[[task.verify]]` step in `tasks.toml`,
   then run the command `diagnose` named.

### Starting over

`--resume-plan` keeps the tasks that passed. To run every task again, for
example after changing the task definitions:

```bash
cargo run -p roko-cli -- plan run plans/my-first-plan --fresh
```

`--fresh` archives the plan's earlier run state, so every task runs again.

### Disk space issues

The runner checks disk space before starting. If it refuses to run:

```bash
cargo run -p roko-cli -- doctor disk
```

Clean up stale build artifacts:

```bash
cargo clean
```

## 8. Reference Plans

The repository includes several example plans you can study. The full list,
with run commands, is in [`plans/demos/README.md`](../../plans/demos/README.md):

| Plan | Description |
|---|---|
| `plans/demos/parallel-plans/demo-hello-world/` | One task that writes a hello-world program; also runs on the free fake agent |
| `plans/demos/demo-hello/` | Single-task smoke test (simplest possible plan) |
| `plans/demos/demo-multistage/` | 5-task pipeline: discovery, evidence, decision, validation, review |
| `plans/demos/demo-parallel-integration/` | Demonstrates parallel task execution |
| `plans/demos/_cli/demo-resume-recovery/` | A run that stops after its first task, and a second command that resumes it |
