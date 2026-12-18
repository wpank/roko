# Built-in Tools

> Depth file for [19-TOOLS-PLUGINS](../../19-TOOLS-PLUGINS.md) -- the 16 local
> tools and 19 GitHub MCP tools shipped with `roko-std`.

---

## 1. Overview

Roko ships 35 builtin tool definitions by default: 16 local executables and
19 GitHub MCP catalog entries. With the `chain` cargo feature, 17 chain-domain
placeholder tools bring the total to 52. The 17 chain tools are feature-gated
and typed placeholders -- the chain domain is a separate plugin, not part of
the core framework.

**Note:** The original v1 specification described 423+ chain domain tools
inline. Those 17 retained chain placeholders are now opt-in behind the `chain`
feature flag. The core tool catalog is domain-agnostic.

---

## 2. The 16 Local Tools

Defined in `crates/roko-std/src/tool/builtin/`. Registration order follows
`roko_core::tool::aliases::ALIASES`.

| # | Name | Category | Permission flags | Description |
|---|---|---|---|---|
| 1 | `read_file` | `Read` | `read` | Read a file's text, or the lines an `offset` and `limit` select |
| 2 | `write_file` | `Write` | `read`, `write` | Write content to a file, creating it or replacing its contents |
| 3 | `edit_file` | `Write` | `read`, `write` | Replace exact string matches in a file |
| 4 | `multi_edit` | `Write` | `read`, `write` | Apply several exact-string replacements to one file atomically |
| 5 | `glob` | `Read` | `read` | Find files matching a glob pattern |
| 6 | `grep` | `Read` | `read` | Search file contents with a regular expression (the `regex` crate) |
| 7 | `bash` | `Exec` | `read`, `exec` | Run a shell command (`bash -c`) and return its output |
| 8 | `ls` | `Read` | `read` | List directory contents |
| 9 | `web_fetch` | `Network` | `read`, `network` | Fetch a URL, subject to the safety policy's domain allowlist |
| 10 | `web_search` | `Network` | `read`, `network` | Query a configured web search provider |
| 11 | `notebook_edit` | `Notebook` | `read`, `write` | Edit, insert or delete a Jupyter notebook cell |
| 12 | `todo_write` | `Meta` | none | Manage the agent's todo list |
| 13 | `task` | `Meta` | `read`, `write` | Launch a sub-agent for a focused task and return its result |
| 14 | `exit_plan_mode` | `Meta` | none | Leave plan mode and submit the drafted plan for approval |
| 15 | `apply_patch` | `Write` | `read`, `write` | Apply a unified diff (or a `*** Begin Patch` envelope) to one existing file |
| 16 | `run_tests` | `Exec` | `read`, `exec` | Run the project's tests, or with `"build": "checks"` the task's own verify steps |

The category says what a tool touches; the permission flags are what the tool policy checks
([Tool Categories](tool-categories.md)).

Each module (`crates/roko-std/src/tool/builtin/<name>.rs`) exports:

- `pub const NAME: &str` -- canonical `snake_case` name
- `pub const DESCRIPTION: &str` -- LLM-facing help text
- `pub fn tool_def() -> ToolDef` -- full definition constructor

---

## 3. Tool Details

### File I/O (6 tools)

**`read_file`** -- reads a UTF-8 file from the worktree and returns its text as
it is, or the lines that `offset` (0-based) and `limit` select. Used in the
SENSE step when an agent needs to understand existing code.

**`write_file`** -- creates a file or replaces its contents.

**`edit_file`** -- exact string replacement. The `old_string` must be unique
or `replace_all` must be set. Preferred over `write_file` for targeted
modifications (smaller token cost, clearer intent).

**`multi_edit`** -- batched `edit_file` for one file: applies several
replacements to it atomically in one call. Reduces round-trips.

**`notebook_edit`** -- replaces, inserts, or deletes a cell in an `.ipynb` file.
Handles the JSON structure of Jupyter notebooks transparently.

**`apply_patch`** -- applies a patch to one existing file: a unified diff, or a
`*** Begin Patch` envelope with one `*** Update File:` section. New files are
made with `write_file`.

### Search (3 tools)

**`glob`** -- fast file pattern matching. Patterns like `**/*.rs`. Returns
paths relative to the worktree, most recently modified first.

**`grep`** -- content search, line by line, with a regular expression (Rust
`regex` syntax; a pattern that is no valid regular expression is matched as
literal text). `path` narrows it to a subdirectory and `include` to the files
a glob matches: by file name (`*.rs`), or by path from the worktree root when
the glob has a `/` (`src/**/*.rs`). Output modes: `content`,
`files_with_matches`, `count`. The primary codebase exploration tool.

**`ls`** -- lists files and directories at a path. Quick exploration before
deeper investigation with `glob` or `grep`.

### Execution (2 tools)

