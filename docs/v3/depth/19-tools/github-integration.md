# 19 -- GitHub Integration

> **Parent:** [19-TOOLS-PLUGINS.md](../../19-TOOLS-PLUGINS.md)
> **Code:** `crates/roko-cli/src/commands/github.rs` (`roko github status`),
> `crates/roko-cli/src/github_ops.rs` and `github_ops_impl.rs` (the `GitHubOps` adapters),
> `crates/roko-cli/src/graph_execution/failure_issues.rs` (issues for failed tasks),
> `crates/roko-serve/src/routes/webhooks.rs` and `crates/roko-serve/src/events.rs` (webhooks),
> `crates/roko-mcp-github/` (the MCP server), `crates/roko-core/src/config/serve.rs` (`GitHubConfig`)
> **See also:** [mcp-github.md](mcp-github.md) (the MCP tool catalog),
> [28-CLI](../../28-CLI.md#roko-github-status), [26-HTTP-API](../../26-HTTP-API.md#837-webhooks)

---

## 1. What roko does with GitHub

roko meets GitHub in four places, each with its own credential and code:

| Where | What it does | Credential |
|---|---|---|
| `roko github status` | Reports the `[github]` config, whether the token works, roko's open pull requests with their CI state, and open task-failure issues. Read-only | `GITHUB_TOKEN` |
| Plan runs | File one issue per task a run leaves failed, when `[github] auto_pr = true`. Nothing else: a plan run pushes no branch and opens, comments on or merges no pull request | `GITHUB_TOKEN` |
| Agents | The `roko-mcp-github` MCP server gives an agent pull-request, issue, label, file, search, commit, branch and status tools | `GITHUB_TOKEN`, passed in the server's `env` |
| `roko serve` | `POST /webhooks/github` turns verified deliveries into signals, which subscriptions and triggers act on | `[webhooks.github] secret` |

Repository CI is separate: `.github/workflows/plan-validate.yml` checks the tracked plans (section 8).

---

## 2. Credentials

Create a token with only the repository permissions the operations you enable need, and give it to roko through
the environment, never in `roko.toml` or a committed `.mcp.json`:

```bash
export GITHUB_TOKEN="github-token-placeholder"
```

`roko github status`, the issue filer and `roko-mcp-github` read `GITHUB_TOKEN` only; none of them falls back to
`GH_TOKEN`. `roko-mcp-github` reads it when a tool is called, not at startup, so `initialize` and `tools/list`
work without it; a call then fails with `GITHUB_TOKEN is not set` or `GITHUB_TOKEN is set but empty`.

An MCP server does not inherit roko's credentials: roko removes credential-like names, `GITHUB_TOKEN` among them,
from a server's environment, so the server sees the token only through its `env` entry (section 5).

The webhook secret is a config value, `[webhooks.github] secret`. roko refuses a literal secret in `roko.toml`:
give a `${VAR}` reference, or set `ROKO__WEBHOOKS__GITHUB__SECRET` in `.roko/.env`.

```toml
[webhooks.github]
secret = "${GITHUB_WEBHOOK_SECRET}"
```

A `${VAR}` reference whose variable is unset fails every config load in that workspace, with
`webhooks.github.secret: ${GITHUB_WEBHOOK_SECRET} is not set; set GITHUB_WEBHOOK_SECRET, for example in .roko/.env`.

---

## 3. The `[github]` section

```toml
[github]
owner = "my-org"
repo = "my-repo"
default_branch = "main"
auto_pr = false
merge_method = "squash"       # merge | squash | rebase
label_prefix = "roko/"
```

| Key | Default | Read by |
|---|---|---|
| `owner`, `repo` | none | `roko github status`, the issue filer, webhook graduation (a delivery from another repository is not graduated) |
| `default_branch` | `"main"` | `GitHubOps::open_pr`'s base branch |
| `auto_pr` | `false` | Turns on the issue filer (section 4) |
| `merge_method` | `"squash"` | `GitHubOps::merge_pr`, which nothing calls yet |
| `label_prefix` | `"roko/"` | The task-failure label (`<prefix>task-failure`) and the plan label webhooks graduate (`<prefix>plan`) |

The section takes no other keys (`deny_unknown_fields`), and its values are not `${VAR}`-expanded: set a value
from the environment with `ROKO__GITHUB__<KEY>`. `auto_update_prs`, `sync_interval_hours` and
`cleanup_merged_branches` were removed because nothing read them; a `roko.toml` that still sets one loads, and
`roko config validate` names the key as removed.

---

## 4. What a plan run does on GitHub

### 4.1 Branches

Every branch a plan run makes is local:

| Branch | Built by | What it holds |
|---|---|---|
| `roko/attempt/attempt-<hash>` | `format_attempt_branch_name` (`crates/roko-cli/src/orchestrator/worktree/mod.rs`) | One task attempt's worktree (`[runner] worktree_per_task`, on by default) |
| `roko/plan/<plan-id>` | `format_branch_name` (same file) | A plan's delivered work |
| `roko/work/<slug>` | `crates/roko-cli/src/graph_execution/batch.rs` | The run's batch branch, named from its plans (`-2` to `-99` on a clash); `roko/batch/<run-id>` for runs from before gap-b67fdd |

`--promote` merges the batch into a local target branch and tags `roko/run/<run-id>`; nothing pushes. The delivery
service has a publish step (`git push --porcelain origin <merge>:refs/heads/<branch>`, prompts off, no token in the
arguments), and both production deliveries run with it off (`publish: false`).

### 4.2 Issues for failed tasks

With `auto_pr = true`, `owner` and `repo` set and a non-empty `GITHUB_TOKEN`, the run's `GitHubOps` is the live
adapter, and each task a plan's run leaves failed gets one issue:

- titled `Task <task> failed in plan <plan>`, labelled `<label_prefix>task-failure` (`roko/task-failure` by default);
- quoting the plan, run, task and title, then the error, scrubbed of known secrets and key-shaped strings and cut to
  2,000 characters.

A run that was interrupted or cancelled files none. A failed GitHub call is logged (`could not file a GitHub issue
for a failed task`) and changes nothing about the run's result. The issue numbers are not recorded, so a task that
fails again in a later run gets another issue, and none is closed when its task passes.

With `auto_pr` on but something missing, the run logs `[github] auto_pr is on, but GitHub automation is off` with
the reason (`github.owner is not configured`, `github.repo is not configured`, `GITHUB_TOKEN is not set`,
`GITHUB_TOKEN is set but empty`). Without `-v` that line goes only to `.roko/roko.log`.

### 4.3 What is not built

`GitHubOps` (`crates/roko-cli/src/github_ops.rs`) also has `create_plan_branch`, `open_pr` (a draft against
`default_branch`), `check_ci_status`, `merge_pr`, `close_issue` and `comment_pr`. Only `create_task_issue` has a
production caller, so a plan run does not:

- push `roko/plan/<plan-id>` or open a draft pull request;
- comment on a pull request per task or plan;
- close a task-failure issue once its task passes;
- poll CI or merge with `merge_method`.

gap-cd51b7 tracks these steps. The cloud worker (`roko worker`) is the one place roko pushes: it pushes
`impl/<plan>` and opens a pull request through `github.create_pr`. Its GitHub token (the task's `github_token`,
or else the worker's own `ROKO_WORKER_GITHUB_TOKEN`; never `GITHUB_TOKEN`) reaches git only in the
environment of the clone and the push, as an `http.extraheader` for the repository's host: no git argument and no
file holds it, and the clone's `origin` is the plain URL. The push goes to the job's repository URL from a bare
repository roko makes outside the clone (`PushRepository`), whose git commands read no system or global config, so
no hook, proxy, URL rewrite or credential helper the agent could set in the clone reaches the push that carries the
token. The `roko-mcp-github` server the pull request is opened through gets the same token as its `GITHUB_TOKEN`, in
its environment only; it inherits no credential of the worker's (`crates/roko-cli/src/worker/cloud.rs`).

---

## 5. MCP: GitHub tools for agents

`roko-mcp-github` (`crates/roko-mcp-github`) is a stdio MCP server: newline-delimited JSON-RPC, a binary of the
default workspace build (not in the release archives). roko reads MCP servers from a JSON file of this shape:

```json
{
  "servers": [
    {
      "name": "github",
      "transport": "stdio",
      "command": "roko-mcp-github",
      "args": [],
      "env": { "GITHUB_TOKEN": "${GITHUB_TOKEN}" },
      "tier": "standard"
    }
  ]
}
```

- The file lists `servers`, the one shape roko's tool loops read. A Claude CLI run gets the same servers in Claude
  Code's own shape (`mcpServers`), in a file written for the run and removed with it (`McpConfig::to_claude_mcp_servers`),
  with `${NAME}` placeholders left for Claude Code to expand and `untrusted` servers left out. A file already in
  Claude Code's shape is passed to a Claude CLI run as it is, and roko's tool loops read it as no servers.
- `name` must be non-empty, without a `.`, and unique; each tool is exposed as `<name>.<tool>`.
- A whole-value `${NAME}` in `env` is expanded when the server starts (an unset one becomes empty).
- `tier` (`untrusted`, `sandboxed` (the default), `standard`, `trusted`, `kernel`) bounds what roko's own tool
  loops may call on the server, by what each tool's MCP annotations say it does: a tool that may write
  (`readOnlyHint` not true, or `destructiveHint` true) or reaches the open world (`openWorldHint` not false), and
  any tool that sends no annotations, needs `standard` or higher, and an `untrusted` server may not even read
  (`McpHandlerResolver`, [12-SAFETY.md §3.2](../../12-SAFETY.md)). Every roko-mcp-github tool reaches GitHub, so a
  `sandboxed` server may call none of them, not even `get_pr`; the example's `standard` lets them read, create pull
  requests, issues, labels and branches, comment, merge and close. A Claude CLI run calls the servers itself: it gets
  no `untrusted` one, and the other tiers do not reach its calls.
- The server ignores its arguments.

Where each consumer looks for the file:

| Consumer | Looks in |
|---|---|
| Plan runs' API tool loops | `[agent] mcp_config` only |
| Claude CLI agents, serve agent templates, ACP | `[agent] mcp_config`, else the workdir's own `.mcp.json` (no parent directory, no home directory). The Claude CLI gets it in its own shape (`--mcp-config`, `--strict-mcp-config`); `roko agent chat`'s streaming turn passes the file as it is (bug-ca30d6) |
| `roko doctor` | `[agent] mcp_config`, else `.mcp.json` walking up from the working directory, then `~/.mcp.json` |
| `roko config mcp list/test` | `.roko/mcp.json`, `~/.claude/mcp-config.json`, `.mcp.json` walking up, then `~/.mcp.json` |

The server's 19 tools: nine reads (`github.list_prs`, `get_pr`, `list_issues`, `get_file`, `search_code`,
`list_commits`, `get_branch`, `compare_branches`, `get_actions_status`), eight writes (`create_pr`, `comment_pr`,
`review_pr`, `create_issue`, `comment_issue`, `add_labels`, `create_label`, `create_branch`) and two destructive
ones (`merge_pr`, `close_issue`); [mcp-github.md](mcp-github.md) lists them with their arguments. roko-std carries
the same 19 definitions; a provider tool loop drops a definition that has no running server behind it rather than
advertise a tool it cannot run. `get_actions_status` folds a ref's check runs (GitHub Actions) and commit statuses
into one state, the CI state `roko github status` shows too.

`roko config mcp test github` starts the server and runs `initialize` and `tools/list`; it passes without a token.

---

## 6. Webhooks

`POST /webhooks/github` is mounted when `[serve] public_routes` includes `webhooks` (the default), with a 1 MiB body
limit. It checks, in order:

| Condition | Answer |
|---|---|
| `[webhooks.github] secret` is empty | 500, `github webhook secret is not configured` |
| No `X-Hub-Signature-256` header | 401, `missing X-Hub-Signature-256 header` |
| The HMAC-SHA256 of the raw body does not match | 401, `invalid github webhook signature` |
| No `X-GitHub-Event` header | 400 |
| The body is not JSON | 400 |
| An event roko does not map (`ping`, `check_run`, a `pull_request` action other than `opened` or `closed`, ...) | 400, `unsupported github event: <event>` |
| Otherwise | 200: the delivery is persisted as a signal (provenance `github:webhook`) and published on the server's event bus |

The signal kinds (`crates/roko-core/src/signal_kinds.rs`):

| GitHub event | Signal kind |
|---|---|
| `push` | `github:push` |
| `pull_request` | `github:pull_request:opened`, `:merged` or `:closed`; a merged pull request whose head starts with `plan/` gives `plan.approved` |
| `pull_request_review` | `github:pull_request_review` |
| `issues` | `github:issues:opened`, `:closed`, `:reopened`, `:labeled` or `:assigned` |
| `issue_comment` (created) | `github:issue_comment:created` |
| `check_suite` | `github:check_suite:completed`, or `github:check_suite` for other actions |
| `workflow_run` | `github:workflow_run` |
| `deployment`, `deployment_status` | `github:deployment`, `github:deployment_status:<state>` |

A subscriber in `roko serve` (`crates/roko-serve/src/events.rs`) graduates some verified deliveries into plan
signals. It takes only signals from `github:webhook`, whose `repository.full_name` matches `[github] owner/repo`
when those are set:

| Graduated kind | When |
|---|---|
| `github:plan:execution_requested` | An issue opened with, or labelled with, exactly `<label_prefix>plan`, whose body names a plan (`plan: <id>`) |
| `github:plan:replan_requested` | A review submitted with changes requested on a pull request whose head is `roko/plan/<id>` |
| `github:ci:failed` | A completed check suite with conclusion `failure` on `roko/plan/<id>` |

A plan id is 1 to 128 ASCII letters, digits, `-` and `_`, starting and ending with a letter or digit.

None of these runs a plan. `execution_requested` logs and puts a "plan started" event on the dashboard;
`replan_requested` and `ci_failed` only log. After that, every signal goes through subscription matching, which
dispatches agent templates, and trigger bindings in `.roko/triggers/` can match it too
([15-TRIGGERS](../../15-TRIGGERS.md)). The HTTP handler itself never runs an agent or a plan.

---

## 7. Subscriptions

A subscription runs an agent template when a signal kind matches (`[[subscriptions]]` in `roko.toml`, or a file
under `.roko/subscriptions/`):

```toml
[[subscriptions]]
template = "pr-reviewer"
trigger = "github:pull_request:opened"
concurrency_limit = 2
cooldown_secs = 60
enabled = true

[subscriptions.filter]
repo = ["my-org/my-repo"]
branch = ["^main$", "^release/"]
```

| Key | Default |
|---|---|
| `template` | required |
| `trigger` | required: a glob over the signal kind, where `*` crosses `:` |
| `trigger_config` | none |
| `concurrency_limit` | 1 |
| `cooldown_secs` | 0 |
| `debounce_ms` | 0 |
| `enabled` | true |

`[subscriptions.filter]` takes `repo`, `branch`, `path`, `label` and `author`, each a string or a list. The
`branch` patterns are unanchored regular expressions, not globs, and the candidates include the repository's
default branch, so `branch = ["main"]` matches almost every event; anchor them (`^main$`).

---

## 8. CI plan validation

`.github/workflows/plan-validate.yml` runs on pull requests and on pushes to `main` that change a `tasks.toml`,
`plans/INDEX.md`, the workflow itself or the plan-validation code. It builds `roko-cli` without provider
credentials, then validates every tracked `tasks.toml` outside a `fixtures/` directory and `plans/archive/`, and
checks the generated plans index:

```bash
target/debug/roko plan validate <plan-dir>        # once per tracked plan
target/debug/roko plan index --check --workdir .
```

An invalid plan or a stale index fails the job; nothing in it is `continue-on-error`.

---

## 9. Troubleshooting

- **`roko github status` says `GITHUB_TOKEN is not set`**: export a non-empty token. Without one the command still
  reports the local config and exits 0, with the remote sections `skipped`.
- **GitHub answers 401 or 403**: check the token's permissions and the repository owner.
- **A failed task opened no issue**: check `auto_pr = true`, `[github] owner` and `repo`, and `GITHUB_TOKEN`; the
  run's `[github] auto_pr is on, but GitHub automation is off` line says which is missing.
- **An agent has no GitHub tools**: check that the MCP file the agent's provider reads (section 5) uses the
  `servers` shape and passes `GITHUB_TOKEN` in `env`, and that `roko-mcp-github` is on `PATH`; run
  `roko config mcp test github`. `roko doctor` does not check GitHub. Of each MCP server in the config it reads, it
  checks that the command is on its allowlist, which has `roko-mcp-github`, and on `PATH`, and it warns about
  credential-like `env` keys, the `GITHUB_TOKEN` entry among them.
- **A webhook gets 500**: `[webhooks.github] secret` is empty. **401**: the secret differs from the one GitHub
  signs with. **400**: an event roko does not map, such as `ping` or `check_run`; subscribe the hook to
  `check_suite`, not `check_run`, for CI events.
- **A plan is missing from GitHub**: plan runs push no branches and open no pull requests (section 4.3).
