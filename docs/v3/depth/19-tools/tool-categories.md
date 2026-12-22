# Tool Categories

> Depth file for [19-TOOLS-PLUGINS](../../19-TOOLS-PLUGINS.md) -- the category and the permission
> flags every tool definition carries, and those of the tools roko ships.

---

## 1. Overview

Every `ToolDef` (`crates/roko-core/src/tool/def.rs`) carries a `category: ToolCategory`, which
says what the tool touches, and a `permission: ToolPermission`, the capabilities it needs. The
category describes; the permission flags decide. No runtime decision reads a tool's category:
what a role's agent may run follows from tool names and permission flags
([Tool Profiles](tool-profiles.md)). The category travels with the definition wherever it is
serialized, and `DynamicToolRegistry::by_category` (roko-std) filters by it, though no runtime
path calls that.

---

## 2. The Eight Categories

`ToolCategory` is `#[non_exhaustive]` and serializes in `snake_case`.

| Category | Serialized | What the tool touches |
|---|---|---|
| `Read` | `read` | Reads, globs or searches files without changing them |
| `Write` | `write` | Writes or edits files in the worktree |
| `Exec` | `exec` | Runs shell commands or subprocesses |
| `Git` | `git` | Git operations: branch, commit, merge |
| `Network` | `network` | Makes outbound network requests |
| `Meta` | `meta` | Task delegation, plan mode and the agent's todo list |
| `Notebook` | `notebook` | Edits notebook (`.ipynb`) cells |
| `Mcp` | `mcp` | Served by an MCP server |

No tool roko ships is in `Git`.

---

## 3. Permission Flags

`ToolPermission` holds five flags, each `true` when the tool needs that capability: `read`,
`write`, `exec`, `git` and `network`. Its named constructors:

| Constructor | Flags set |
|---|---|
| `read_only()` | `read` |
| `writes()` | `read`, `write` |
| `executes()` | `read`, `exec` |
| `writes_and_executes()` | `read`, `write`, `exec` |
| `git_ops()` | `read`, `write`, `exec`, `git` |
| `networked()` | `read`, `network` |
| `default()` | none |

`ToolPermission::satisfied_by` checks a tool's flags against a grant (`ToolPermissions`); a flag
the tool does not set is not checked, so a tool with no flags runs under any grant. The tool
policy checks every call against the tool loop's grant and, for a tool that is not one of
roko-std's sixteen, against the role's ([Tool Profiles, section 4](tool-profiles.md#4-the-tool-policy)).

---

## 4. The Tools roko Ships

| Tools | Category | Permission |
|---|---|---|
| `read_file`, `glob`, `grep`, `ls` | `Read` | `read_only()` |
| `write_file`, `edit_file`, `multi_edit`, `apply_patch` | `Write` | `writes()` |
| `notebook_edit` | `Notebook` | `writes()` |
| `bash`, `run_tests` | `Exec` | `executes()` |
| `web_fetch`, `web_search` | `Network` | `networked()` |
| `task` | `Meta` | `writes()` |
| `todo_write`, `exit_plan_mode` | `Meta` | `default()`: they change only the agent's own state |
| The 19 `github.*` tools (roko-mcp-github's) | `Mcp` | `read` and `network`; a tool that changes GitHub `write` too |
| An MCP server's tools | `Mcp` | `read`; `write` unless the server marks the tool read-only; `network` unless it marks it closed-world |
| A plugin's declarative tools | `Exec` | `exec` alone |
| The 17 `chain.*` tools (`--features chain`) | `Network` | `networked()` |

The sixteen local tools are in `crates/roko-std/src/tool/builtin/` and the `github.*`
definitions in its `github.rs`. An MCP server's tools become definitions in
`crates/roko-agent/src/mcp/to_tool_def.rs`, a plugin's declarative tools in
`declarative_to_tool_def` (`crates/roko-cli/src/runner/extension_loader.rs`), and the chain
tools are in `crates/roko-chain/src/tools.rs`.

---

## 5. Tool Names

The local tools have `snake_case` names (`read_file`, `run_tests`). The rest are namespaced
`<namespace>.<tool>`: `github.get_pr`; an MCP server's tool under its server's name; a plugin's
under the plugin's name, unless its manifest already names it with a dot; `chain.transfer`. Role
profiles, a task's `allowed_tools` and `denied_tools`, and `[agent.roles.<role>] tools` all use
these names, and a domain profile owns tools by a name prefix (`chain.`).