**`bash`** -- runs a shell command with `bash -c` in the worktree root, after
the shell policy (`check_shell_command`) admits it. Each call starts fresh:
neither the working directory nor shell state carries over. Used for builds,
git, and system interaction.

**`run_tests`** -- runs the project's tests, or a filtered subset, with the
runner `build` names (`cargo`, `npm`, `node`, `go`, `pytest`, `unittest`,
`forge`, `make`) or, without it, the one the checkout's root fits. With
`build` set to `checks` it runs the task's own verify steps instead, stopping
at the first that fails.

### Network (2 tools)

**`web_fetch`** -- HTTP GET for web resources, subject to the safety policy's
domain allowlist. Used by research agents: the implementer's role profile
denies both network tools.

**`web_search`** -- web search via configured provider. Returns titles,
snippets, and URLs.

### Meta (3 tools)

**`todo_write`** -- creates and manages todo items within a session.

**`task`** -- spawns a sub-agent with a specific prompt and returns the
result. Used for task delegation in multi-agent orchestration.

**`exit_plan_mode`** -- signals plan completion and requests user approval.

---

## 4. The 19 GitHub MCP Tools

Defined in `crates/roko-std/src/tool/builtin/github.rs`. All carry
`ToolSource::Mcp { server: "roko-mcp-github" }` and `ToolCategory::Mcp`.

**Read-only (9 tools):**

| Name | Description |
|---|---|
| `github.list_prs` | List pull requests with filters |
| `github.get_pr` | Get pull request details |
| `github.list_issues` | List issues with filters |
| `github.get_file` | Get file contents from a repository |
| `github.search_code` | Search code across repositories |
| `github.list_commits` | List commits on a branch |
| `github.get_branch` | Get branch details |
| `github.compare_branches` | Compare two branches |
| `github.get_actions_status` | Get CI/CD workflow status |

**Write (10 tools):**

| Name | Description |
|---|---|
| `github.create_pr` | Create a pull request |
| `github.comment_pr` | Comment on a pull request |
| `github.review_pr` | Submit a PR review |
| `github.merge_pr` | Merge a pull request |
| `github.create_issue` | Create an issue |
| `github.comment_issue` | Comment on an issue |
| `github.close_issue` | Close an issue |
| `github.add_labels` | Add labels to an issue or PR |
| `github.create_label` | Create a repository label |
| `github.create_branch` | Create a branch |

---

## 5. Chain Domain Tools (Feature-Gated)

The `chain` cargo feature adds 17 chain-domain placeholder tools from
`roko-chain`. These are typed placeholders covering optional on-chain
operations. The chain domain is a domain plugin -- not part of the core
framework. The original v1 specification described 423+ DeFi tools across
17 chain categories; these have been consolidated into typed placeholders
that fail closed when the chain feature is not enabled.

---

## 6. Registration

Tools are registered via `LazyLock` in `builtin/mod.rs`:

```rust
pub static ROKO_BUILTIN_TOOLS: LazyLock<Vec<ToolDef>> = LazyLock::new(|| {
    // 16 local tools + 19 GitHub MCP tools
    // (+ 17 chain tools when feature = "chain")
});

#[cfg(not(feature = "chain"))]
pub const TOOL_COUNT: usize = 35;

#[cfg(feature = "chain")]
pub const TOOL_COUNT: usize = 52;
```

---

## 7. Module Structure

```
crates/roko-std/src/tool/
  mod.rs              -- module structure, re-exports
  builtin/
    mod.rs            -- tool definitions + LazyLock registration
    <tool>.rs         -- one module per local tool (task's is task_agent.rs)
    github.rs         -- 19 GitHub MCP tool definitions
    sandbox.rs        -- path sandboxing for the file tools; check_shell_command
    sandbox/shell.rs  -- the shell-command policy check_shell_command applies
    task_checks.rs    -- run_tests' "checks" mode
    checkout_state.rs, checkout_tree.rs, child_group.rs -- helpers for the tools
  registry.rs         -- StaticToolRegistry, DynamicToolRegistry, validate_tool_catalog
  handlers.rs         -- handler dispatch
  sandbox_config.rs   -- SandboxConfig per tier
  expand_pointer.rs   -- the expand_pointer meta-tool for stored large results
  mock_dispatcher.rs  -- MockToolDispatcher for testing
```

---

## 8. Key Tests

- `builtin_count_matches` -- `ROKO_BUILTIN_TOOLS.len() == TOOL_COUNT`
- `no_duplicate_names` -- all tool names are unique
- `github_tool_catalog_entries` -- all 19 GitHub MCP tools present
- `for_role_implementer_is_nonempty` and `for_role_auditor_is_read_only_subset` --
  `ToolRegistry::for_role`'s permission filter. No runtime path calls `for_role`;
  what a role may run is the tool policy's call ([Tool Profiles](tool-profiles.md))

---

*Derived from: v1/18-tools/01-builtin-tools.md. Chain-domain tools (423+) removed
from inline documentation; 17 retained as feature-gated placeholders.*
