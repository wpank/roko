# 28. CLI Reference

> **Implementation status**: WIRED -- The CLI is the primary control surface for the entire
> Roko toolkit. Every command documented here has a corresponding Clap subcommand in
> `crates/roko-cli/src/main.rs`. Commands are verified against the `roko --help` tree and
> the six depth files in `docs/v3/depth/28-CLI-*.md`.

---

## Table of contents

1. [Overview](#overview)
2. [Installation and first run](#installation-and-first-run)
3. [Global flags](#global-flags)
4. [Exit codes](#exit-codes)
5. [Core workflow](#core-workflow)
6. [Planning](#planning)
7. [Agents](#agents)
8. [Research](#research)
9. [Knowledge](#knowledge)
10. [Learning and feedback](#learning-and-feedback)
11. [Safety and audits](#safety-and-audits)
12. [Jobs](#jobs)
13. [Configuration](#configuration)
14. [Server and deployment](#server-and-deployment)
15. [Graph, feeds, recipes, and triggers](#graph-feeds-recipes-and-triggers)
16. [Utilities](#utilities)
17. [Interactive dashboard](#interactive-dashboard)
18. [Authentication](#authentication)
19. [Vision loop](#vision-loop)
20. [Benchmarks](#benchmarks)
21. [Environment variables](#environment-variables)
22. [Config file locations and precedence](#config-file-locations-and-precedence)
23. [Data directory layout](#data-directory-layout)
24. [In-progress changes](#in-progress-changes)
25. [Removed commands](#removed-commands)
26. [Troubleshooting](#troubleshooting)
27. [Build requirements](#build-requirements)

---

## Overview

Roko is a Rust toolkit for building agents that build themselves. The CLI is the primary
control surface. You use it to turn a request (a prompt or a written spec) into an
implementation plan, execute the plan with LLM agents, validate results through a gate
pipeline, learn from every run, and persist everything so it can resume if interrupted.

### Command tree

```mermaid
graph LR
    roko((roko))

    roko --- run[run]
    roko --- status[status]
    roko --- show[show]
    roko --- doctor[doctor]

    roko --- plan[plan]
    plan --- plan_generate[generate]
    plan --- plan_create[create]
    plan --- plan_validate[validate]
    plan --- plan_import[import]
    plan --- plan_run[run]
    plan --- plan_list[list]
    plan --- plan_index[index]
    plan --- plan_queue[queue]

    roko --- agent[agent]
    agent --- agent_create[create]
    agent --- agent_start[start]
    agent --- agent_stop[stop]
    agent --- agent_list[list]
    agent --- agent_serve[serve]
    agent --- agent_chat[chat]

    roko --- research[research]
    research --- res_topic[topic]
    research --- res_search[search]
    research --- res_enhance[enhance-plan/tasks]

    roko --- knowledge[knowledge]
    knowledge --- k_query[query]
    knowledge --- k_dream[dream]
    knowledge --- k_export[export/import]
    knowledge --- k_custody[custody]

    roko --- learn[learn]
    learn --- l_all[all]
    learn --- l_gates[gates]
    learn --- l_reflexes[reflexes]
    learn --- l_inspect[inspect]

    roko --- config[config]
    config --- cfg_init[init/show/set]
    config --- cfg_providers[providers]
    config --- cfg_models[models]
    config --- cfg_plugins[plugins]
    config --- cfg_mcp[mcp]

    roko --- serve[serve]
    roko --- acp[acp]
    roko --- dashboard[dashboard]
    roko --- graph_cmd[graph]
    roko --- feed[feed]
    roko --- trigger[trigger]
```

The full self-hosting workflow, plan first:

```mermaid
flowchart TD
    A["roko plan generate '...'\nAgent writes plans/&lt;slug&gt;/tasks.toml"] --> B["roko research enhance-plan &lt;slug&gt;\nOptional: research-backed improvements"]
    B --> C["Review or edit\nplans/&lt;slug&gt;/tasks.toml"]
    C --> E["roko plan validate plans/&lt;slug&gt;\nLint without executing"]
    E --> F["roko run plans/&lt;slug&gt;\nExecute: agents + gates + persist"]

    F --> G{"Gate\npass?"}
    G -- Yes --> H["roko status\nInspect results"]
    G -- No --> I["Retry with the gate's\nfeedback (up to max_retries)"]
    I --> F

    F -.-> J["roko dashboard\nWatch live in the TUI"]

    H --> K["roko learn all\nReview learning state"]
    K --> L["roko knowledge dream run\nOffline consolidation"]
    L -.-> A

    style A fill:#e8f5e9
    style F fill:#e3f2fd
    style G fill:#fff3e0
    style L fill:#f3e5f5
```

`roko run --plan "..."` does the first and last steps in one command: it writes the plan,
shows it, and asks before running it. For a small change, `roko run "..."` is enough: it
sizes the prompt and runs a small change as one checked task, and writes a plan first only
when the work is larger. Write the plan yourself (`roko plan generate`, or
`roko run --plan --dry-run`) when you want to review or edit it before anything runs.

---

## Installation and first run

Roko requires Rust 1.91 or later (needed for `alloy` dependencies).

```bash
rustup update stable
cargo build --workspace
```

Initialize a workspace:

```bash
cd /your/project
roko init
roko setup --global           # Interactive wizard for the global config
roko doctor                   # Verify everything is wired
```

---

## Global flags

These flags are `global = true`: each is accepted before the subcommand or after it
(`roko --json status` and `roko status --json` are the same).

| Flag | Type | Default | Description |
|---|---|---|---|
| `--config <path>` | path | `./roko.toml` | Override the config file location. |
| `--model <string>` | string | from config | Force the model for this invocation; bypasses adaptive routing. Aliases: `--force-model`, `--force-backend`. |
| `--repo <path>` | path | cwd | Set the repository / working directory root. |
| `--workdir <path>` | path | `--repo`, else cwd | The workspace to work in (the directory with `roko.toml` and `.roko/`), used as given; it wins over `--repo`. No subcommand declares its own. |
| `--json` | flag | false | Emit JSON output instead of human-readable text: one document, or the error document on a failure. A command with no JSON form refuses it ([Exit codes](#exit-codes)); the views that still print text are under [In-progress changes](#in-progress-changes). |
| `--log-format text\|json` | enum | `text` | Tracing log format. |
| `--quiet` | flag | false | Suppress non-essential output. |
| `-v`, `--verbose` | flag | false | Enable verbose tracing output to stderr. Without this, tracing goes only to `.roko/roko.log`. |
| `--color auto\|always\|never` | enum | `auto` | Control ANSI color output, for every command. Respects `NO_COLOR`, `CLICOLOR`, `CLICOLOR_FORCE` and `TERM=dumb`. |
| `--timing` | flag | false | Print elapsed time after command execution. Also enabled by `ROKO_TIMING=1`. |
| `--no-serve` | flag | false | Do not start the HTTP control plane in the background. |

`--role <string>` and `--effort low|medium|high|max` are options of the two commands that start their
own agent calls, `roko run` and `roko research` (which also takes `--resume <session>`); `ROKO_ROLE` and
`ROKO_EFFORT` stand in for them there. A plan run takes each task's role and effort from the plan and
`[agent]`. `roko daemon start` runs roko in the background.

**Effort levels:**

| Value | Description |
|---|---|
| `low` | Minimal reasoning -- fast, cheap. |
| `medium` | Balanced reasoning (default). |
| `high` | Thorough reasoning. |
| `max` | Maximum reasoning -- slowest, most expensive. |

**Color auto-mode precedence** (highest first), for every command's output:

1. `NO_COLOR` set and non-empty -> off
2. `CLICOLOR_FORCE` set and not `"0"` -> on
3. `CLICOLOR=0` or `TERM=dumb` -> off
4. the output stream is a TTY -> on
5. otherwise -> off

So a pipe, a file or CI gets plain text unless `--color always` or `CLICOLOR_FORCE` asks for color.

---

## Exit codes

| Code | Constant | Meaning |
|---|---|---|
| `0` | `EXIT_SUCCESS` | The command did what it was asked, or a view showed what there is, nothing included. |
| `1` | `EXIT_FAILURE` | The command ran and its answer is a failure: a run, gate, check or validation failed, what it was asked about is not there, or it refused the request. |
| `2` | `EXIT_SYSTEM_ERROR` | Something outside the request stopped the command: I/O, config or infrastructure, such as a roko serve that is not running. An error a command does not classify exits 2, as clap does on a command line it cannot parse. |

A failure always says so on stderr: `error: <what failed>`, then `hint: <what to do>` when there is one. Under
`--json` the same failure is also one line on stdout, the error document
(`crates/roko-cli/src/cli_output.rs`):

```json
{"error": "trigger 'nightly' not found", "hint": "run `roko trigger list` to see the triggers", "code": "not_found"}
```

`error` is always there; `hint`, `code` (a stable name a script can match, such as `not_found`, `disabled`,
`lease_held` or `serve_not_running`) and `details` (structured context, such as a job's id) appear when the failure
has them. `roko serve --detach|status|stop|restart --json` keep their own document, `{"ok": false, "error": {"code":
…, "message": …}}`, which the Hermes plugin reads.

A lookup that finds nothing is an answer, not a system error: when a command is given a plan, a recipe, a job, a
signal hash, a graph file or a work item that is not there, it exits 1 with a hint and the code `not_found`
(`diagnose` of a plan with no run, `replay` of a hash that is not 64 hex characters, `recipe show`, `plan show`,
`job show` of a missing id). A value outside an option's fixed choices is a command line roko cannot use, and exits
2 as clap's own refusals do.

`--json` is a global flag, so every command accepts it. A command whose answer a script reads prints one JSON
document under it (`whoami`, `logout`, `login --api-key --check`, the `index` commands, `run --dry-run`). One whose
output is a guide for the person at the terminal refuses it rather than print text a script cannot read: `setup`,
`init`, `dashboard`, `demo`, and a `login` that asks for a key or opens the browser exit 1 with
``"`roko <command>` has no JSON output"`` and the code `json_unsupported`.

The `validate` commands (`config`, `plan`, `plan queue`, `recipe` and `graph`) answer "is this valid?" alike: they
print their report, and exit 0 when the input is valid and 1 when it is not, a file that does not parse included.
Under `--json` the report has `valid` and the findings, as `errors` and `warnings` (`plan validate` lists them per plan
under `plans`). An input that is not there is a failure like any lookup (exit 1, `not_found`); one they cannot read
is an error (exit 2).

---

## Core workflow

### `roko init`

Create `.roko/` and a default `roko.toml` in the target directory.

```
roko init [path] [--cloud] [--profile <name>] [--demo]
```

| Arg/Flag | Default | Description |
|---|---|---|
| `path` | `--workdir`, else `--repo`, else cwd | Directory to initialize. A path that names another directory than `--workdir` or `--repo` is refused. |
| `--cloud` | false | Generate cloud-ready defaults for deployment. |
| `--profile <name>` | -- | Project profile: `rust`, `typescript`, `go`, `python`, `general`. |
| `--demo` | false | Seed realistic demo data after initialization. |

```bash
roko init
roko init /path/to/project --profile rust
roko init --cloud --demo
```

---

### `roko setup`

roko's one onboarding command. In a workspace it detects the providers, stores a typed API
key in `~/.roko/.env`, runs `roko init` when there is no `roko.toml`, adds the detected
providers to it and runs `roko doctor`. With `--global` it writes the user's global config
(`~/.roko/config.toml`) instead: the agent CLI (picked from the LLM CLIs on `PATH`), the token
budget and the default gates.

```
roko setup [--workdir <path>] [--yes | --quick]
roko setup --global [--agent <cmd>] [--model <model>] [--budget <n>] [--enable-gates]
                    [--path <file>] [--non-interactive] [--yes]
```

| Flag | Default | Description |
|---|---|---|
| `--workdir <path>` | cwd | Directory to set up. |
| `--yes` | false | Non-interactive mode: skip prompts, use first available provider. With `--global`: write without asking to confirm. |
| `--quick` | false | Detect every available provider, write them all to `roko.toml`, print a summary; no prompts and no doctor. |
| `--global` | false | Write the global config instead of setting up the workspace. |
| `--agent <cmd>` | asked | With `--global`: the agent command, which skips the picker. |
| `--model <model>` | none | With `--global`: the model to write as `agent.default_model` (for `ollama`, the model its args run). |
| `--budget <n>` | asked | With `--global`: the token budget for prompt composition (8000 with `--non-interactive`). |
| `--enable-gates` | false | With `--global`: write the default cargo compile and clippy gates. |
| `--path <file>` | `~/.roko/config.toml` | With `--global`: write this file instead. |
| `--non-interactive` | false | With `--global`: ask nothing; needs `--agent` and takes the defaults for the rest. |

```bash
roko setup
roko setup --global
roko setup --global --agent claude --non-interactive
```

---

### `roko run`

The one entry point for work. `roko run` takes a prompt or an existing plan directory:

| Form | What it does |
|---|---|
| `roko run "<prompt>"` | Size the prompt. A small change runs as one checked task; a larger one gets a plan written first (`plans/<slug>/tasks.toml`), which then runs. |
| `roko run --plan "<prompt>"` | Always write a plan first. Roko shows the plan being written, then its tasks, and on a terminal asks before running it; `--yes` skips the question. With no terminal to ask on, only `--yes` runs it: without it roko keeps the plan, prints the command that runs it and exits 2. |
| `roko run --plan --dry-run "<prompt>"` | Write the plan and stop. Review or edit `plans/<slug>/`, then run it with `roko run plans/<slug>`. |
| `roko run --dry-run "<prompt>"` | Show how the prompt would run (size, route, gates). Runs nothing. Under `--json`, one document of the same facts, `"ran": false`. |
| `roko run plans/<slug>` | Run an existing plan directory; the same run as `roko plan run plans/<slug>`. |
| `roko run plans/` | Run every plan under `plans/`. |
| `roko run <word>` | One word that names a plan (`plans/<word>`) runs neither as a prompt nor as the plan: roko says `roko run plans/<word>` runs it, runs nothing and exits 1 (code `names_a_plan`; under `--json` the details are `ran`, `plan_dir` and `next`). |

```
roko run <prompt...|plan-dir> [--plan] [--dry-run] [--yes]
                              [--complexity trivial|simple|medium|complex]
                              [--context <path>...] [--no-cascade] [--provider <name>]
                              [--role <role>] [--effort low|medium|high|max]
                              [--workdir <path>] [--max-retries <n>] [--domain <label>]
                              [--serve] [--share] [--fresh] [--resume-plan [<path>]]
                              [--no-holdout] [--no-audit] [--tui]
```

| Arg/Flag | Default | Description |
|---|---|---|
| `<prompt...>` or `<plan-dir>` | required | A natural-language request (quote it), or a plan directory such as `plans/<slug>` or `plans/`. |
| `--plan` | false | Always write a plan first, whatever the size of the prompt. |
| `--dry-run` | false | With `--plan`: write the plan and stop. Without it: show the size, route and gates the prompt would get, and run nothing. With a plan directory: preview the plan, as `roko plan run --dry-run` does. |
| `--yes`, `-y` | false | With `--plan`: run the plan it writes without asking first. Nothing else agrees for you (`--json` does not). |
| `--complexity <level>` | auto | Force the size: `trivial` and `simple` run one task; `medium` and `complex` write a plan. `standard` is accepted for `medium`. |
| `--context <path>` | -- | Extra context for the planner: files, directories or globs (repeatable). |
| `--no-cascade` | false | Disable cascade routing for this run. |
| `--provider <name>` | config | One-task runs only: the provider of the task's agent. |
| `--role <role>` | `implementer` | One-task runs only: the task's role, one a plan task can take; any other stops the run with the list. `ROKO_ROLE` stands in for it. |
| `--effort <level>` | config | Reasoning effort (`low`, `medium`, `high`, `max`) of the run's agent calls, over `[agent] default_effort`: the one task's, or, when `roko run` writes a plan, the planner's (default `high`) and the plan's tasks'. A plan directory's tasks take their effort from the plan and `[agent]`, so a plan directory refuses it. `ROKO_EFFORT` stands in for it. |
| `--workdir <path>` | cwd | Override the working directory. |
| `--max-retries <n>` | config | Maximum retry attempts per task. A task that fails its gates is retried with the gate's feedback. |
| `--domain <label>` | `[project] default_domain` | One-task runs only: the task's work domain (`code`, `research`, `docs`, `chain` or a custom label), which picks its tool policy and its verifier pack (`[gates.packs.<label>]`; a domain other than `code` without a pack gets no workspace rungs). |
| `--serve` | false | Start the HTTP control plane alongside the run. One-task runs only. |
| `--share` | false | Generate a shareable URL (starts serve if needed). One-task runs only. |
| `--fresh` | false | Plan directory only: archive existing state and start from scratch. |
| `--resume-plan [<path>]` | -- | Plan directory only: resume from the last checkpoint (default `.roko/state/graph/`). |
| `--no-holdout` | false | Maximize mode for this run alone (decision 4115), as `[experiments] maximize = true` is for every run: every holdout rate and the routing exploration rate are 0, so no learning loop is withheld, no route explores, and the spec gate holds out none of its decisions (`[spec_quality] holdout_frac` counts as 0). Every decision is still logged. |
| `--no-audit` | false | Run no audits for this run alone (decision 7103), as `[audit] enabled = false` does for every run: no green attempt is drawn for a deep audit (see [`roko audit`](#roko-audit)), so audits spend nothing. |
| `--tui` | false | Plan directory only: open the full-screen dashboard on a terminal instead of the live view, as `roko plan run --tui` does. |

`--no-holdout` and `--no-audit` apply however the prompt runs: as one task, or as a plan written
first. With a plan directory they apply as on `roko plan run`, which refuses them while a server
owns the workspace.

An option that the run doesn't use is refused by name, with exit 1, before anything runs:

| Option | Used by |
|---|---|
| `--max-retries`, `--no-holdout`, `--no-audit` | every run |
| `--fresh`, `--resume-plan`, `--tui` | a plan directory |
| `--dry-run` | a plan directory, or a prompt without `--serve` or `--share` |
| `--effort`, `--no-cascade` | a prompt |
| `--role`, `--domain`, `--provider` | a prompt that runs as one task (`--serve` and `--share` run one) |
| `--context` | a prompt that gets a plan, sized for one or with `--plan` |
| `--complexity` | a prompt that is sized: not with `--plan`, `--serve` or `--share` |
| `--plan`, `--serve`, `--share` | a prompt; `--plan` not with `--serve` or `--share` |
| `--yes` | `--plan` |

A dry run takes the options of the same run without `--dry-run`. An `--effort` or `--role` that only
repeats `ROKO_EFFORT` or `ROKO_ROLE` is not refused: a variable set for every command asks nothing of
one run.

The [global flags](#global-flags) (`--model`, `--json`, `--quiet` and the rest) apply as usual. For
the full set of plan-run options (budgets, worktrees, topology, the dashboard), use
[`roko plan run`](#roko-plan-run). What a run prints, the live view and its summary, is
described there under [What a run shows](#what-a-run-shows).

##### Writing a plan

While `roko run` writes a plan, with `--plan` or for a prompt sized for one, it shows the writing the way the run
view shows a run:
- a header quoting the request, with the planner's model and the cap;
- on a terminal, one live line that says what the writer is doing (asking the model, fixing the plan, saving it),
  over its time and spend on glass;
- in a pipe or CI, one line each time it moves on;
- then the plan written: its directory, tasks, checks, time and spend, its tasks as the run will show them, and
  what roko notices about it, in plain words.

On a terminal it then asks `Run it now? [Y/n]`, and the run follows with its own view. `--dry-run` ends with
`Next  roko run plans/<slug>`, and so does a plan you keep. With no terminal to ask on and no `--yes`, roko keeps
the plan the same way and exits 2 without running it. A write that fails says why in one sentence, with a
command to paste. `--quiet` shows none of it, and `--json` shows it only when roko asks, on stderr, so stdout
stays JSON.

```text
◆ roko  run “Add a farewell command”
  writing a plan first · glm-4.7 · cap $2.00

  ✓ Plan written  plans/add-a-farewell-command · 2 tasks · 2 checks · a plan check · 0.3s · <$0.01

  ○ task 1  Add farewell to the greeting module
  ○ task 2  Say goodbye from the command line    after task 1

  Task 1 and task 2 name no files to read first, so their agents start without that context.

  Next  roko run plans/add-a-farewell-command
```

`roko run` does not classify intent: a question is not routed to research. Ask questions
with `roko think "<question>"` or `roko research topic "<topic>"`.

```bash
roko run "add a unit test for the config parser"   # one change, checked
roko run --plan "Add OAuth2 login"                 # write a plan, review it, run it
roko run --plan --dry-run "Add OAuth2 login"       # write plans/add-oauth2-login/ and stop
roko run plans/add-oauth2-login                    # run an existing plan
roko run --dry-run "Refactor the API errors"       # show size, route and gates; run nothing
```

`roko do`, `roko develop` and `roko prd` were removed; see
[Removed commands](#removed-commands) for what replaces each.

With no subcommand, a quoted prompt of several words is one chat turn, not a run: Roko sends it to
the chat agent, prints the reply on stdout and exits, and nothing is planned or checked. Text piped
on stdin (`echo "…" | roko`) is one chat turn too. A single word is read as a subcommand, so a
one-word prompt is refused as an unknown command; send it with `roko run <word>`.

```bash
roko "Explain how the login flow works"   # one chat turn; prints the reply
roko run "Fix the login bug"              # a checked run
```

When invoked with no arguments and stdin is a TTY, Roko launches the unified chat REPL.

---

### `roko status` (alias: `roko s`)

Say what is running, how the last runs ended, what they spent, and the one thing to do next:

```
◆ roko  status greeting-app
  3 plans · $0.84 today · $0.84 this month

  ✗ broken     failed 2 min ago   0/1 task    $0.30
  ✓ greeting   done 3 min ago     3/3 tasks   $0.44  not merged

  Next  roko diagnose broken
```

It lists the newest five runs, from their plans' checkpoints. Next is the newest run's that wants something:
- a failed run's `roko diagnose <plan>`;
- a stopped or interrupted run's `roko run <plan-dir> --resume-plan`;
- the merge command of delivered work your checkout doesn't have yet.

Calls with no known price, which the spend leaves out, get a line of their own. `--details` adds roko's
internals below: signal counts, efficiency events by role, prompt experiments, adaptive gate thresholds, and cost
by model and plan.

```
roko status [--workdir <path>] [--details] [--quick] [--cfactor]
```

| Flag | Default | Description |
|---|---|---|
| `--workdir <path>` | cwd | Directory containing `.roko/`. |
| `--details` | false | Also print roko's internals: signal counts, efficiency events, experiments, gate thresholds, cost by model and plan. |
| `--quick` | false | Print a compact 3-line health summary (provider, learning state, workspace); exit 1 when no provider is set up or there is no `roko.toml`. With `--json`, the same values: `provider` (null when none), `learning`, `workspace`, `roko_toml`, `healthy`. Not with `--details` or `--cfactor`. |
| `--cfactor` | false | Compute the C-Factor now and print it, with its last week's trend, below the internals. Nothing is recorded: `roko status` only reads. |

`--json` prints the same report: `project`, `plans`, `today_usd`, `month_usd`, `unpriced_calls`, `next` (the Next
command), and `runs`, every run on record, newest first, each with `plan_id`, `name`, `state` (`running`, `passed`,
`not_checked`, `failed`, `stopped` or `interrupted`), `at_ms`, `tasks` (`{"passed": .., "total": ..}`), `spent_usd`,
`priced_as` (when its spend holds estimates), `dir` and `merge_command`. `roko plan status --json` and `roko diagnose
--json` give a run's state, tasks and spend in the same words and under the same keys.

```bash
roko status
roko status --details
roko status --json
roko status --cfactor
roko status --quick
```

---

### `roko show`

Inspect workspace state from `.roko/`. Accepts an optional subject to drill into a specific area.

```
roko show [<subject>] [--dashboard] [--follow] [--serve-url <url>] [--workdir <path>]
```

| Arg/Flag | Default | Description |
|---|---|---|
| `<subject>` | -- | One of: `costs`, `agents`, `knowledge`, `plans`, `learning`, `history`, or a work item/plan ID. |
| `--dashboard` | false | Open the interactive TUI dashboard. |
| `--follow`, `-f` | false | Stream the live events of this workspace's `roko serve` until Ctrl+C: a line each on stderr, or with `--json` one JSON object per line on stdout. |
| `--serve-url <url>` | this workspace's serve, else `http://localhost:6677` | The serve `--follow` streams from (needs `--follow`). Only this workspace's own serve is sent its launch token; another gets only the API key roko resolves (`ROKO_API_KEY`, `[serve.auth]`, `roko login`). |
| `--workdir <path>` | cwd | Working directory. |

`--dashboard` and `--follow` show no subject, so they refuse one and `--since`. When `--follow` cannot reach
the serve, or the serve refuses every credential, it says why and exits 2.

```bash
roko show                     # Overview
roko show costs               # Cost breakdown by model, task, and day
roko show agents              # Agent status
roko show knowledge           # Durable knowledge entries
roko show plans               # Plans in progress
roko show learning            # Routing, experiments, gates, and C-Factor
roko show history             # Recent agent turns, with their model and cost
roko show my-plan-id          # Detail for a specific work item
```

---

### `roko doctor`

Diagnose self-hosted workspace bootstrap state. Checks for `.roko/`, `roko.toml`, agent
command availability, secrets, and optionally the HTTP control plane.

```
roko doctor [disk|network|clean] [--workdir <path>] [--serve-url <url>]
```

| Arg/Flag | Default | Description |
|---|---|---|
| `disk` | -- | Report free space, stale targets, worktrees, and retained log sizes. |
| `network` | -- | Report network connectivity and external service reachability. |
| `clean` | -- | Remove orphaned temp files, `.corrupted` files, and stale lock files. |
| `--workdir <path>` | cwd | Directory containing `roko.toml` and `.roko/`. |
| `--serve-url <url>` | -- | roko-serve base URL or health endpoint to probe. |

---

### `roko diagnose`

Diagnose why a plan failed. It prints, in the same style as the run view:
- a header: the plan, how its last run ended and when, the tasks that passed, and what it spent;
- the plan's tasks as the run's own table shows them;
- under each task that did not pass:
  - the check it failed and the command it runs;
  - one line per try, with its time, spend, model and the check's error;
  - what the check printed on the last failed try, shown once;
- one **Next** line with the command that runs the plan again, a line on what that keeps and runs, and what to
  change first.

A task's tries are its own agent runs. The helper calls a try makes after a failed check count in the spend, not as
tries. Like `roko plan status`, it lists only the plan's tasks, and it only reads. The global `--json` flag prints the
full report as structured JSON instead.

```text
◆ roko  diagnose broken
  plans/broken · failed just now · 0/1 task · $0.30

  ✗ task 1  Parse the settings file   2 tries      11s  $0.30
            check imports failed: SyntaxError: invalid syntax
            check imports runs: python3 -c 'import settings'
            try 1     5.3s   $0.13  glm-4.7  SyntaxError: unexpected EOF while parsing
            try 2     5.9s   $0.17  glm-4.7  SyntaxError: invalid syntax

            What check imports printed on try 2:
            │ Traceback (most recent call last):
            │   File "<string>", line 1, in <module>
            │   File ".roko/worktrees/attempt-0b7625170474ceaad4fe/settings.py", line 2
            │     pass
            │     ^
            │ SyntaxError: invalid syntax

  Next  roko run plans/broken
  It runs task 1 again.
  If task 1's check would fail the same way again, change the task or its check in plans/broken/tasks.toml first.
```

```
roko diagnose <plan-id> [--verbose] [--workdir <path>] [--json]
```

The report is built from the plan's Graph checkpoint under `.roko/state/graph/<plan-id>/`
(status, completed tasks, spend), the plan's `tasks.toml`, the run's verdicts in `.roko/runs/<run>/attempts.jsonl`
(one per try), and the run's rows in `.roko/learn/costs.jsonl` (provider calls),
`.roko/learn/gate-failures.jsonl` (failed verify steps) and `.roko/episodes.jsonl` (failure reasons). Its JSON gives
the run as `run`, with its `state`, `tasks` and `spent_usd` in the words and under the keys `roko status --json`
uses, lists every task as `completed`, `failed`,
`incomplete` or `never_ran` (with the failed dependencies that blocked it), and previews what
`roko plan run <plan dir>` would resume. A plan without a Graph checkpoint has no run to report.

| Arg/Flag | Description |
|---|---|
| `<plan-id>` | Plan ID to diagnose. |
| `--verbose` | Also show the tries of the tasks that passed; the JSON lists their attempts, verify failures and episodes. |
| `--json` | Print the report as structured JSON. |

---

### `roko resume`

Resume plan runs from their Graph checkpoints in `.roko/state/graph/`.

```
roko resume [<run-id>] [--max-tasks <n>] [--workdir <path>]
```

| Arg/Flag | Description |
|---|---|
| `<run-id>` | A Graph run's id: resume that run's plan from its checkpoint, set aside or not. Without it, every plan with a checkpoint resumes, as `roko plan run plans/ --resume-plan` does. |
| `--max-tasks <n>` | Tasks run at once per plan (`0` keeps the config's). |

```bash
roko resume                                 # Resume every plan's checkpoint
roko resume graph-run-20261003T101500       # Resume one run's plan
```

---

### `roko think`

Research a question without executing agents or changing source files. Uses the knowledge
store and research capabilities to answer questions about the codebase.

```
roko think <question...> [--workdir <path>]
```

```bash
roko think "how does auth work in this codebase?"
roko think "what do we know about rate limiting?"
```

---

### `roko note`

Capture a quick note (no LLM, instant). Saved to `.roko/notes/`.

```
roko note <text...> [--tag <tag>...] [--workdir <path>]
```

| Flag | Description |
|---|---|
| `--tag`, `-t` | Tag(s) to attach to the note (repeatable). |

```bash
roko note "my thought here"
roko note --tag feature "add cursor support"
roko note --tag bug --tag urgent "login is broken"
```

---

### `roko github status`

Inspect GitHub config, authentication, the CI state of roko's pull requests, and failure issues. roko's pull
requests are those whose head is a plan branch (`roko/plan/<plan>`) or a run's batch branch (`roko/work/<slug>`, or
`roko/batch/<run-id>` for a run before gap-b67fdd).

```
roko [--json] github status [--workdir <path>]
```

`--json` is a global flag, so it may come before or after `github status`. The command exits
successfully with a local diagnostic when `GITHUB_TOKEN` is missing. What the integration does and how to set it
up: [depth/19-tools/github-integration.md](depth/19-tools/github-integration.md).

---

### `roko history`

List or show past chat session summaries.

```
roko history [<id>] [--workdir <path>]
```

```bash
roko history                                        # List the 20 most recent sessions
roko history 2026-04-29T14-23-05-my-agent           # Show one session in detail
```

---

### `roko cache`

Inspect and safely prune workspace-local build/evidence caches, and apply `.roko/`'s retention
table (`roko_fs::retention`), the one `roko serve` applies on its own: JSONL logs rotate at their
size and their archives expire by the window their readers read (the cost log's keep the 31 days
`roko status` sums), finished runs' event histories expire after `[retention] run_history_days`
(default 30) except the newest `run_history_keep` (default 128), and files no code writes or reads
any more go once `roko doctor` has listed them for a release. A run in progress, a plan's last run
and a run a set-aside checkpoint names keep their histories; the runs' own records in
`.roko/runs/` stay.

```
roko cache status [--workdir <path>]
roko cache prune [--apply] [--workdir <path>]
                 [--target-budget-gb <n>] [--evidence-budget-mb <n>]
                 [--min-age-hours <n>] [--max-evidence-age-days <n>]
                 [--keep-runs <n>]
```

| Subcommand | Description |
|---|---|
| `status` | Report cache pressure, protected/eligible entries and what retention has due, without deleting. |
| `prune` | Plan a safe prune, retention included. Without `--apply`, the command is read-only; with it, retention waits while a roko serve or a plan run holds the workspace. |

| Prune flag | Default | Description |
|---|---|---|
| `--apply` | false | Perform deletion. |
| `--target-budget-gb` | 96 | Combined target budget across linked worktrees. |
| `--evidence-budget-mb` | 2048 | Terminal run-evidence budget. |
| `--min-age-hours` | 6 | Minimum age of incremental partitions selected under pressure. |
| `--max-evidence-age-days` | 14 | Maximum age of terminal evidence. |
| `--keep-runs` | 10 | Number of newest terminal evidence runs always retained. |

---

### `roko impact`

Analyze which crates are affected by the current changes. Uses git diff and cargo metadata
to determine impacted crates and their reverse dependents.

```
roko impact [--base <ref>] [--files <path>...] [--json] [--workdir <path>]
```

| Flag | Default | Description |
|---|---|---|
| `--base <ref>` | `HEAD` | Git ref to diff against. |
| `--files <path>...` | -- | Explicit file list instead of detecting from git diff. |
| `--json` | false | Machine-readable JSON output. |

```bash
roko impact                          # Affected crates from uncommitted changes
roko impact --base main              # Compare against main branch
roko impact --json                   # JSON for scripting
```

---

## Planning

A plan is the unit of work: a directory `plans/<slug>/` that holds `tasks.toml` (the tasks,
their dependencies and `verify` commands) and `plan.md` (prose context). Write one from a
prompt with `roko plan generate` (or `roko run --plan --dry-run`), or by hand with
`roko plan create`; check it with `roko plan validate`; run it with `roko run plans/<slug>`
or `roko plan run`.

```bash
roko plan generate "Add OAuth2 login"              # write plans/add-oauth2-login/ (tasks.toml + plan.md)
roko research enhance-plan add-oauth2-login        # optional: research-backed improvements to the plan
roko plan validate plans/add-oauth2-login          # lint without executing
roko run plans/add-oauth2-login                    # run it: parallel, isolated, checked, merged
roko plan run plans/add-oauth2-login --resume-plan # resume an interrupted run
```

### `roko plan` (alias: `roko p`)

#### `roko plan list`

List all plans discovered in the workspace. Supports `--json`.

```
roko plan list [--workdir <path>] [--waves]
```

| Flag | Description |
|---|---|
| `--waves` | Group plans by execution wave (cross-plan dependency analysis). |

#### `roko plan show`

Show details of a specific plan.

```
roko plan show <plan-id> [--workdir <path>]
```

#### `roko plan create`

Create a new plan skeleton.

```
roko plan create <plan-id> --title <title> [--description <text>] [--workdir <path>]
```

#### `roko plan validate`

Lint every `tasks.toml` under a plans directory without executing. Run this before
`roko plan run` to catch schema errors and missing dependency references.

It prints:
- a header naming the plan and what it holds;
- each problem once, under its task, with `✗` for an error or `!` for a warning and the rule id last;
- a result line: `✓ Ready to run`, or what stops the plan: its errors, a warning that `plan run` refuses the plan on
  (`✗ 1 warning stops a run`, for a missing read prerequisite, though `plan validate` still exits 0 on it), or, with
  `--strict`, any warning;
- the workspace checks every task also runs;
- **Next**: `roko run <plan>` for a plan that is ready, or the command that checks it again once it is fixed.

On a terminal, a long message wraps under itself. In a pipe, each problem stays on one line. `plan run` refuses a plan
with an error that blocks a run the same way, before any agent starts (see the rules below).

```text
◆ roko  validate draft
  plans/draft/tasks.toml · 2 tasks · 1 check

  T2  Mention farewell in the README
    ✗ task 'T2' has no verify steps: it can only end unverified, and then its plan does not succeed; give it a verify step, or set [meta] allow_unverified = true  PLAN_037

  ✗ 1 error  fix it in plans/draft/tasks.toml, then check again
  Every task also runs the workspace check: compile (python3 -m compileall -q .)

  Next  roko plan validate plans/draft
```

```
roko plan validate [<dir>] [--strict] [--json] [--dag]
```

| Arg/Flag | Default | Description |
|---|---|---|
| `<dir>` | `plans/` | Plans root directory. |
| `--strict` | false | Fail on warnings, not only errors. |
| `--json` | false | Output machine-readable JSON. |
| `--dag` | false | Show DAG analysis: plan/task/edge counts, wave breakdown, critical path, dangling references. |

Every problem names its rule. The rules live in one table, `crates/roko-cli/src/plan_rules.rs`, which the lint,
plan generation, the editor's save and the runner's plan loader all report through.

Every layer that refuses a plan checks it the way `plan validate` does and refuses it on the same findings: an error of
a rule that blocks a run. That is `roko plan run` before any agent starts, serve's run, the runner's plan loader, and
the editor's save (`POST /api/plans/{id}/validate`, `PUT /api/plans/{id}/source`, a new plan, `roko plan revise`).
Every other finding, a warning or an error of a rule that does not block (`PLAN_CONCURRENT_OVERLAP`: such tasks run one
after the other), is shown and refuses nothing: the save writes the plan and returns it as a warning, and the portal's
Run button stays on. A read prerequisite that is missing is refused as `PLAN_CONTEXT_MISSING`, which the lint shows as
its `PLAN_030` or `PLAN_031` warning; a refusal lists it once, as `PLAN_CONTEXT_MISSING`. A file that a plan the task
depends on (`depends_on_plan`) writes is not missing when the two plans are checked, loaded or run as one set
(`plan validate plans`, `plan run plans`), since the set runs that plan first, and the editor's save checks a plan of
the workspace's plans directory as one of that set. Checked on its own (`plan run plans/<plan>`), the task's plan has
nothing that writes it. `plan validate` itself exits 1 on any error, and with `--strict` on any warning, whatever the
rule. A test keeps this table equal to the code's:

<!-- plan-rules: generated from crates/roko-cli/src/plan_rules.rs -->
| Rule | Severity | Blocks a run | Layer | What it finds |
|---|---|---|---|---|
| `PLAN_001` | error | yes | lint | tasks.toml is not valid TOML |
| `PLAN_002` | error | yes | lint | the plan has no [[task]] |
| `PLAN_003` | error | yes | lint | a task is missing a required field: id, title or role |
| `PLAN_004` | error | yes | lint | two tasks share an id |
| `PLAN_005` | error | yes | lint | a task depends on a task the plan does not have |
| `PLAN_006` | error | yes | lint | tasks depend on each other in a cycle |
| `PLAN_007` | error | yes | lint | a task's gate_rung is not an integer in 0..=6 |
| `PLAN_008` | warning | no | lint | a task's role has no prompt template |
| `PLAN_009` | warning | no | lint | a task names a model roko.toml does not configure |
| `PLAN_010` | warning | no | lint | a task is reachable from no root task |
| `PLAN_011` | warning | no | lint | a task sets gate_rung = 0 but has no verify steps |
| `PLAN_012` | error | yes | lint | a task's acceptance_contract does not parse (an error), or it names a model by an alias (a warning) |
| `PLAN_020` | error | yes | lint | an architecture queue task declares no depends_on array |
| `PLAN_021` | error | yes | lint | an architecture queue task declares no context.read_files |
| `PLAN_022` | error | yes | lint | an architecture queue task declares no files |
| `PLAN_023` | error | yes | lint | an architecture queue task declares no verify steps |
| `PLAN_024` | error | yes | lint | an architecture queue task declares no checked acceptance |
| `PLAN_025` | error | yes | lint | an architecture queue task declares no required parity ledger rows |
| `PLAN_026` | error | yes | lint | an architecture queue task's deferral metadata is incomplete |
| `PLAN_030` | warning | no | lint | a task reads a file in a crate or package the workspace does not have |
| `PLAN_031` | warning | no | lint | a task reads a file that does not exist and that no task it waits for creates |
| `PLAN_032` | error | yes | lint | a task proposes creating a crate the workspace already has |
| `PLAN_033` | error | yes | lint | a task claims a greenfield start in a workspace that has crates |
| `PLAN_034` | error | yes | parser | the plan does not parse as plan run reads it |
| `PLAN_035` | error | yes | parser | a task fails the task schema (a field its role requires is missing) |
| `PLAN_036` | error | yes | parser | a task's role cannot write the files it declares |
| `PLAN_037` | error | yes | lint | a task has no verify steps, so it can only end unverified (a warning under [meta] allow_unverified) |
| `PLAN_038` | error | yes | lint | a [task.accept] entry is malformed or its test is missing from the plan (an error), or a verify step copies a test out of accept/ by hand (a warning) |
| `PLAN_039` | warning | no | lint | a task sets hints plan run parses but does not act on |
| `PLAN_040` | error | yes | lint | a task's rung hint is not a rung of its routing ladder |
| `PLAN_041` | warning | no | lint | a task on the routing ladder pins a model |
| `PLAN_042` | warning | no | lint | a verify step passes only while some text is absent (a negated grep) |
| `PLAN_043` | warning | no | lint | a table sets a key plan run ignores |
| `PLAN_044` | error | yes | lint | a verify step covers a criterion its task does not define (an error), or a criterion no step covers (a warning) |
| `PLAN_045` | error | yes | lint | a task has open questions |
| `PLAN_046` | warning | no | lint | a task's only acceptance is an acceptance_contract, which nothing enforces |
| `PLAN_047` | warning | no | lint | a task sets speed_priority = "latency", which routes nothing |
| `PLAN_048` | error | yes | lint | a scratch_dir task names no data in files |
| `PLAN_049` | error | yes | lint | a scratch_dir task names files git tracks |
| `PLAN_050` | warning | no | lint | a check hides its test runner's output |
| `PLAN_051` | warning | no | lint | no verify step has a phase gate learning observes |
| `PLAN_052` | warning | no | generation | a task creates a file its tools cannot write |
| `PLAN_053` | warning | no | generation | a task uses a module another task writes without depending on it |
| `PLAN_054` | error | yes | generation | a check reads only files no task writes, and fails: it can never pass |
| `PLAN_055` | warning | no | generation | a check reads only files no task writes, and passes: it checks nothing its task does |
| `PLAN_056` | warning | no | generation | a check reads roko's own state |
| `PLAN_057` | warning | no | generation | an implementer's checks run code, but its tools leave out a shell |
| `PLAN_058` | error | yes | generation | a check needs a file a later task writes, so it cannot pass when its task ends (a warning when the writer may run alongside, or the need is guessed) |
| `PLAN_059` | warning | no | generation | a check cannot pass as written, on any machine |
| `PLAN_060` | warning | no | generation | a check cannot run on this machine (`plan validate --dynamic`) |
| `PLAN_061` | warning | no | generation | a task does not read a document its plan is written from |
| `PLAN_062` | warning | no | generation | a file the plan's sources tell a task to delete or change is in no task's files |
| `PLAN_063` | warning | no | generation | the plan's sources delete files only in words |
| `PLAN_064` | warning | no | generation | the plan's sources give a task a tier its stated size is over |
| `PLAN_TIER_SIZE` | warning | no | policy | a task is over its tier's size limits |
| `PLAN_CONCURRENT_OVERLAP` | error | no | policy | two tasks that can run at the same time write overlapping files (a run still runs them, one after the other) |
| `PLAN_BUDGET_TASKS` | error | yes | policy | the plan has more tasks than its lane allows |
| `PLAN_BUDGET_TOTAL` | error | yes | policy | meta.total is not the plan's task count |
| `PLAN_BUDGET_PARALLEL` | error | yes | policy | meta.max_parallel is 0, or more than the plan's tasks |
| `PLAN_BUDGET_FILES` | error | yes | policy | a task declares more files than its lane allows |
| `PLAN_BUDGET_READ_FILES` | error | yes | policy | a task reads more files than its lane allows |
| `PLAN_BUDGET_VERIFY` | error | yes | policy | a task has more verify steps than its lane allows |
| `PLAN_VERIFY_OWNER` | error | yes | policy | a task has fewer verify steps than its lane requires |
| `PLAN_BUDGET_SYMBOLS` | error | yes | policy | a task declares more context.symbols than its lane allows |
| `PLAN_BUDGET_ANTI_PATTERNS` | error | yes | policy | a task declares more context.anti_patterns than its lane allows |
| `PLAN_BUDGET_PRIOR_FAILURES` | error | yes | policy | a task declares more context.prior_failures than its lane allows |
| `PLAN_BUDGET_CONTEXT` | error | yes | policy | a task's declared context is more bytes than its lane allows |
| `PLAN_OUTPUT_PATH` | error | yes | policy | a task's files entry is not a safe path in the repository |
| `PLAN_VERIFY_DUPLICATE` | error | yes | policy | tasks repeat the same verify command (FAST lane) |
| `PLAN_FRAGMENTED_OWNERSHIP` | error | yes | policy | a file is split across more serial tasks than the lane allows (FAST lane) |
| `PLAN_CONTEXT_ROOT` | error | yes | policy | the workspace root does not resolve |
| `PLAN_CONTEXT_PATH` | error | yes | policy | a read_files entry is not a safe path in the repository |
| `PLAN_CONTEXT_MISSING` | error | yes | policy | a read_files entry does not exist and no dependency creates it (the lint reports it as PLAN_030 or PLAN_031) |
| `PLAN_CONTEXT_READ` | error | yes | policy | a read_files entry cannot be read as UTF-8 text |
| `PLAN_CONTEXT_FILE_TYPE` | error | yes | policy | a read_files entry is not a regular file inside the workspace |
| `PLAN_CONTEXT_RANGE` | error | yes | policy | a read_files line range is malformed or outside its file |
| `PLAN_CONTEXT_RANGE_BUDGET` | error | yes | policy | a read_files line range spans more lines than the lane allows |
| `PLAN_CONTEXT_SYMBOL` | error | yes | policy | an explicit symbol anchor is in none of the task's read_files |
| `PLAN_ARTIFACT_MISSING` | error | yes | policy | the plan directory has no tasks.toml |
| `ACCEPT_001` | error | yes | contract | an acceptance_contract's version is not 1 |
| `ACCEPT_002` | error | yes | contract | an acceptance_contract gate is missing its id |
| `ACCEPT_003` | error | yes | contract | an acceptance_contract gate is missing its command |
| `ACCEPT_004` | error | yes | contract | an acceptance_contract no-stub requirement names no production path |
| `ACCEPT_005` | error | yes | contract | an acceptance_contract structured-output requirement has no schema |
| `ACCEPT_006` | error | yes | contract | an acceptance_contract review requirement has no reviewer_role_id |
| `ACCEPT_007` | error | yes | contract | an acceptance_contract review min_confidence is outside 0.0..=1.0 |
| `ACCEPT_008` | error | yes | contract | an acceptance_contract recovery requirement requires no evidence |
| `ACCEPT_009` | error | yes | contract | an acceptance_contract parity ledger requirement declares no row |
| `ACCEPT_010` | error | yes | contract | an acceptance_contract parity ledger row has no requirement_id |
| `ACCEPT_011` | error | yes | contract | an acceptance_contract parity ledger row has no implementation evidence |
| `ACCEPT_012` | error | yes | contract | an acceptance_contract parity ledger row has no source_ref |
<!-- /plan-rules -->

#### `roko plan run`

The primary execution command. The Graph engine executes tasks through the complete
agent/gate/replan/worktree/merge/persistence lifecycle. `roko run <plans-dir>` is the same
run with the common options; `roko plan run` takes the full set below.

```
roko plan run <plans-dir> [--workdir <path>]
              [--resume-plan [<path>]] [--tui]
              [--max-retries <n>] [--max-tasks <n>] [--dry-run]
              [--fresh] [--force-resume] [--force]
              [--budget-override <usd>] [--no-budget] [--frozen-learning]
              [--no-holdout] [--no-audit] [--dangerously-skip-permissions]
              [--log-file <path>] [--worktree-per-task | --no-worktree-per-task]
              [--rich-topology] [--promote <branch>]
              [--max-parallel-plans <n>] [--fail-fast]
```

| Arg/Flag | Default | Description |
|---|---|---|
| `<plans-dir>` | required | Path to the plans directory. |
| `--workdir <path>` | cwd | Working directory (repo root). |
| `--resume-plan [<path>]` | -- | Resume from checkpoint. Default resume path: `.roko/state/graph/`. Alias: `--resume-state`. |
| `--tui` | false | Open the full-screen dashboard (the TUI) on a terminal instead of the live view. A plan with `[meta] approval = "per_task"` opens it by itself, since its approvals are answered there. |
| `--max-retries <n>` | config | Maximum retry attempts per task. |
| `--max-tasks <n>` | config | Maximum concurrent tasks per plan; `0` keeps configured behavior. |
| `--dry-run` | false | Parse and display the plan without executing. |
| `--fresh` | false | Archive the plans' Graph checkpoints and run every task from the start. |
| `--force-resume` | false | Archive mismatched fingerprint and start a new run. |
| `--force` | false | Skip disk-space pre-check. |
| `--budget-override <usd>` | config | Override the per-plan cost ceiling (`[budget] max_plan_usd`) for this run. `0` removes the plan ceiling; the per-task and daily ceilings still apply. |
| `--no-budget` | false | Disable budget enforcement for this run: no plan, per-task or daily ceiling stops a dispatch, and spend is still recorded. Not with `--budget-override`. |
| `--frozen-learning` | false | Hold learned state fixed for this run, as `[learning] frozen = true` does for every run: the run reads learned state and writes none, while telemetry stays on (decision 2218). Its manifest records `ablation_flags = ["learning_frozen"]`. Refused when a server owns the workspace. |
| `--no-holdout` | false | Maximize mode for this run alone (decision 4115), as `[experiments] maximize = true` is for every run: every holdout rate and the routing exploration rate are 0, so no learning loop is withheld, no route explores, and the spec gate holds out none of its decisions (`[spec_quality] holdout_frac` counts as 0). Every decision is still logged. Refused when a server owns the workspace. |
| `--no-audit` | false | Run no audits for this run alone (decision 7103), as `[audit] enabled = false` does for every run: no green attempt is drawn for a deep audit (see [`roko audit`](#roko-audit)), so audits spend nothing. Refused when a server owns the workspace. |
| `--dangerously-skip-permissions` | false | Skip agent permission prompts. UNSAFE. |
| `--log-file <path>` | -- | Write structured JSONL event log to this file. |
| `--worktree-per-task` | config (`true`) | Run each task in an isolated git worktree, the default from `[runner] worktree_per_task`. Finished plans are delivered into the run's batch branch, named from its plans: `roko/work/<slug>`, with `-2` and on while that name is taken (a one-task run's slug is its request's). Your checkout is never changed, and the run ends with the command that takes the work (`git merge --ff-only roko/work/greeting`). Without this flag, a workdir that is not the top level of a git checkout with a commit runs its tasks in the shared working tree. |
| `--no-worktree-per-task` | false | Run every task in the shared working tree, whatever `[runner] worktree_per_task` says: tasks edit your checkout directly. |
| `--rich-topology` | false | Use the 5-node-per-task production topology. Each task's gate runs in the worktree its attempt ran in, so this needs per-task worktrees (the default). |
| `--promote <branch>` | -- | Once every plan is delivered, promote the batch into BRANCH and tag it `roko/run/<run-id>`. A BRANCH checked out anywhere is not moved: the promotion is parked at `refs/roko/delivered/run-<run-id>`. Needs per-task worktrees. |
| `--max-parallel-plans <n>` | `[conductor] max_parallel_plans` (1) | Run up to N plans of a plan set at the same time, N from 1 to 64. Plans start in execution order once their `depends_on_plan` prerequisites have succeeded, and plans that write or build overlapping parts of the working tree never run at the same time. Each plan keeps its own plan ceiling. With per-task worktrees, each plan that finishes is delivered into the run's batch branch in turn. |
| `--fail-fast` | false | Start no further plans after the first plan fails. Plans already running finish; the rest are reported as blocked. A plan that ends unverified (no task failed, but some ran no verify step) does not count as failed here. Without the flag, every plan whose prerequisites succeeded runs. Within one plan, `[meta] failure_policy` (else `[conductor] plan_failure_policy`) decides whether a failed task stops the plan's other tasks. |

```bash
roko plan run plans/                            # Run all plans
roko plan run plans/my-plan                     # Run one plan
roko plan run plans/ --tui                      # The full-screen dashboard instead of the live view
roko plan run plans/ --max-parallel-plans 3     # Up to 3 independent plans at once
roko plan run plans/ --dry-run                  # Preview without executing
roko plan run plans/ --fresh                    # Archive old state, start clean
roko plan run plans/ --resume-plan              # Resume from last checkpoint
roko plan run plans/ --max-retries 3            # Override retry limit
roko plan run plans/ --budget-override 50.0     # $50 cost ceiling
```

##### What a run shows

`roko run` and `roko plan run` show a run the same way, in roko's design system:

- **A header:** `◆ roko  run <plan>` (a one-task run is named by its request), then a faint line: tasks, how many
  run at once, the model they start on, the cap.
- **Live, on a terminal:** one line per task, redrawn in place: its state (○ waiting, a spinner running, ✓ passed,
  ✗ failed), `task N`, its title, and what it is doing now (`writing cli.py`, `try 2 · checking usage`), or, once
  done, its tries, time and spend. A try that failed shows under its task. A footer holds the figures that change
  on black glass: tasks done, elapsed time, spend of the cap.
- **In a pipe, in CI (`CI` set) or with `TERM=dumb`:** one line per event, appended, with the same words.
- **The end:** the tasks as they finished, the plan check, then the summary on stdout: `✓ Done  3/3 tasks · 7 checks
  passed · 17s · $0.44 of $3.00`, or `✗ Failed  task 1's check imports still failed after 2 tries`; where the work
  is (`The work is on its own branch: +9 −1 in 3 files.`); and **Next**, one command to paste (`git merge --ff-only
  roko/work/<slug>`, `roko diagnose <plan>`, or `roko run <plan-dir> --resume-plan` after a stop).

The view writes to stderr and the summary to stdout; `--json` prints only the JSON report on stdout. Colour follows
`--color` and [its rules](#global-flags).

`plan run` takes only the flags above: each task's role and effort come from the plan and `[agent]`, `roko
screenshot` captures the dashboard, and a run resumes with `--resume-plan` or `roko resume`.

#### `roko plan generate`

Write a plan from a prompt, a spec file or your notes. An agent writes
`plans/<slug>/` (`tasks.toml` and `plan.md`) and nothing runs. Review or edit the plan,
then run it with `roko run plans/<slug>`.

```
roko plan generate [<source...>] [--from-file <path>] [--context <path>...]
                   [--from-notes] [--tag <tag>]
                   [--max-usd <usd>]
```

| Arg/Flag | Description |
|---|---|
| `<source...>` | The request as free text (quote it). To write the plan from a file (a written spec, requirements, notes), pass the file with `--from-file`. |
| `--from-file <path>` | Read the request from this file instead of `<source...>`, which is not given with it (roko refuses the two together rather than drop the words). The plan's slug is the file's stem. |
| `--context <path>` | Additional context files/dirs/globs (repeatable). |
| `--from-notes` | Read notes from `.roko/notes/` and generate one plan per cluster. |
| `--tag <tag>` | Filter notes by tag when using `--from-notes`. |
| `--max-usd <usd>` | What one plan's planner calls may cost together, in USD. Once they have cost this much, generation makes no further planner call: a retry it needs stops it with an error that names the cap, and an improvement it would ask for is skipped. Default `[authoring] max_generation_usd` (2.0); `0` sets no cap. With `--from-notes`, each plan has its own cap. |

```bash
roko plan generate "Add OAuth2 login"
roko plan generate --from-file docs/specs/oauth2.md
```

#### `roko plan regenerate`

Regenerate an existing plan's `tasks.toml` from the source document in its plan directory
(its `plan.md`).

```
roko plan regenerate <plan-dir> [--dry-run]
```

#### `roko plan import`

Import mori plans as roko plans. Each `.mori/plans/<plan>/` directory becomes `plans/<plan>/`; the command validates
the plans it writes, as `roko plan validate` does, and exits 1 when one has an error. No model runs, and the mori files
are only read. Like `roko plan generate`, it takes no workspace lock, so it runs beside `roko serve`: each new plan is
written beside its place and moved in whole, so serve lists all of it or none of it.

```
roko plan import --mori <dir>... [--out <dir>] [--set <name>] [--force]
                 [--no-reviewer] [--no-scribe] [--strict] [--json] [--workdir <path>]
```

| Arg/Flag | Default | Description |
|---|---|---|
| `--mori <dir>...` | required | A mori plan directory, or a directory of them (`.mori/plans`) to import every plan it holds. |
| `--out <dir>` | `plans/` | Plans directory to write into, inside the workspace. |
| `--set <name>` | -- | Write the plans into `<out>/<name>/`, a plan set that runs as one (`roko run plans/<name>`). |
| `--force` | false | Replace plan directories that hold a `tasks.toml` already. This takes the workspace lock, so it refuses while `roko serve` or a run holds the workspace. |
| `--no-reviewer` / `--no-scribe` | false | Leave out the reviewer task (`review-tasks.toml`) or the docs tasks (`scribe-tasks.toml`). |
| `--strict` | false | Fail on validation warnings, not only errors. |
| `--json` | false | Print each import's report and the validation as JSON. |

What maps to what:

| mori | roko |
|---|---|
| `[[task]]` | A task: `category = "docs"` is a scribe, anything else an implementer; `complexity_band` fast, standard and complex give the tiers mechanical, focused and integrative. A task that names no file may change its crate's directory; with no crate either, it is a quick-reviewer that runs the checks of the tasks it waits for. |
| Blocking `verify-tasks.toml` entries | `[[task.verify]]` on each task whose acceptance names their tests or invariant, behind a `grep` for each named test; the rest join `[[meta.verify]]` |
| Acceptance "Checkpoint: \`cmd\`" and "\`cmd\` exits 0", a task's `command` and `test_fns` | `[[task.verify]]` (mori's own `plans/context/` scripts are skipped) |
| Acceptance "File exists: path" | One `test -f` step per task, with `expect = "pass_on_base"` when the files are in the workspace already |
| Acceptance lines a step checks (a checkpoint, a line naming a verify-tasks entry's invariant or tests, a "File exists" line) | Stay in `acceptance`; each step's `covers` names the lines it checks |
| Acceptance lines no step checks | Move, verbatim, to the end of the task's description, under "Also required, not checked automatically:" (and "(the review task judges these)" when the plan has a reviewer); the report counts them per task ("T1: 3 checked, 2 also required"). Lines past the description's room for its tier go to `mori-also-required-<task>.txt` beside the plan, which the task reads |
| A task with no check | `cargo check -p <crate>`, or a check that its files exist |
| `verify.sh` `run_check` steps, the rubric's commands | `[[meta.verify]]`; `-p apps/x` becomes `-p x` |
| Non-blocking `verify-tasks.toml` entries | Listed in the reviewer task's description, as advice |
| `review-tasks.toml` | One quick-reviewer task after the others, which runs the plan's checks |
| `scribe-tasks.toml` | Scribe tasks writing `docs/<plan>/`, checked by file, heading and diagram count |
| `depends_on = ["08e:T9"]` | `depends_on_plan` on the plan beside it named `08e` or `08e-…` |
| `exclusive_files` (a run-time lock) | Dependencies between tasks that write the same path |
| A task over its tier's size limits | The smallest tier it fits, up to integrative; more than 10 files are narrowed to their directories (the list goes beside the plan as `mori-files-<task>.txt`), then split into parts; past 6 checks, the `cargo test` checks of one package are joined into one run (`cargo test -p x -- a b`), and the rest join `[[meta.verify]]` |
| `plan.md`, `rubric.md`, `decomposition.md`, `prd-extract.md`, `testing-backlog.md` | Copied beside `tasks.toml` (`plan.md` without its "Mori Reuse Appendix"); `roko plan prepare`'s `brief.md` is written, listing the rubric and the decomposition |
| `[meta]` run state, mori's `status = "done"`, hints roko does not act on | Dropped and reported; every task starts ready, and one whose checks already pass settles as already satisfied |

```bash
roko plan import --mori ../bardo/.mori/plans/08f-sonification-voices
roko plan import --mori ../bardo/.mori/plans --set bardo --json
```

#### `roko plan index`

Rebuild or verify the deterministic plans index.

```
roko plan index [--check] [--workdir <path>]
```

| Flag | Description |
|---|---|
| `--check` | Verify exact generated content without writing any files. |

#### `roko plan pause` / `resume` / `cancel`

Control the plan run in this workspace. Each command reaches the run over the socket `roko inject` uses and prints
the run's answer; it exits non-zero when no run is listening or the run refuses. Pause holds: no new plan, task or
retry starts until resume, the attempts already running finish, and the plan's deadline keeps running.

```
roko plan pause [--workdir <path>]
roko plan resume [--workdir <path>]
roko plan cancel [--plan-id <id>] [--workdir <path>]
```

#### `roko plan review`

Approve or reject a task that a running plan holds for review. A plan holds each verified task when its
`tasks.toml` sets `[meta] approval = "per_task"`, which needs per-task worktrees (the default) and the default topology. The
held task's diff is in `.roko/state/review-holds/<plan>/<task>.json` and on `GET /api/plans/:id/tasks/:task_id/diff`.
Approval merges the task into its plan branch. A rejection fails the attempt, and the note is the next attempt's
feedback. `POST /api/plans/:id/tasks/:task_id/review` records the same decision.

```
roko plan review <plan-id> <task-id> (--approve | --reject) [--note <text>] [--workdir <path>]
```

#### `roko plan retry`

Run a plan that failed or was cancelled in the running plan run again, from its checkpoint. Prints the run's answer;
exits non-zero when no run is listening or the run refuses.

```
roko plan retry [<task-id>] [--plan-id <id>] [--workdir <path>]
```

| Arg/Flag | Description |
|---|---|
| `<task-id>` | Accepted, but a Graph run reruns the whole plan from its checkpoint, so its passed tasks stay done. |
| `--plan-id <id>` | The plan to run again. |

#### `roko plan budget raise`

Raise the budget ceiling of a running plan for the rest of its run. The command reaches the run over the socket
`roko inject` uses and prints the run's answer; it exits non-zero when no run is listening or the run refuses. It
refuses an amount that is not above what the plan's checkpoint says it has spent, and the run refuses one that is not
above the plan's ceiling. The run keeps the new ceiling in the plan's checkpoint, so a resume keeps it; its event
log (`graph.plan_budget_raised`) and the run's `.roko/runs/<run>/manifest.json` (`budget_raises`) record who raised
it and to what, and the plan's budget alerts (`[budget] alert_at_percent`) are armed again against it.

```
roko plan budget raise <plan-id> --to <usd> [--workdir <path>]
```

#### `roko plan status`

Show a plan's last run in the run view's style, from the run's records, from any terminal while the run goes or
after it ended. Without a plan directory, it prints the latest run's progress from `.roko/state/status.json`: its
id, phase, plans done, agents running, time and last event; when the roko process that wrote the file is gone, the
phase reads `interrupted`, with that process and the phase it stopped in, and no agent runs. When no plan has run
in the workspace, it says so and how to start one, and exits 0 (`--json`: `{"run_id": null}`). With one, it shows:
- how its last run ended and when;
- the run's four readings, by the rule every surface shares (the round's design system, §4.8):
  - TASKS, `3/3 tasks`: the plan's tasks whose last verdict passed (a pass, a pass over failures the run's base
    already had, or work that was already there), of all its tasks. A task that finished with no check judging it
    reads not checked and does not count, nor does one that went through on a failing check or one the plan gained
    after the run. `roko status`, `roko diagnose`, `roko plan list`, the run view's footer, serve's plan rows and run
    summary (MCP's `run_status`) and the portal's run card count it so too;
  - TIME, from the run's start, when roko accepted it, in whole seconds rounded down; once the run ended, its own
    `run_completed.duration_ms`;
  - SPENT, what its calls have cost so far, including a try under way (its latest call), with the run's cap when
    its manifest records one;
  - CHECKS, every check the plan has, fixed from the start (each task's verify steps, the workspace's rungs on each
    task when the plan runs them, and the plan's own checks), and how many passed, once each, on each task's last
    try;
- each task as the run left it, read from the run rather than from `tasks.toml`: its tries, time and spend, and
  the check a failed task failed;
- the plan check;
- where the work went;
- **Next**: `roko diagnose <plan>` after a failure, `roko run <plan-dir> --resume-plan` after a stop, the merge
  command for delivered work, or `roko run <plan-dir>` for a plan that never ran.

`--json` prints the same values:
- `plan_id` and `dir`;
- `run`, its last run (null when it never ran), as `roko status --json` gives a run: `run_id`, `state`, `at_ms`,
  `tasks` (`{"passed": .., "total": ..}`) and `spent_usd`, with `time_ms` (TIME), `cap_usd`, `checks` (CHECKS,
  `{"passed": .., "total": ..}`) and `priced_as` when its spend holds estimates;
- `tasks`, each as the run left it: `id`, `title`, `state` (`waiting`, `running`, `passed`, `not_checked`,
  `failed`, `skipped` or `stopped`), `authored_status` (what `tasks.toml` says, which a run never changes),
  `tries`, `time_ms`, `spent_usd`, and the `failed_check` and `failure` of one that failed or did not run;
- `plan_check` (`command`, `state`, `reason`), `delivery` (`branch`, `merge_commit`, `partial`, `merge_command`,
  `checks`, `check_log`, `build_trees`) and `next`.

It lists the plan's tasks and nothing else. The records roko keeps of writing the plan (the planner call's spend and
episode) are not tasks. While the run goes, a task whose try has started reads running, with how long the try has
run (and which try it is, from the second on), and the plan check reads checking while it runs. It only reads: its
git calls take no optional locks, so it never writes the checkout's `.git/index`, and it is safe to run over and over
while a run goes.

```text
◆ roko  plan greeting
  plans/greeting · done just now
  3/3 tasks · 22s · $0.44 of $3.00 · 4/4 checks

  ✓ task 1  Write the greeting module         1 try       5.4s  $0.10
  ✓ task 2  Add the command-line entry point  1 try       4.7s  $0.10
  ✓ task 3  Document how to run it            2 tries      10s  $0.23
            try 1: check usage failed, so roko tried again
  ✓ plan check  python3 cli.py world | grep -qx 'hel…     0.3s

  The work is on its own branch, not merged yet.

  Next  git merge --ff-only roko/work/greeting
```

```
roko plan status [<plan-dir>] [--workdir <path>]
```

#### `roko plan queue`

Queue manifest operations.

```
roko plan queue show [--file <path>] [--workdir <path>]
roko plan queue validate [--file <path>] [--workdir <path>]
roko plan queue init [--output <path>] [--workdir <path>]
```

---

### `roko plan audit`

Reconcile plan TOML status against the Graph runs on record. Graph runs record a task's outcome in its plan's
checkpoint and leave `tasks.toml` as it was written, so the audit walks every `tasks.toml` in the plans directory,
plan sets included, compares it with the plan's checkpoint under `.roko/state/graph/`, and reports each mismatch
with a stable code. It changes no file, and exits 1 when any finding is an error.

| Code | Severity | Meaning |
|---|---|---|
| `AUDIT_RUN_SUCCEEDED_TOML_READY` | error | A Graph run succeeded, or passed the task's gate, but `tasks.toml` still says `ready`. |
| `AUDIT_PLAN_SKIPPED` | error | `tasks.toml` does not parse, or has no `plan` in `[meta]`. |
| `AUDIT_CHECKPOINT_UNREADABLE` | error | The plan's checkpoint exists but cannot be read. |
| `AUDIT_TASK_DONE_NOT_RECORDED` | warning | `tasks.toml` says `done`, but no Graph run records the task. |
| `AUDIT_RUN_FAILED_TOML_READY` | info | The last run failed the task and `tasks.toml` still says `ready`. |
| `AUDIT_ORPHAN_CHECKPOINT` | info | A checkpoint whose plan is not in the plans directory. |

```
roko plan audit [--workdir <path>] [--json]
```

`--json` emits the report as JSON: `plans_on_disk`, `plans_with_graph_runs` and the `findings`, each with its
`code`, `severity`, `plan_id`, `task_id`, `path`, `run_id` and `evidence`.

---

## Agents

### `roko agent create`

Create a new agent from a manifest. Generates `AgentExtendedManifest` TOML at
`.roko/agents/<name>/manifest.toml`.

```
roko agent create --name <name> [--domain <domain>] [--template <template>]
                  [--prompt <text>] [--skills <skills>] [--tier <tier>]
                  [--reputation <n>] [--max-concurrent-jobs <n>]
                  [--serve-url <url>] [--workdir <path>]
```

| Flag | Default | Description |
|---|---|---|
| `--name <name>` | required | Human-readable agent name. |
| `--domain <domain>` | `general` | Agent domain: `coding`, `research`, `chain`, `general`. |
| `--template <template>` | -- | Strategy template (e.g. `fast-coding`, `deep-research`). |
| `--prompt <text>` | -- | Natural-language description of what the agent should do. |
| `--skills <skills>` | -- | Comma-separated skill tags. |
| `--tier <tier>` | -- | Agent tier: `Unverified`, `Verified`, `Trusted`, `Expert`, `Pioneer`. |
| `--reputation <n>` | `0` | Reputation score (0-100). |
| `--max-concurrent-jobs <n>` | `0` | Maximum concurrent jobs. |
| `--serve-url <url>` | -- | Auto-register with roko-serve after creation. |

### `roko agent delete`

Delete an agent with an ordered 8-step shutdown: stop processing, flush pending, backup
knowledge, deregister from mesh, release resources, archive signals, clean state, emit
deletion marker.

```
roko agent delete --name <name> [--force] [--workdir <path>]
```

### `roko agent list`

List all agents with their status.

```
roko agent list [--workdir <path>]
```

### `roko agent start`

Start a previously created agent.

```
roko agent start --name <name> [--bind <addr>] [--workdir <path>]
```

### `roko agent stop`

Stop a running agent.

```
roko agent stop --name <name> [--force] [--workdir <path>]
```

| Flag | Description |
|---|---|
| `--force` | Force kill (SIGKILL instead of SIGTERM). |

### `roko agent status`

Show detailed status for one agent.

```
roko agent status --name <name> [--workdir <path>]
```

### `roko agent serve`

Start a per-agent HTTP sidecar with 14 routes. Key routes: `/message` (real LLM dispatch),
`/stream` (WebSocket), `/predictions`, `/research`, `/tasks`.

```
roko agent serve --agent-id <id> [--bind <addr>] [--relay-url <url>]
                 [--chain-rpc-url <url>] [--identity-registry <addr>]
                 [--passport-id <id>] [--wallet-key <key>]
                 [--serve-url <url>]
```

### `roko agent chat`

Interactive chat REPL with one agent: over HTTP through roko-serve, or in process with `--provider`.

```
roko agent chat [--agent <id>] [--serve-url <url>] [--provider <name>] [--model <key>] [--text]
```

| Flag | Default | Description |
|---|---|---|
| `--agent <id>` | `[agent] default_agent_id`, else the one registered agent that is running | Agent ID to chat with. When neither gives one (no agent running, or several), the command stops and asks for `--agent`. |
| `--serve-url <url>` | `http://localhost:6677` | roko-serve base URL. |
| `--provider <name>` | -- | Chat in process, on a model of this configured provider, instead of through roko-serve. |
| `--model <key>` | the global `--model`, else config | With `--provider`: the `[models.*]` key to chat with. |
| `--text` | false | Use the line REPL even on a terminal (the default when stdout is not one). |

---

## Research

### `roko research topic`

Deep-dive research on a topic. Produces `.roko/research/<slug>.md` with citations.

Provider priority: (1) Perplexity deep research, (2) Gemini grounded search, (3) Perplexity
standard search, (4) Claude CLI fallback.

```
roko research topic <topic...> [--deep] [--backend auto|gemini|perplexity|agent]
```

| Flag | Default | Description |
|---|---|---|
| `--deep` | false | Use Perplexity deep research (async, 1-10 min). |
| `--backend <backend>` | `auto` | Force a specific research backend. |

### `roko research enhance-plan`

Optimize an implementation plan with research-backed task decomposition techniques. Run it
on a plan written by `roko plan generate` before you run the plan.

```
roko research enhance-plan <plan>
```

### `roko research enhance-tasks`

Optimize tasks for efficiency, parallelism, and cheapest viable model.

```
roko research enhance-tasks <plan>
```

### `roko research analyze`

Analyze execution episodes for self-learning insights. Saves to `.roko/research/execution-analysis.md`.

```
roko research analyze
```

### `roko research list`

List all research artifacts in `.roko/research/`.

```
roko research list [--json] [--include-generated]
```

### `roko research search`

Direct web search using Perplexity's pure search API. Requires `PERPLEXITY_API_KEY`.

```
roko research search <query...> [--domains <domains>] [--recency hour|day|week|month|year]
                     [--output <path>] [--no-save]
```

| Flag | Default | Description |
|---|---|---|
| `--domains <domains>` | -- | Restrict to these domains (comma-separated). |
| `--recency <period>` | -- | Recency filter. |
| `--output <path>` | auto | Output file path. |
| `--no-save` | false | Do not save results to disk. |

---

## Knowledge

The knowledge store is a durable, confidence-weighted repository of what Roko has learned
across all its runs. Spans neuro (knowledge entries), dreams (offline consolidation),
custody (audit chain), and archival.

### `roko knowledge query`

Query the durable knowledge store. Returns up to N matches ranked by confidence. Each match shows its first
two lines; `--verbose` shows it in full. Supports `--json`.

```
roko knowledge query <topic...> [--workdir <path>] [--limit <n>] [--verbose]
```

| Flag | Default | Description |
|---|---|---|
| `--limit <n>` | 10 | Maximum number of results (1-1000). |
| `--verbose` | off | Print each match in full instead of its first two lines. |

### `roko knowledge stats`

Show aggregate statistics. Supports `--json`.

```
roko knowledge stats [--workdir <path>]
```

### `roko knowledge gc`

Run garbage collection on the knowledge store.

```
roko knowledge gc [--workdir <path>] [--threshold <f>] [--dry-run]
```

| Flag | Default | Description |
|---|---|---|
| `--threshold <f>` | 0.05 | Minimum confidence threshold for GC (0.0-1.0). |
| `--dry-run` | false | Report how many entries a gc at the threshold would remove, and remove none. |

### `roko knowledge export`

Export a canonical, integrity-protected knowledge bundle.

```
roko knowledge export <output> [--workdir <path>] [--force]
                      [--top-n <n>] [--min-confidence <f>] [--types <types>]
```

`--top-n`, `--min-confidence` and `--types` (comma-separated kinds, such as `insight,heuristic`) narrow what is
exported; entries that look like secrets are never exported.

### `roko knowledge import`

Import a canonical, integrity-protected knowledge bundle.

```
roko knowledge import <input> [--workdir <path>] [--decay-factor <f>]
                      [--legacy-raw] [--types <types>] [--min-confidence <f>]
```

| Flag | Default | Description |
|---|---|---|
| `--decay-factor <f>` | 0.8 | Confidence multiplier applied to imported entries. |
| `--legacy-raw` | false | Migrate a trusted legacy raw/version-1 JSONL backup. |
| `--types <types>` | all | Import only these kinds (comma-separated). |
| `--min-confidence <f>` | -- | Import only entries at least this confident in the bundle. |

### `roko knowledge backup`

Backup the knowledge store with optional genomic bottleneck.

```
roko knowledge backup <destination> [--workdir <path>] [--force] [--top-n <n>]
```

Files written: `knowledge.jsonl`, `knowledge-confirmations.jsonl`, `manifest.json`.

### `roko knowledge restore`

Restore from a backup. Applies confidence decay (configurable per-generation multiplier)
and sets restored entries to `Transient` tier.

```
roko knowledge restore <source> [--workdir <path>] [--force]
                       [--types <types>] [--min-confidence <f>]
                       [--generation <n>] [--decay-factor <f>] [--legacy-raw]
```

| Flag | Default | Description |
|---|---|---|
| `--generation <n>` | 1 | Generation hop count for confidence decay. |
| `--decay-factor <f>` | 0.8 | Per-generation confidence multiplier. |

### `roko knowledge sync`

Sync knowledge with a peer agent via the Mesh protocol. Supports `--json`.

```
roko knowledge sync <peer> [--workdir <path>] [--direction send|receive|both]
                    [--max-send <n>]
```

### `roko knowledge dream`

Dream consolidation -- offline process that reads episode logs, clusters them, and distills
patterns into structured knowledge entries and playbooks.

```
roko knowledge dream run [--workdir <path>]
roko knowledge dream report [--workdir <path>]
roko knowledge dream schedule [--workdir <path>]
roko knowledge dream journal [--limit <n>] [--workdir <path>]
```

| Subcommand | Description |
|---|---|
| `run` | Run a dream consolidation cycle immediately. Supports `--json`. |
| `report` | Show the latest dream report without running a new cycle. Supports `--json`. |
| `schedule` | Show when the next dream should fire. Supports `--json`. |
| `journal` | Display recent dream journal entries. `--limit` defaults to 10. |

### `roko knowledge custody`

Append-only audit log tracking how knowledge entries move through the system.

```
roko knowledge custody list [--limit <n>] [--workdir <path>]
roko knowledge custody show <index> [--workdir <path>]
roko knowledge custody verify [--workdir <path>]
```

### `roko knowledge signal-archive` (alias: `archive`)

Move old signals to cold storage (compressed monthly archives at `.roko/cold/`). This
archives signal data from the hot JSONL substrate, NOT neuro knowledge entries.

```
roko knowledge signal-archive [--older-than <duration>] [--batch-size <n>]
                              [--workdir <path>] [--dry-run]
```

| Flag | Default | Description |
|---|---|---|
| `--older-than <duration>` | `30d` | Archive signals older than this. Formats: `30d`, `7d`, `24h`, `60m`, `3600s`. |
| `--batch-size <n>` | 500 | Maximum signals per batch. |
| `--dry-run` | false | Print what would be archived. |

### `roko knowledge backfill-hdc`

Backfill HDC vectors for existing knowledge entries that lack them.

```
roko knowledge backfill-hdc [--workdir <path>]
```

---

## Learning and feedback

### `roko learn all`

Show all learning state in the run view's style: a label for each part (the router, experiments, efficiency,
episodes and how often they reused a lesson, reflexes, gate thresholds, knowledge) with its facts beside it, times in
the design system's forms, and the files it read on one closing line, relative to the workspace. The area views
(`roko learn router`, `efficiency`, `episodes`, `reflexes`, `knowledge-stats`) show one part each, in the same
frame, and so do `roko learn loops`, `roko learn self-model fit` and `roko learn probes`. `--json` is unchanged.

```text
◆ roko  learn
  what roko has learned in this workspace, from its runs

  Routing      25 observations · static (it moves to confidence at 50 observations and to UCB at 200)
               Graph tasks start on the model ladder's rung; the router's pick is recorded beside it
               32 outcomes: gpt-5.4 10 tries, 9 passed · gpt-5.4-mini 22 tries, 21 passed
  Experiments  none
  Efficiency   220 events, 19 Oct to 28 Oct
               latest: 28 Oct, gpt-5.4 on p5-5-auval-clean task T1, passed, $0.10
  Episodes     131 episodes, 19 Oct to 28 Oct
  Reuse        over the last 131 episodes:
               a playbook matched 67.9% · a lesson or playbook used 74.0%
  Knowledge    50 live, 12 retired · average confidence 0.382

  Read from .roko/learn/cascade-router.json, … and .roko/neuro/knowledge.jsonl.
```

```
roko learn all [--workdir <path>]
```

### `roko learn route` (alias: `router`)

Show cascade router state. The router moves through three stages: `static` (0-49
observations), `confidence` (50-199), `ucb` (200+).

```
roko learn route [--workdir <path>]
```

### `roko learn experiments`

Manage prompt A/B experiments.

```
roko learn experiments [--workdir <path>]                                # List all
roko learn experiments list [--workdir <path>] [--limit <n>]
roko learn experiments create --name <name> --section <section> --variants <variants>
roko learn experiments conclude <name> [--workdir <path>]
roko learn experiments report <name> [--workdir <path>]
```

### `roko learn efficiency`

Show efficiency metrics from `.roko/learn/efficiency.jsonl`: how many events, over what span, the latest, and how
many tie to a task.

```
roko learn efficiency [--workdir <path>] [--limit <n>] [--tail <n>]
                      [--since <date|time>] [--plan <id>] [--task <id>]
```

`--since` (a `YYYY-MM-DD` date, read as midnight UTC, or an RFC 3339 time), `--plan` and `--task` (a part of the
id) keep only the matching events, and every figure, as text and as `--json`, is of those; the view's first line
says how many of the log's events it covers, and why (`3 of 220 events (plan p5, the last 3)`). `--limit` or
`--tail` then keeps the first or the last N of them and lists each one; `--json` lists them as `latest`.

### `roko learn episodes`

Show episode summary from `.roko/episodes.jsonl`.

```
roko learn episodes [--workdir <path>] [--limit <n>] [--tail <n>]
                    [--since <date|time>] [--plan <id>] [--task <id>]
                    [--status pass|fail]
```

The filters work as `roko learn efficiency`'s do, and `--status` keeps the episodes that passed or failed. The
reuse rates are then over the latest of the matching episodes; the hindsight corrections are the log's.

### `roko learn reflexes`

Show T0 reflex rules (count, top five by hits, recent demotions).

```
roko learn reflexes [--workdir <path>]
```

### `roko learn gates`

Show adaptive gate threshold state.

```
roko learn gates [--workdir <path>]
```

### `roko learn knowledge-stats` (alias: `knowledge`)

Show durable knowledge entry counts.

```
roko learn knowledge-stats [--workdir <path>]
```

### `roko learn playbooks`

Show learned playbook store contents (name, trigger pattern, success/failure counts).

```
roko learn playbooks [--workdir <path>]
```

### `roko learn sections`

Show per-section prompt pass-rate statistics (worst sections first).

```
roko learn sections [--workdir <path>]
```

### `roko learn tools`

Show tool usage statistics from the tool audit log.

```
roko learn tools [--workdir <path>]
```

### `roko learn feedback-proof`

Trace an end-to-end feedback loop: knowledge ingested -> injected -> gate pass -> confirmation.

```
roko learn feedback-proof [--workdir <path>]
```

### `roko learn role-costs`

Show per-role cost profiles (average and p95 cost, token budget, pass rate). Cost figures cover only turns whose cost was measured; turns with an unknown cost are counted in a "No Cost" column, and a role with none measured shows `unknown`.

```
roko learn role-costs [--workdir <path>]
```

### `roko learn graduation`

Show graduation policy state (configured policies, counters, evaluation preview).

```
roko learn graduation [--workdir <path>]
```

### `roko learn inspect`

Read-only inspection of a learning subsystem.

```
roko learn inspect gates [--workdir <path>]
roko learn inspect routing [--workdir <path>]
roko learn inspect budget [--workdir <path>]
```

---

## Safety and audits

Where a person reviews what roko held back or found: the immune controls that keep an agent or a
tool out of a workspace's runs (`roko safety`), the tool calls runs hold for approval
(`roko effects`), and what the random deep audits of green attempts found (`roko audit`). Each
command works on one workspace (`--workdir`, else the global `--repo`, else the current
directory), and the global `--json` prints its report as JSON.

### `roko safety`

List the immune controls in force in a workspace, and release one, with an audit record.

```
roko safety controls [--workdir <path>]
roko safety release <agent-id> --reason <why> [--by <name>] [--workdir <path>]
roko safety release --tool <tool> --scope <scope> --reason <why> [--by <name>] [--workdir <path>]
```

Two immune boundaries write controls, and the workspace keeps each one until it lapses or a
person releases it:

| Control | Written when | What it does | Ledger |
|---|---|---|---|
| Agent isolation | The provider boundary withholds a provider result with a high or critical finding | Denies that agent id before every dispatch, for 7 days from when it was written, or until it is released. A control written before controls expired (`expires=never`) stays until it is released | `.roko/immune/agent-controls.json` |
| Tool control | The tool-result boundary withholds a suspect tool result and decides to limit or isolate its source | Refuses that tool from that source in the workspace: `isolated` until it is released, or `rate_limited` for a minute | `.roko/immune/tool-controls.json` |

A tool call that an isolation refuses gets an error naming the
`roko safety release --tool <tool> --scope <scope>` command that releases it.

`controls` prints one line per control in force: an agent with its `state`, its `reason`
(`provider_output_immune_containment` for one the provider boundary wrote), when it `expires`
and its `control` id; a tool with its `scope`, its `state` (and `until`, for a rate limit), when
it was `issued`, and the hash of the withheld `output` that triggered it. Expired controls are
left out. With `--json` it prints `{"agent_controls": [...], "tool_controls": [...]}`. A ledger
that cannot be read fails the command (exit 2) instead of reporting no controls.

`release` removes one control, appends one line to the audit file beside its ledger
(`.roko/immune/agent-control-releases.jsonl` or `.roko/immune/tool-control-releases.jsonl`),
and prints what it released and the audit file's path; with `--json`,
`{"released": <line>, "audit_path": <path>}`. When there is no such control it says so and
exits 1, and writes no line.

| Arg/Flag | Default | Description |
|---|---|---|
| `<agent-id>` | -- | The agent whose isolation control to release, as `controls` lists it. Not with `--tool`. |
| `--tool <tool>` | -- | The tool whose control to release, as listed. Needs `--scope`. |
| `--scope <scope>` | -- | That control's source scope, as listed: `builtin:local`, `builtin:network`, `mcp:<server>`, `web_search:<provider>`, `retrieval:<id>` or `plugin:<name>`. |
| `--reason <why>` | required | Why the control is released, for the audit line. |
| `--by <name>` | `$USER`, else `operator` | Who releases it. |
| `--workdir <path>` | cwd | Workspace root. |

The audit line records when (`released_at_ms`); the control (`agent_id` and `control_id`, or,
for a tool, `tool_name`, `source_scope`, its `state`, `issued_at_ms` and `triggering_output`);
`by`; `reason`; and `via`, how the release came in: `channel` `cli`, `by_source` `flag` (from
`--by`), `user_env` (from `$USER`) or `fallback` (`operator`), and `terminal`, whether standard
input was a terminal.

Only a person releases a control, after reviewing it (find-d05b5e):

- The default bash policy refuses `roko safety release` in an agent's `bash` and `run_tests`
  tool calls before they run, however the command is spelled: by any path to the binary, as
  `cargo run -p roko-cli --`, through `$ROKO_BIN`, or inside `sh -c '…'`, `$(…)` or a
  here-document fed to a shell. A quoted mention runs nothing and is allowed, as in
  `grep 'roko safety release' docs/`. A script file or an encoded command is out of its reach.
- The command refuses to run, with exit 1, before it reads or writes anything, in a process
  roko started for an agent or a check. It tells one by the variables roko sets on those
  processes, which their children inherit: both `CLAUDE_CODE_DISABLE_AUTO_MEMORY=1` and
  `CLAUDE_CODE_ADDITIONAL_DIRECTORIES_CLAUDE_MD=1` (the Claude Code agents roko runs; one of the
  two alone does not count); a variable that names a file in a `roko-cli-provider-*` directory
  (the provider config roko writes for a CLI agent's run, such as Gemini's
  `GEMINI_CLI_SYSTEM_SETTINGS_PATH`); `ROKO_TOOL_ARGS` (an extension tool's command);
  `ROKO_GATE_PLAN_ID`, `ROKO_GATE_TASK_ID`, `ROKO_GATE_RUNG` or `ROKO_GATE_ATTEMPT_SENTINEL` (a
  gate rung's commands and the tests they run); `ROKO_EFFECT_FILE` (an applied effect's receipt
  rungs); and `ROKO_CELL_INPUT` (a Graph shell cell's command). The refusal names the variable
  and says what a person does instead; with `--json` it prints
  `{"refused": <message>, "variables": [...]}`. An agent can unset a variable, so this does not
  stop an agent that hides them: it keeps roko from offering the release to its own agents and
  checks, and from recording one of their releases under a person's name.

`roko serve` releases an agent's control too, with
`POST /api/safety/controls/{agent_id}/release`, which needs permission `config:edit` (see
[26-HTTP-API.md §8.27](26-HTTP-API.md#827-safety-observability-and-controls)). Tool controls
have no route.

```bash
roko safety controls
roko safety controls --json
roko safety release live-a/cli --reason "blank answer, not tamper"
roko safety release --tool run_tests --scope builtin:local --reason "a false positive"
```

### `roko effects`

List the tool calls runs hold for approval, and approve or reject one.

```
roko effects list [--workdir <path>]
roko effects show <effect-id> [--workdir <path>]
roko effects approve <effect-id> [--note <text>] [--by <name>] [--workdir <path>]
roko effects reject <effect-id> [--note <text>] [--by <name>] [--workdir <path>]
```

A tool call has an outbound effect when it acts on the outside world: a call of an MCP tool that
is destructive, or open-world and not read-only (an MCP tool that does not describe itself
counts as both), or of a plugin tool that declares both network and write access. Built-in
tools have none. A run's outbound policy decides what happens to such a call: `allow` runs it,
`deny` refuses it, and `stage` holds it, as `.roko/state/effect-holds/<run>/<effect-id>.json`,
instead of running it. The policy is the plan's `[meta] outbound`, else the `outbound` of the
task domain's `[profiles.<domain>]`, else `stage` in the `ops` domain and `allow` elsewhere; a
`roko run` that a chat host starts over MCP sets `stage`. Only roko's own tool loop holds calls:
CLI agents such as Claude Code and Codex run their tools themselves.

| Subcommand | Description |
|---|---|
| `list` | The effects that wait for a decision, oldest first (id, tool, run, plan and task, when proposed), then the 20 most recent decisions. A call's arguments may carry secrets, so `list` never shows them. With `--json` it prints `{"waiting": [...], "decided": [...]}`, every decision newest first, and gives each waiting call's arguments as their JSON types, a string with its length. |
| `show <effect-id>` | One effect: while it waits, its hold, the call's arguments included; once decided, its decision, with the tail of the call's result and each receipt rung's verdict. Exits 1 for an unknown id. |
| `approve <effect-id>` | Replay the held call once, on the authority of this approval, through a fresh tool dispatcher over the MCP servers of the workspace's `.mcp.json`, which grants that tool alone; when the call succeeds, run the `kind = "receipt"` rungs of the verifier pack its task's domain follows. A call that cannot be replayed there (no `.mcp.json`, or no server offers the tool) is recorded as `failed`. |
| `reject <effect-id>` | Record the decision. The call never runs. |

| Flag | Default | Description |
|---|---|---|
| `--note <text>` | -- | `approve` and `reject`: why, recorded with the decision. |
| `--by <name>` | `$USER`, else `operator` | `approve` and `reject`: who decides. |
| `--workdir <path>` | cwd | Workspace root. |

A decision removes the hold, appends a record to `.roko/state/effects.jsonl` and prints it (as
JSON with `--json`). The record names the effect, its run, plan, task, tool and MCP server, the
`outcome`, `decided_by` and the note, the tail of the call's result with secrets scrubbed, and
the receipt verdicts, but never the call's arguments. The run has usually ended by then, so the
result goes to the record, not back to the agent. The `outcome` is `applied` (the call ran and
succeeded), `failed` (it ran and failed), `rejected`, or `ambiguous`: an earlier approval
started the call and recorded no result, so the call may have run, and it is not run again
(a `reject` of such an effect records `ambiguous` too). A decision claims the effect first, so
`approve` and `reject` of one effect from two places never both decide it: the second is refused
while the first runs, and records nothing. The record is appended under the file's lock and
synced. A receipt rung runs as `sh -c <command>` in the workspace, with `ROKO_EFFECT_FILE` naming
a file that holds `{"effect": <hold>, "result": <text>}`, and passes when it exits 0. `approve`
and `reject` exit 0 for an effect that ends `applied` with every receipt passing, or `rejected`;
any other outcome exits 1, as does an effect that is unknown, decided already or being decided.

`roko serve` lists and decides the same effects, with `GET /api/effects` and
`POST /api/effects/{id}/decision`
([26-HTTP-API.md §8.27](26-HTTP-API.md#827-safety-observability-and-controls)).

```bash
roko effects list
roko effects show effect-20261003T101500-1a2b3c4d
roko effects approve effect-20261003T101500-1a2b3c4d --note "checked the draft"
roko effects reject effect-20261003T101500-1a2b3c4d --note "wrong channel"
```

### `roko audit`

What the random deep audits of green attempts found, read-only.

```
roko audit status [--strata] [--workdir <path>]
roko audit replay [--runs <n>] [--workdir <path>]
roko audit reveal <run-id> [--workdir <path>]
roko audit incidents [--workdir <path>]
```

A plan run, a one-task `roko run` included, draws a random share of its green attempts, the
ones its checks accepted, for a deeper audit than its gates ran, as `[audit]` in `roko.toml`
sets it. An attempt's chance of being drawn is the base rate `rho` (0.10 unless set), which the
self-model's risk score can tilt, and never below the locked floor `eps_floor` (0.05 or more).
`--no-audit` on `roko run` or `roko plan run` turns audits off for that run, and
`[audit] enabled = false` for every run. A run commits to a secret draw key when it opens and
reveals the key when it closes; the commitment, the draws, the audit results, the window
estimates and the incidents go to a hash-chained ledger in the workspace's audit vault. The
vault lies outside every directory agents work in: `$ROKO_AUDIT_HOME`, else `[audit] home`,
else `~/.roko/audit`, with one directory per workspace, created when missing (mode 0700). A
vault that would lie inside the workspace fails the command. These commands read the ledger and
the files beside it (the strictness ladder, the routing trust, the incidents) and write no
audit record. They print no key, revealed or not, and no hidden test.

| Subcommand | Description |
|---|---|
| `status [--strata]` | The latest closed estimation window (one closes after `[audit] window_units` green units or `window_hours` hours, whichever comes first) and, for each stratum in it (task type / model / arm / verdict), its green units, the units the lottery selected, θ̂ (the estimated false-green rate) with its 95% Wilson interval, and Kish's effective sample size n_eff. Then the strictness ladder's verify depth per task type, from `V0` (the authored checks) to `V4` (hidden tests, mutation testing and a cross-family review added); each model and harness's routing trust, its posterior mean false-green rate and P(θ > 2·θ_max), marked `(left out)` when that probability is above 0.9, which keeps the pair out of standard-band routing; the models a gate-gaming alert was logged for; what the audits spent, against `[audit] budget_frac` of run spend, and how often the budget stopped them; the selected units still to audit; and how many of the judge's verdicts (`.roko/learn/judge-calibration.jsonl`) agree with the audit labels. `--strata` adds every verdict stratum's green units over all runs, `forced_accept` included. |
| `replay [--runs <n>]` | A sensitivity check of the latest window's interval: `n` lotteries (default 200), each keeping each of the window's audited units with probability 0.5 by a keyed draw that counts for nothing, re-estimate θ. Prints the window's θ̂ and interval, the lotteries' median θ̂ with its 2.5% and 97.5% quantiles, and the share of their intervals that hold the window's θ̂. |
| `reveal <run-id>` | Recompute every draw of the run from its revealed key, check the key against the run's commitment, and walk the ledger's hash chain. Exits 1 on any mismatch, on a broken chain, and for a run with no commitment or whose key is not revealed yet. |
| `incidents` | The incidents, with their kind (`false_green`, `spec_gaming`, `weak_oracle`, `leak_canary` or `battery_fault`), status (`open`, `triaged`, `fix_task_created`, `dismissed_battery_fp`, `accepted_risk` or `closed`), model, task and fix proposal; then the isolation proposals, for a model and harness that gamed repeatedly, which wait for an operator. |

```bash
roko audit status
roko audit status --strata
roko audit replay --runs 1000
roko audit reveal graph-run-20261003T101500
roko audit incidents
```

---

## Jobs

Manage marketplace jobs. The job system is the interface between Roko's orchestrator and
its agent fleet.

### `roko job list`

```
roko job list [--status <status>] [--workdir <path>]
```

Status values: `open`, `assigned`, `in_progress`, `submitted`, `completed`, `failed`, `cancelled`.

### `roko job create`

```
roko job create <title> [--type <type>] [--description <text>] [--priority <priority>]
                [--auto-execute] [--plan-id <id>] [--tag <tag>...]
                [--reward <reward>] [--posted-by <id>] [--workdir <path>]
```

| Flag | Default | Description |
|---|---|---|
| `--type <type>` | `research` | Job type: `research`, `coding_task`, `chain_monitor`, `chain_analysis`, `review`, `documentation`, `testing`. |
| `--priority <priority>` | `medium` | Priority: `low`, `medium`, `high`, `critical`. |

### `roko job match`

Match a proposed job against registered agents via roko-serve.

```
roko job match <title> [--serve-url <url>] [--description <text>]
               [--language <lang>] [--min-tier <tier>]
               [--reward <reward>] [--skills <skills>] [--workdir <path>]
```

### `roko job show`

```
roko job show <id> [--workdir <path>]
```

### `roko job execute`

```
roko job execute <id> [--serve-url <url>] [--workdir <path>]
```

### `roko job cancel`

```
roko job cancel <id> [--workdir <path>]
```

### `roko job recover`

Recover an interrupted in-progress job. If the job has a durable submission, it completes;
otherwise it transitions back to open.

```
roko job recover <id> [--workdir <path>]
```

---

## Configuration

### Core config management

The global-config wizard is `roko setup --global` (see [`roko setup`](#roko-setup)).

#### `roko config show`

Print the effective merged config with per-field source tags. `--effective` prints the fully-resolved config as
TOML instead. Name a section to print only that part of the fully-resolved config, as TOML: a top-level table such
as `agent` or `dreams`, or a dotted path such as `providers.anthropic`. Secrets are redacted either way.

```
roko config show [<section>] [--workdir <path>] [--effective]
```

#### `roko config path`

Print the resolved global + project + env config paths.

```
roko config path [--workdir <path>]
```

#### `roko config edit`

Open `$EDITOR` on the chosen config file.

```
roko config edit [--global] [--project] [--workdir <path>]
```

#### `roko config set`

Set a dotted key in the global config, or in the project's `roko.toml` with
`--project`. A secret key such as `serve.auth.api_key` goes to the project's
`.roko/.env` instead, as its `ROKO__` variable (`ROKO__SERVE__AUTH__API_KEY`),
whatever the flags, and is removed from the config files agents can read.

```
roko config set <key> <value> [--global] [--project] [--workdir <path>]
```

```bash
roko config set agent.command claude
roko config set agent.model claude-opus-4-5 --project
roko config set serve.auth.api_key <key>   # stored in .roko/.env
```

#### `roko config validate`

roko's one config health check: `roko.toml`'s syntax, schema and the loader's invariants,
provider and model references, unset API key variables, the settings `plan run` ignores, and
whether each provider's base URL answers. `--quick` leaves out that network probe; every other
check is offline. It exits 1 when the file is not valid, and `--json` prints its report as
`{"valid", "path", "errors", "warnings"}` (see [Exit codes](#exit-codes)).

```
roko config validate [--quick] [--workdir <path>]
```

#### `roko config migrate`

Migrate a legacy `roko.toml` into explicit `[providers.*]` and `[models.*]` tables.

```
roko config migrate [--workdir <path>] [--dry-run] [-y]
```

#### `roko config export`

Export config as environment variables for a deployment target.

```
roko config export [--workdir <path>] [--env <target>] [--output <path>]
```

| Flag | Description |
|---|---|
| `--env <target>` | Deployment target: `railway`, `docker`, or `fly`. |

#### `roko config env`

List all recognized environment variables with descriptions.

```
roko config env [--json]
```

### Providers

```
roko config providers list [--workdir <path>]
roko config providers health [--workdir <path>] [--check-credits]
roko config providers reset-health [<provider>] [--workdir <path>]
roko config providers test [<provider>] [--all] [--workdir <path>]
roko config providers available
roko config providers discover [--workdir <path>]
roko config providers add <name> [--dry-run] [--workdir <path>]
roko config providers catalog [--workdir <path>]
```

| Subcommand | Description |
|---|---|
| `list` | List configured providers and their connection status. |
| `health` | Show persisted circuit-breaker health and latency. `--check-credits` verifies API account credits. |
| `reset-health [<provider>]` | Clear a provider's persisted circuit once its cause is fixed (a CLI logged in again, a bill paid), so runs route to it again; lifetime counts stay. Without a provider, clears every provider held out of routing. |
| `test [<provider>] [--all]` | Send a minimal request to verify connectivity. |
| `available` | List all supported provider kinds with required credentials. |
| `discover` | Scan environment for API keys and report available providers. |
| `add <name>` | Interactive provider setup with catalog defaults. |
| `catalog` | Show all known providers from the built-in catalog with availability status. |

### Models

```
roko config models list [--names-only] [--workdir <path>]
roko config models route <model> [--explain] [--complexity <tier>] [--workdir <path>]
```

| Subcommand | Description |
|---|---|
| `list` | List configured models and capabilities. `--names-only` prints one name per line. Alias: `ls`. |
| `route <model>` | Show the routing decision. `--explain` shows the full trace. `--complexity` sets tier: `mechanical`, `focused`, `integrative`, `architectural`. |

### Subscriptions

```
roko config subscriptions list
roko config subscriptions add --template <name> --trigger <glob>
roko config subscriptions remove <id>
roko config subscriptions enable <id>
roko config subscriptions disable <id>
```

### Events

```
roko config events [--workdir <path>]
```

Inspect configured event sources (cron jobs, file watchers).

### Plugins

```
roko config plugins list [--workdir <path>] [--json]
roko config plugins install <source> [--workdir <path>]
roko config plugins publish <source> --publisher <id> [--registry <url>] [--workdir <path>]
roko config plugins remove <name> [--workdir <path>]
roko config plugins audit [--workdir <path>]
```

| Subcommand | Description |
|---|---|
| `list` | List available and installed plugins. |
| `install <source>` | Install a plugin from a local path or registry. |
| `publish <source>` | Build, sign, and publish a WASM extension directory to an authenticated relay registry. Requires `ROKO_EXTENSION_REGISTRY_PUBLISH_TOKEN` and `ROKO_EXTENSION_REGISTRY_SIGNING_KEY`. |
| `remove <name>` | Remove an installed plugin by name. |
| `audit` | Audit installed plugins and report capabilities. |

### Secrets

```
roko config secrets set <NAME> [VALUE] [--project]
roko config secrets get <NAME> [--project]
roko config secrets list [FILTER] [--project]
roko config secrets rotate <NAME> [VALUE] [--project]
roko config secrets check
```

One command for both secret stores (`crates/roko-cli/src/secrets.rs`):

- Without `--project`, `NAME` is a provider key's variable (`ANTHROPIC_API_KEY`,
  `ROKO__SERVE__AUTH__API_KEY`), kept in `~/.roko/.env`, the file every roko command
  loads before it reads any config. `get` shows it only by its last four characters.
- With `--project`, `NAME` is a `namespace.key` (`webhook.github`), kept in the workspace's
  `.roko/secrets.toml`, which webhook triggers read.

Without `VALUE`, `set` and `rotate` read the value from stdin, or ask for it without echo on
a terminal, which keeps it out of shell history. `rotate` also records the rotation in
`~/.roko/secrets/audit.jsonl` and asks a running daemon to reload. `check` reads the active
config file's `${VAR}` references and reports which are set and which missing (a
`GITHUB_TOKEN` or `SLACK_BOT_TOKEN` is checked against its API too); it exits non-zero when
one is missing or refused.

### MCP servers

```
roko config mcp list [--workdir <path>]
roko config mcp test <name> [--workdir <path>]
roko config mcp add <name> --command <cmd> [--args <args>] [--workdir <path>]
```

| Subcommand | Description |
|---|---|
| `list` | List configured MCP servers. |
| `test <name>` | Test an MCP server by performing a real initialize + tools/list handshake. |
| `add <name>` | Add an MCP server configuration. |

### Presets

Apply validated configuration presets. Each supports `--dry-run`, `--yes`, `--global`, `--project`.

```
roko config preset gates [--workdir <path>] [--dry-run] [-y] [--global] [--project]
roko config preset routing [--workdir <path>] [--dry-run] [-y] [--global] [--project]
roko config preset budget [--workdir <path>] [--dry-run] [-y] [--global] [--project]
roko config preset model <name> [--workdir <path>] [--dry-run] [-y] [--global] [--project]
```

---

## Server and deployment

### `roko serve`

Start the HTTP API server on `:6677` (REST routes, counted in `tools/http_route_inventory.snapshot.json`, plus SSE and WebSocket).

```
roko serve [--bind <addr>] [--port <port>] [--workdir <path>]
           [--tui] [--enable-terminal]
```

| Flag | Default | Description |
|---|---|---|
| `--bind <addr>` | `127.0.0.1` | Address to bind. |
| `--port <port>` | `PORT`, else `[server] port` (6677) | Port number. |
| `--tui` | false | Run the interactive TUI dashboard embedded in the server process. Reads live state from StateHub (zero-copy, no file polling). |
| `--enable-terminal` | false | Expose the PTY terminal routes. |

Stopping serve (SIGINT, SIGTERM or SIGHUP, `roko serve stop` or `restart`, `--idle-exit`) stops the plan runs and
gated prompt runs it holds first: each ends `interrupted` ("roko serve stopped while this run was going"), and its
checkpoint can be resumed. serve waits up to 10 seconds for them to settle and keeps its workspace until it exits. A
run that has not settled by then, or a second signal, ends it at once: it kills every process it started, marks the
running plans' checkpoints `interrupted` and exits. `roko serve stop` waits `--timeout` seconds (default 20) for the
process to exit before it sends SIGKILL, and its JSON says `"killed": true` when it did; `roko serve restart` starts
the new serve only once the old process is gone.

### `roko acp`

Start ACP (Agent Client Protocol) server for editor integration. Uses stdio for JSON-RPC;
logs are redirected to a file to avoid corrupting the protocol channel.

```
roko acp [--workdir <path>] [--profile <profile>] [--config <path>]
         [--global-config <path>] [--log-file <path>]
```

| Flag | Default | Description |
|---|---|---|
| `--workdir <path>` | `.` | Working directory. |
| `--profile <profile>` | `default` | Configuration profile. |
| `--config <path>` | -- | Path to `roko.toml`. |
| `--global-config <path>` | -- | Path to a global roko.toml merged with workspace/editor config. |
| `--log-file <path>` | `.roko/acp.log` | Log file path. |

### `roko daemon`

Manage daemon mode.

```
roko daemon start [--foreground] [--port <port>]
roko daemon stop
roko daemon status
roko daemon logs [-f] [-n <lines>]
roko daemon reload
roko daemon restart [--port <port>]
roko daemon install [--port <port>]
roko daemon uninstall
```

| Subcommand | Description |
|---|---|
| `start` | Start the daemon. `--foreground` runs in foreground. |
| `stop` | Stop the daemon. |
| `status` | Show daemon status. |
| `logs` | Show logs. `-f` follows. `-n` sets line count (default: 50). |
| `reload` | SIGHUP equivalent -- re-scan subscriptions and templates without restart. |
| `restart` | Restart the daemon. |
| `install` | Keep this project's daemon running: a launchd login item (`dev.nunchi.roko.serve.<id>`) on macOS, a systemd user service (`roko-serve-<id>.service`) on Linux, one per project, run in the project with `--workdir`. `--port` defaults to the project's `[server] port`; a port another project's login item uses is refused. |
| `uninstall` | Remove this project's login item or user service; other projects' stay. |

### `roko deploy`

Deploy to cloud targets.

#### `roko deploy railway`

Deploy to Railway via the public GraphQL API.

```
roko deploy railway [--workdir <path>] [--with-mirage] [--workers <templates>]
                    [--unsafe-public] [--dry-run]
```

`--workers` deploys a `roko-worker-<template>` service for each template named, each with a task token of its
own in its `ROKO_WORKER_TOKEN` variable, which a caller of its `POST /task` sends as the bearer token (see
[`roko worker`](#roko-worker)). The deploy prints each worker's URL and where its token is, never the token.
`roko deploy fly` and `roko deploy docker` deploy `roko serve` and start no worker.

#### `roko deploy fly`

Generate `fly.toml` and deploy with Fly.io, or deploy an existing Fly config, such as
`fly.showcase.toml`, with `--fly-config`: its app, primary region and build target are used unless
a flag overrides them, and nothing is written. Besides auth, the security checklist covers the
terminal and S11's G0–G2 (Privy, public routes, passphrase sessions); in showcase mode each one
blocks the deploy unless `--unsafe-public` is given. The checklist reads roko's own config, so
`roko --config docker/showcase.roko.toml deploy fly --fly-config fly.showcase.toml` checks the
showcase image's. A dry run prints the plan even when the checklist blocks, then exits non-zero.

```
roko deploy fly [--workdir <path>] [--unsafe-public] [--dry-run]
                [--app <name>] [--region <region>] [--fly-config <path>]
                [--build-target <stage>] [--dockerfile <path>]
                [--health-path <path>] [--volume-source <name>]
                [--volume-destination <path>] [--force]
```

#### `roko deploy docker`

Build the local Docker image and tag it.

```
roko deploy docker [--workdir <path>] [--registry <namespace>] [--push]
                   [--unsafe-public] [--dry-run] [--dockerfile <path>]
                   [--target <stage>] [--image <name>]
```

### `roko showcase`

Make or hash the login passphrase of the public showcase.

```
roko showcase passphrase new
roko showcase passphrase hash
```

With `[showcase] enabled = true`, `roko serve` runs the passphrase-gated public showcase.
Visitors share one passphrase, and serve keeps only its Argon2id PHC string, which it reads from
the `ROKO_SHOWCASE_PASSPHRASE_HASH` environment variable: a deploy secret, never a `roko.toml`
key. In showcase mode serve refuses to start unless that variable holds an Argon2id PHC string.
These commands make that value.

| Subcommand | Description |
|---|---|
| `passphrase new` | Print a new passphrase once, then its PHC string on the next line. The passphrase comes from the operating system's random generator: 20 lower-case Crockford base32 characters (no `i`, `l`, `o` or `u`) in four groups of five, `xxxxx-xxxxx-xxxxx-xxxxx`, 100 bits. |
| `passphrase hash` | Read a passphrase from standard input, less one trailing newline, and print its PHC string with a fresh salt: for rotating to a passphrase you chose. Exits 1 when standard input is empty. A passphrase outside the 12 to 256 bytes the showcase login accepts is still hashed, with a warning on stderr. |

The PHC string reads `$argon2id$v=19$m=19456,t=2,p=1$<salt>$<hash>`: Argon2id with 19 MiB of
memory, two passes and one lane. Both commands write to standard output only, and put neither
the passphrase nor its hash on disk or in the log. To deploy the showcase, see
[`roko deploy fly`](#roko-deploy-fly) and its `--fly-config fly.showcase.toml`.

```bash
roko showcase passphrase new
printf '%s' "$PASSPHRASE" | roko showcase passphrase hash
```

### `roko worker`

Run as a deployed worker: an HTTP server that runs one agent template, read from `ROKO_TEMPLATE_JSON`, for
each task it is sent.

```
roko worker [--port <port>] [--bind <address>]
```

Port: `--port`, else `PORT`, else `8080`. Default address: `0.0.0.0`.

| Route | Who may call it |
|---|---|
| `GET /health` | Anyone (the platform's health check) |
| `POST /task` | A caller that sends the worker's task token as `Authorization: Bearer <token>` |
| `GET /status` | The same |

The task token is `ROKO_WORKER_TOKEN`. Off loopback the worker does not start without it, because a task runs a
plan, and the plan's verify commands, on the worker. On a loopback address (`--bind 127.0.0.1`) it may run
without one, and its startup line then says that any local caller is admitted. `roko deploy railway --workers`
and serve's `POST /api/deployments` mint a token for each worker they start and set it there; serve sends it
with each task it proxies (`POST /api/deployments/{id}/task`).

A task is `{"params": {...}}`. Its params name the work, never a command or a path: a task that sets
`github_mcp_command`, `github_mcp_args`, `workspace_dir` or `plan_dir` is refused with 400. For the
`code-implementer` template, `github_owner` and `github_repo` (or `repo_url`) and `plan_slug` must each be a
plain name (`[A-Za-z0-9][A-Za-z0-9._-]*`), and `github_token` a GitHub token's characters (letters, digits,
`_`, `.`, `-`); they are refused otherwise before the worker touches its disk. The worker clones
`https://github.com/<owner>/<repo>.git` into a directory of the task's own, `<workspace>/task-<id>/<repo>`,
runs the clone's `plans/<plan_slug>` (or `.roko/plans/<plan_slug>`) and opens a pull request from
`impl/<plan_slug>` through the GitHub MCP server, which gets the job's token as its `GITHUB_TOKEN`, in its
environment only. When the task ends it removes its own directory, so two tasks for one repository never touch
each other's clone. The log names a task's params, never their values. What the worker's own environment sets:

| Variable | Meaning |
|---|---|
| `ROKO_WORKER_TOKEN` | The task token `POST /task` and `GET /status` need (secret) |
| `ROKO_WORKER_CALLBACK_TOKEN` | Sent as `X-Roko-Worker-Token` with the result it posts to `ROKO_CONTROL_PLANE_URL` |
| `ROKO_WORKER_WORKSPACE_DIR` | Where the tasks' directories, and their clones, go (default `/tmp/roko-workspace`) |
| `ROKO_WORKER_GITHUB_MCP_COMMAND`, `ROKO_WORKER_GITHUB_MCP_ARGS` | The GitHub MCP server the pull request is opened through (default `roko-mcp-github`, no arguments) |
| `ROKO_WORKER_GITHUB_TOKEN` | The worker's own GitHub token, for a task that carries no `github_token`. Unset, such a task is refused; the worker never falls back to `GITHUB_TOKEN` |

---

## Graph, feeds, recipes, and triggers

### `roko graph`

Execute, validate, and inspect graph definitions (DAGs of cells).

```
roko graph run <definition> [--workdir <path>]
roko graph validate <definition> [--workdir <path>]
roko graph inspect <definition> [--workdir <path>]
```

### `roko feed`

Inspect and manage runtime data feeds.

```
roko feed list [--workdir <path>]
roko feed status [--workdir <path>]
roko feed start <feed-id> [--workdir <path>]
roko feed stop <feed-id> [--workdir <path>]
```

### `roko recipe`

Manage and evaluate pure-data feed recipes.

```
roko recipe list [--workdir <path>]
roko recipe show <recipe-id> [--workdir <path>]
roko recipe validate <recipe-id> [--workdir <path>]
roko recipe run <recipe-id> [--workdir <path>]
```

### `roko trigger`

Manage trigger bindings.

```
roko trigger list [--workdir <path>]
roko trigger show <trigger-id> [--workdir <path>]
roko trigger create <trigger-id> [--workdir <path>]
roko trigger fire <trigger-id> [--workdir <path>]
```

---

## Utilities

### `roko replay`

Walk the lineage DAG rooted at a signal hash and print it. Useful for forensic investigation.

```
roko replay <hash> [--workdir <path>] [--forensic] [--from-event <step>]
            [--format tree|json]
```

| Arg/Flag | Default | Description |
|---|---|---|
| `<hash>` | required | Signal hash (64 hex chars). |
| `--forensic` | false | Show timestamps, full hashes, metadata. |
| `--from-event <step>` | -- | Include only events at or after this traversal index (1-based). |
| `--format <format>` | `tree` | Output format: `tree` or `json`. |

### `roko inject`

Inject a signal into a running session. **Note**: Signal injection is being wired for full
end-to-end delivery; see [In-progress changes](#in-progress-changes).

```
roko inject <session> <payload> [--kind directive|abort|context] [--workdir <path>]
```

| Arg/Flag | Default | Description |
|---|---|---|
| `<session>` | required | Target session ID. |
| `<payload>` | required | Payload text. |
| `--kind <kind>` | `directive` | Kind of signal to inject. |

### `roko new`

Generate boilerplate for a Roko trait or domain profile. **Note**: Some scaffold templates
are being fixed; see [In-progress changes](#in-progress-changes).

```
roko new <type> <name> [--output <path>]
```

Supported types: `gate`, `scorer`, `policy`, `substrate`, `composer`, `domain`, `template`,
`event-source`.

```bash
roko new gate my-custom-gate
roko new scorer priority-scorer --output ./crates/roko-custom/
```

### `roko explain`

Explain a roko concept with progressive disclosure (3 depth levels).

```
roko explain <topic> [--depth 1|2|3]
```

Topics: `gates`, `routing`, `cognitive`, `neuro`, `daimon`, `dreams`, `signal`, `cfactor`.

```bash
roko explain gates                 # Summary
roko explain routing --depth 2     # How it works
roko explain dreams --depth 3      # Internals
```

### `roko completions`

Generate shell completion scripts.

```
roko completions <shell>
```

Shells: `bash`, `zsh`, `fish`.

```bash
roko completions bash >> ~/.bashrc
roko completions zsh >> ~/.zshrc
roko completions fish > ~/.config/fish/completions/roko.fish
```

### `roko index`

Code intelligence: build, search, and inspect the workspace index.

```
roko index build [--path <path>]
roko index rebuild [--path <path>]
roko index search <query> [--kind <kind>] [--strategy <strategy>]
                  [--file-pattern <glob>] [--limit <n>] [--path <path>]
roko index stats [--path <path>]
```

| Search flag | Default | Description |
|---|---|---|
| `--kind <kind>` | -- | Symbol kind: `function`, `struct`, `enum`, `trait`, `const`, `type`, `module`, `impl`. |
| `--strategy <strategy>` | `keyword` | Search strategy: `keyword`, `structural`, `hybrid`. |
| `--file-pattern <glob>` | -- | Glob filter on file paths. |
| `--limit <n>` | 20 | Maximum results. |

Under `--json` each prints one document: `build` and `rebuild` what the index holds (`database`, `files`, `symbols`,
`edges`, `rankings`, `languages`, and the seconds it took), `search` `{"query", "results", "total"}`, and `stats`
what the database holds, with `built: false` and `next` when there is none, or `problem` and `next` when this roko
cannot read it as it is (both exit 0).

### `roko run-index`

Inspect or rebuild derived per-run event indexes offline.

```
roko run-index repair [--max-bytes <n>] [--deadline-secs <n>] [--apply]
```

### `roko demo`

Prepare a workspace for a demo.

```
roko demo setup [--workdir <path>]
roko demo warm [--workdir <path>]
```

| Subcommand | Description |
|---|---|
| `setup` | Build the release binary with `cargo build -p roko-cli --release`, in the current directory; run `roko init` in the workspace when it has no `.roko/`; look for the demo pages in `demo/demo-web/`, with a warning when `builder.html` is missing; and print how to run the demo: `roko serve`, then `http://localhost:6677` and the pages `/demo/builder.html`, `/demo/terminal.html` and `/demo/index.html`. A failed build stops it after saying so, and it still exits 0 (bug-a1cff1). |
| `warm` | Send five fixed demo prompts to a model, one live call each, through the single-prompt path that `roko bench demo --real` uses, with roko's built-in default models and providers rather than the workspace's (of its `roko.toml`, only `[routing]` is read); each call records provider health and routing feedback under `.roko/learn/`. Then print how many files `.roko/demo-cache/` holds. Nothing writes that directory: the file cache that `ROKO_DEMO_CACHE=1` is meant to turn on has no caller, so the calls are not cached and the count is what the directory already held (gap-362b00). |

| Flag | Default | Description |
|---|---|---|
| `--workdir <path>` | cwd | Workspace to prepare. |

---

## Interactive dashboard

### `roko dashboard`

Launch the interactive ratatui TUI dashboard.

```
roko dashboard [--page <slug>] [--list-pages] [--text] [--workdir <path>]
               [--snapshot <dir>] [--high-contrast] [--reduced-motion]
```

| Flag | Description |
|---|---|
| `--page <slug>` | Specific dashboard page slug to render. |
| `--list-pages` | List all available page slugs and exit. |
| `--text` | Force text-mode output instead of the interactive terminal UI. |
| `--snapshot <dir>` | Render all TUI tabs headlessly to text files and exit. |
| `--high-contrast` | Use high-contrast color scheme (WCAG 2.1 AA). |
| `--reduced-motion` | Disable animations for reduced-motion accessibility. |

The dashboard can also be launched embedded in the server: `roko serve --tui`.

**TUI tab structure:**

| Tab | Key | Alt key | Content |
|---|---|---|---|
| Dashboard | F1 | `1` | Health gauges, plan progress, cost summary, C-factor |
| Plans | F2 | `2` | Plan tree, task progress, wave overview |
| Agents | F3 | `3` | Agent output, diffs, token burn, parallel pool |
| Git | F4 | `4` | Branch tree, commit graph, worktree list |
| Logs | F5 | `5` | Scrollable log viewer with level filtering |
| Config | F6 | `6` | Config editor / effective config view |
| Inspect | F7 | `7` | Signal DAG inspector, episode replay |
| Marketplace | F8 | `8` | Job browser, creation, assignment |
| Learning | F9 | `9` | Cascade router, model routing, efficiency metrics |
| Providers | F10 | `0` | Provider health, cost, latency, circuit state |

**Global keybindings:**

| Key | Action |
|---|---|
| `F1`-`F10` | Switch tab |
| `1`-`9`, `0` | Switch tab (digit aliases) |
| `q` | Quit (shows confirm dialog) |
| `Ctrl+C` | Quit immediately |
| `?` | Show help modal |
| `Tab` / `Shift+Tab` | Focus next/previous panel |
| `n` | Dismiss notification |
| `Ctrl+R` | Refresh |
| `Ctrl+A` | Approve all pending commands |

---

## Authentication

### `roko login`

```
roko login [<url>] [--api-key] [--check] [--dashboard-url <url>]
```

| Arg/Flag | Default | Description |
|---|---|---|
| `<url>` | `http://localhost:6677` | URL of the roko-serve instance. |
| `--api-key` | false | Login with an API key instead of browser auth. |
| `--check` | false | Non-interactive: validate stored credential only. Requires `--api-key`. |
| `--dashboard-url <url>` | `http://localhost:5173` | Dashboard URL for browser auth. Env: `NUNCHI_DASHBOARD_URL`. |

```bash
roko login                              # Browser auth
roko login --api-key                    # API key auth
roko login --api-key --check            # Validate stored key
roko login https://my-server.com        # Remote server
```

Under `--json`, `--check` prints `{"authenticated": true, "server": …}`; a login that asks for a key or opens the
browser refuses `--json` (exit 1, `json_unsupported`).

### `roko logout`

Remove stored credentials; under `--json`, `{"removed", "path"}`.

```
roko logout
```

### `roko whoami`

Show current authentication status. Not logged in is an answer (exit 0). Under `--json`, `{"logged_in": false}`, or
the credential's `server`, `method`, `stored_at`, `user`, `email`, `wallet`, `via` and masked `token`, and for an API
key `status` (`valid`, `invalid` or `unreachable`, with `status_error`).

```
roko whoami
```

---

## Vision loop

Iterative vision-guided UI refinement. Takes a screenshot, evaluates with a vision model,
makes code changes, and repeats until the score threshold is reached.

```
roko vision-loop <target-file> --goal <text> --url <url>
                 [--max-iter <n>] [--target-score <f>]
                 [--consecutive-target <n>] [--regression-threshold <f>]
                 [--model <model>] [--viewport-width <px>] [--viewport-height <px>]
                 [--wait-ms <ms>]
```

| Arg/Flag | Default | Description |
|---|---|---|
| `<target-file>` | required | Source file to iterate on. |
| `--goal <text>` | required | What the UI should look/feel like. |
| `--url <url>` | required | URL to screenshot. |
| `--max-iter <n>` | 10 | Maximum iterations. |
| `--target-score <f>` | 9.0 | Score threshold (1-10) for early stopping. |
| `--consecutive-target <n>` | 2 | Consecutive target hits before stopping. |
| `--regression-threshold <f>` | 3.0 | Score drop from peak that triggers rollback. |
| `--model <model>` | auto | Vision model key from `roko.toml` (the global `--model`). |
| `--viewport-width <px>` | 1280 | Viewport width in pixels. |
| `--viewport-height <px>` | 720 | Viewport height in pixels. |
| `--wait-ms <ms>` | 2000 | HMR settle time in milliseconds. |

It exits 0 only when the score held at the target; 1 when the loop stopped short of it (the
iterations spent, a regression rolled back, the day's budget spent). `--json` prints the whole
result: the stop reason, the iterations with their scores, the best one and the run id. The
workspace `--workdir` or `--repo` names keeps the loop's checkpoints and cost records and holds a
relative target file; without either, the project the target file is in does.

---

## Benchmarks

### `roko bench demo`

Run a comparative benchmark: naive vs roko-optimized. Uses simulated data by default.

```
roko bench demo [--real] [--workdir <path>]
```

### `roko bench swe`

Run a native SWE-bench-style proxy batch.

```
roko bench swe [--dataset <path>] [--batch-size <n>] [--offset <n>]
               --agent-mode gold|empty|prediction-file|command
               [--predictions <path>] [--agent-command <cmd>]
               [--report <path>] [--export-predictions <path>]
               [--no-learning] [--keep-workdirs] [--workdir <path>]
```

| Flag | Default | Description |
|---|---|---|
| `--dataset <path>` | built-in smoke | Local JSONL dataset. |
| `--batch-size <n>` | 2 | Number of instances to run. |
| `--offset <n>` | 0 | Offset into the dataset. |
| `--agent-mode <mode>` | required | Agent adapter: `prediction-file` or `command` measure an agent; `gold` and `empty` are controls that check the harness and are never recorded as learning. |
| `--no-learning` | false | Disable episode, efficiency, and C-factor writes. |
| `--keep-workdirs` | false | Keep per-instance benchmark workdirs for debugging. |

---

## Environment variables

| Variable | Effect |
|---|---|
| `ROKO_TIMING=1` | Print elapsed time after command execution (same as `--timing`). |
| `ROKO_LOG_RAW=1` | Disable secret redaction in log output (debugging only). |
| `RUST_LOG=<directive>` | Override the tracing filter (e.g. `roko=debug`). |
| `NO_COLOR` | Disable ANSI colors when set and non-empty. |
| `CLICOLOR_FORCE` | Force ANSI colors when set and not `"0"`. |
| `CLICOLOR=0` | Disable ANSI colors. |
| `TERM=dumb` | Disable ANSI colors. |
| `NUNCHI_DASHBOARD_URL` | Override the dashboard URL for browser auth (`roko login`). |
| `PERPLEXITY_API_KEY` | Required for `roko research search` and Perplexity-backed research. |
| `GEMINI_API_KEY` | Required for Gemini-grounded research. |
| `PORT` | The port `roko serve` listens on when neither `--port` nor `--detach` is given, over `[server] port`; the port `roko worker` listens on when `--port` is not given. |
| `ROKO_WORKER_TOKEN` | The bearer token `roko worker`'s `POST /task` and `GET /status` need; off loopback the worker does not start without it (see [`roko worker`](#roko-worker)). |
| `GITHUB_TOKEN` | Required for `roko github status` remote sections. |
| `ROKO_AUDIT_HOME` | Root of the audit vault that runs write and `roko audit` reads (default `~/.roko/audit`; wins over `[audit] home`). |
| `ROKO_SHOWCASE_PASSPHRASE_HASH` | The showcase passphrase's Argon2id PHC string, which `roko serve` needs in showcase mode; `roko showcase passphrase` makes it. |
| `ROKO_EXTENSION_REGISTRY_PUBLISH_TOKEN` | Bearer token for `roko config plugins publish`. |
| `ROKO_EXTENSION_REGISTRY_SIGNING_KEY` | Ed25519 key for `roko config plugins publish`. |
| `ROKO_EXTENSION_REGISTRY_URL` | Registry base URL for plugin publish (fallback). |

---

## Config file locations and precedence

Roko uses a layered config system. Lower numbers override higher numbers:

1. **CLI flags** -- `--model`, `--role`, `--effort`, etc. (highest priority)
2. **Environment variables** -- the config loader's own, such as `ROKO_MODEL` (`[agent] default_model`) and
   `ROKO_EFFORT` (`[agent] default_effort`), and a key's `ROKO__SECTION__KEY` variable. `ROKO_ROLE` is not one:
   it stands in only for `--role` on the commands that take it
3. **Project config** -- `./roko.toml` (or path from `--config`)
4. **Global config** -- `~/.roko/config.toml`
5. **Built-in defaults** (lowest priority)

Config file path resolution:
- `--config <path>` -> use exactly that path
- Otherwise -> search upward from cwd for `roko.toml`
- If not found -> fall back to `~/.roko/config.toml`

Use `roko config path` to print the resolved paths, and `roko config show` to see the
merged effective config with per-field source tags.

**Version string:**

- `roko --version` prints the short version.
- `roko --long-version` prints: `<semver> (<rustc-version>, <target-triple>, git <short-hash>)`.

---

## Data directory layout

All runtime data lives under `.roko/` in the workspace root.

```
.roko/
+-- config.toml             # Optional project-level config override
+-- roko.log.<date>         # Tracing log, one file a day, the newest 14 kept
+-- episodes.jsonl          # Agent turn recording (EpisodeLogger)
+-- signals.jsonl           # Signal log (FileSubstrate; roko serve writes it, plan runs do not)
+-- notes/                  # Quick notes (roko note)
+-- state/
|   +-- graph/              # Graph engine checkpoints (resume state)
|   +-- status.json         # Lightweight runner status (<500 bytes)
+-- research/               # Research artifacts (.md files)
+-- learn/
|   +-- cascade-router.json # CascadeRouter persistence
|   +-- experiments.json    # Prompt experiment store
|   +-- efficiency.jsonl    # Per-turn efficiency events
|   +-- gate-thresholds.json # Adaptive gate thresholds (EMA per rung)
+-- neuro/
|   +-- knowledge.jsonl     # Durable knowledge store
|   +-- knowledge-confirmations.jsonl
+-- dreams/                 # Dream cycle reports
+-- cold/                   # Cold archived signals
+-- mesh/
|   +-- inbox/              # Incoming mesh sync deltas
|   +-- outbox/             # Outgoing mesh sync deltas
+-- agents/
|   +-- <name>/
|       +-- manifest.toml   # Agent manifest (roko agent create)
+-- daimon/
|   +-- affect.json         # Daimon affect state
+-- acp.log                 # ACP server log
+-- serve-tui.log           # TUI mode tracing log
+-- logs/
|   +-- tui.log             # The dashboard's own log (roko dashboard, plan run --tui)
+-- queue.toml              # Queue manifest (roko plan queue)
+-- screenshots/            # TUI tab captures (roko screenshot)
```

Plans live outside `.roko/`, in `plans/<slug>/` at the workspace root. A workspace used with
an older release may still have a `.roko/prd/` directory from the removed PRD pipeline; Roko
no longer creates or reads it, and leaves it on disk.

---

## In-progress changes

These items are actively being worked on and may change behavior in the next release:

| Item | Status | Notes |
|---|---|---|
| **`--json` flag expansion** | In progress | A command prints one JSON document under `--json`, or refuses the flag (exit 1, `json_unsupported`; see [Exit codes](#exit-codes)). Thirteen read-only views still print text, or nothing: `learn playbooks`, `learn sections`, `learn experiments list`, `knowledge custody list`, `knowledge dream journal`, `config show`, `config path`, `config providers list`, `config models list`, `config secrets list`, `explain`, `graph show` and `daemon status` (find-016fe2). |
| **`roko inject`** | Being wired | Signal injection CLI is defined but end-to-end delivery to running sessions is being wired for full reliability. Use the TUI `i` keybinding for interactive injection in the meantime. |
| **`roko new`** | Templates being fixed | Some scaffold templates generate outdated trait signatures. `gate`, `scorer`, and `domain` types work; others may need manual adjustment. |
| **Chain-related commands** | Deprecated | Chain tools and chain config commands are deprecated. The `roko-chain` crate's local state machines remain for testing, but production transport, persistence, authorization, indexing, and execution adapters are Phase 2+ work in the separate `daeji` repository. |

---

## Removed commands

The PRD pipeline was removed: plans are the only unit of work, and `roko run` is the one
entry point. `roko do`, `roko prd ...` and `roko develop` are unknown commands, as are the
deprecated aliases that outlived their release (the rows from `roko tune` to `roko replay --as-of`).
Use this table to migrate scripts and older docs:

| Removed | Replacement |
|---|---|
| `roko prd idea` / `list` / `status` / `draft new` / `draft edit` / `draft promote` / `draft list` / `plan` / `consolidate` | `roko run --plan "<prompt>"`, or `roko plan generate "<prompt>"` then `roko run plans/<slug>` |
| `roko do "<prompt>"` (alias `d`) | `roko run "<prompt>"` (same sizing); `roko do --plan` becomes `roko run --plan` |
| `roko develop "<prompt>"` (an error since 2026-09-04; now an unknown command) | `roko run --plan "<prompt>"` |
| `roko research enhance-prd <slug>` | `roko research enhance-plan <slug>` |
| `roko backlog list` / `mark-done` / `import` and `roko plan generate --from-backlog` (`tmp/backlog`, frozen since `work/items/` replaced it) | `python3 tools/work.py` (`list`, `close`); a plan from a spec with `roko plan generate --from-file <spec>` |
| `roko backlog audit [--fix-safe]` | `roko plan audit`, which changes no file. `--fix-safe` repaired only the frozen `tmp/backlog` index and has no replacement |
| HTTP `/api/prds`, `/api/prds/ideas`, `/api/prds/status`, `/api/prds/{slug}`, `/api/prds/{slug}/draft`, `/api/prds/{slug}/promote`, `/api/prds/{slug}/plan`, `/api/prd/consolidate`, `/api/prds/consolidate` | `POST /api/plans/generate {"prompt": "..."}` (takes `prompt` only; `slug` is rejected with 422) |
| `POST /api/research/enhance-prd/{slug}` | `roko research enhance-plan <slug>` (roko-serve has no research route) |
| Auto-plan on PRD publish (`[prd] auto_plan`) | None: plans come straight from a prompt |
| `[prd]` section of `roko.toml` | Dropped with a warning when an old `roko.toml` still has it |
| TUI F9 Atelier tab (PRD workshop) | F2 Plans. The tabs after it move up: F9 Learning, F10 Providers |
| ACP slash commands `/prd-idea`, `/prd-draft`, `/prd-list`, `/prd-status`, `/prd-plan`, `/prd-consolidate`, `/enhance-prd`, `/do`, `/develop` | `/run`, `/plan-generate`, `/plan-run`, `/enhance-plan` |
| Chat `/prd idea`, `/prd list` | None |
| `.roko/prd/` (`ideas.md`, `drafts/`, `published/`, `INDEX.md`) | Not created or read any more; existing data is left on disk |
| `roko tune routing\|gates\|budget\|model` | `roko config preset routing\|gates\|budget\|model` |
| `roko learn tune <subsystem>` | `roko learn inspect <subsystem>` |
| `roko layer-check` | `cargo run -p roko-layer-check` (what CI's Layer Check job runs) |
| `roko dev`, `roko up` | `roko serve` (start agents separately with `roko agent start`) |
| `roko plan run --engine legacy\|runner-v2\|graph` | `roko plan run` (the Graph engine is the only one) |
| `roko show --live` | `roko show --dashboard` |
| `roko replay --as-of <step>` | `roko replay --from-event <step>` |
| `roko config experiments model create` / `show` / `list` (model A/B experiments, which no dispatch path consulted, so an experiment never changed which model ran; find-2b05a1) | None. Prompt experiments (`roko learn experiments`) run on Graph tasks; `.roko/learn/model-experiments.json` is no longer read |
| `roko chat` | `roko` with no subcommand, on a terminal; `roko agent chat` to chat with one agent |
| `roko status --surfaces` | None: `roko --help` lists the commands, by group |
| `--role`, `--effort` and `--resume <session>` as global flags, on every command | `--role` and `--effort` on `roko run` and `roko research`, `--resume` on `roko research`; a plan run takes each task's role and effort from the plan and `[agent]` |
| `roko --headless` | `roko daemon start` |
| `roko plan run --approval` | `roko plan run --tui`. A plan with `[meta] approval = "per_task"` holds each verified task until it is approved or rejected in the dashboard, with `roko plan review`, or in the portal |
| `roko plan run --no-tui` | `roko plan run` (the live view is the default) |
| `roko plan run --screenshots` / `--screenshot-interval` / `--screenshot-dir` | `roko screenshot`, which captures the dashboard's tabs |
| `roko plan run --skip-preflight` / `--batch-size` | None |

---

## Troubleshooting

| Error pattern | What it means | Fix |
|---|---|---|
| `.roko/` or `roko.toml` not found | Workspace not initialized | `roko init` |
| `agent not found` / `unknown agent` | No agents registered | `roko agent list` to see what exists |
| `plan not found` / `no plans found` | No plan files in the directory | `roko plan list`, or write one with `roko plan generate` or `roko plan create` |
| `connection refused` / `connect error` | roko-serve is not running | `roko serve` in another terminal |
| Gate failures on every task | Config or code problem | `roko doctor` then check `.roko/learn/gate-thresholds.json` |
| Run interrupted, want to continue | Normal for long plans | `roko plan run plans/ --resume-plan` |
| Provider timeout / rate limit | Provider circuit breaker tripped | `roko config providers health` to check, wait and retry |
| `rejected its credentials` / `billing failure` | A login or billing failure holds the provider out of routing for 24 h | Log in again or fix the bill, then `roko config providers reset-health <provider>` |
| Unknown model slug | Model not configured | `roko config models list` to see available models |
| `unexpected argument '--engine'` | `--engine` is removed | Drop it: the Graph engine is the only one |

Run `roko doctor` for a comprehensive diagnostic that checks all prerequisites at once.

---

## Build requirements

Roko requires Rust 1.91 or later (needed for `alloy` dependencies). The green 2026-08-16
release checkpoint used rustc 1.96.1.

```bash
rustup update stable
cargo build --workspace
```

Pre-commit checks (CI will reject code that fails any of these):

```bash
cargo +nightly fmt --all                              # Format (nightly, matches CI)
cargo clippy --workspace --no-deps -- -D warnings     # Lint (must pass clean)
cargo test --workspace                                # Tests (must pass)
```

---

> **Verification**: This reference is derived from the `Cli` struct and all `*Cmd` enums in
> `crates/roko-cli/src/main.rs` (lines 337-3180+), cross-checked against `roko --help`,
> the v2 CLI reference at `docs/v2/CLI-REFERENCE.md`, and the CLAUDE.md CLI commands table.
> Depth files covering command categories are at `docs/v3/depth/28-CLI-*.md`.
