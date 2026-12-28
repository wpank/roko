# 19 -- Tools and Plugins

> The tool architecture, builtin catalog, plugin ecosystem, MCP integration, and
> event source/feedback machinery. Tools are the bridge between reasoning and action:
> typed, described, trust-tiered functions that an agent invokes during the ACT step
> of the cognitive loop. Plugins extend the tool surface without forking core code.

> **Implementation status:** COMPLETE against the E32 manifest (8/8). 35 builtin tool
> definitions ship by default (16 local executables + 19 GitHub MCP). Signed semantic-version
> dependency graphs, range-aware relay/CLI graph validation, strict admission, kernel
> confinement, verified registry install/publish, fail-fast required-extension startup,
> Claude CLI MCP (roko's servers in Claude Code's shape), the per-call MCP endpoint for
> Cursor and Hermes, and MCP servers held to their tiers in roko's own tool loops are live.
> WASM hooks are not: publishing and installing a package still validate the bounded
> no-import typed ABI of its declared hooks (`validate_wasm_abi` in
> `crates/roko-plugin/src/registry.rs`), but the runtime that executed them was removed
> with Runner-v2. `WasmExtension::load` (`crates/roko-cli/src/runner/extension_loader.rs`)
> always fails, so WASM extensions are skipped and no hook runs (section 7).
> A plan run registers each plugin's declarative tools in roko-std's `DynamicToolRegistry`
> beside the built-ins and runs each through its own handler under OS confinement
> (section 5.3). Component-model Store/Bus hostcalls, OpenClaw/legacy one-shot parity, and
> optional chain handlers remain open product work.

**Depends on**: [01-SIGNAL](01-SIGNAL.md) (Signal types),
[02-CELL](02-CELL.md) (Cell execution model),
[05-AGENT](05-AGENT.md) (agent dispatch, provider adapters),
[12-SAFETY](12-SAFETY.md) (trust-origin lattice, sandbox tiers, immune Graph)

---

## 1. Overview

Every capability in Roko is mediated by **tools** -- typed, described, trust-tiered functions
that an agent can invoke during the ACT step of the universal cognitive loop. Tools are the
bridge between the agent's reasoning (LLM output) and the external world (filesystems, shells,
APIs, memory stores).

The tool architecture rests on four principles:

1. **Static declaration** -- each of roko-std's tools is a module whose `tool_def()` builds its
   `ToolDef`: name, description, category, permission flags, parameter schema, timeout,
   concurrency, idempotence and source provenance.
2. **Permission flags decide, categories describe** -- a tool's `ToolPermission` names the
   capabilities it needs (`read`, `write`, `exec`, `git`, `network`), and each call is checked
   against what it is granted. Its `ToolCategory` says what it touches and decides nothing
   ([Tool Categories](depth/19-tools/tool-categories.md)).
3. **One tool policy per call** -- nothing loads a subset of tools for a role. An agent is
   offered its run's catalog less the tools its contract forbids, and roko-agent's
   `EffectiveToolPolicy` decides each call from the role's contract, the task's `allowed_tools`
   and `denied_tools`, `[agent.roles.<role>] tools` and the capabilities the tool needs
   ([Tool Profiles](depth/19-tools/tool-profiles.md)).
4. **Dynamic extensibility** -- plugin-declared tools merge into roko-std's
   `DynamicToolRegistry` at runtime and MCP tools are discovered from their servers. A call to
   one of them meets the same tool policy and safety layer as a call to a built-in tool.

### 1.1 Tools in the Processing Loop

Tools operate at the ACT step (step 5) of the nine-step cognitive loop:

```
1. SENSE        -> Substrate.query()       What is happening?
2. ASSESS       -> Scorer.score()          How relevant/important?
3. ATTEND       -> Router.select()         What matters most?
4. COMPOSE      -> Composer.compose()      Build context under budget
5. ACT          -> Agent.execute()         <- TOOLS INVOKED HERE
6. VERIFY       -> Gate.verify()           Did it work?
7. PERSIST      -> Substrate.put()         Store output with lineage
8. ADAPT        -> Policy.decide()         What patterns emerged?
9. META-COGNIZE -> Daimon.assess()         Am I doing this well?
```

A tool's result goes back to the model within its turn. The VERIFY step is the task's checks
([07-GATES](07-GATES.md)), which look at what the turn changed: the agent acts via tools, the
checks verify, and the policies adapt.

### 1.2 Tool Audit Methodology

Tool surface reduction follows the SkillReducer methodology (Gao et al. 2026, arXiv:2603.29919), which compresses agent skills rather than pruning tools: routing descriptions 48% shorter and skill bodies 39% shorter through progressive disclosure, with functional quality kept or improved for 86% of 600 skills (§IV, §V). Pruning whole tools is Roko's extension of that idea.
Roko prunes what a model is offered, not what is registered. An agent of roko's own tool loop
gets its run's catalog less the tools its contract forbids or leaves out of its allowlist,
capped at the model's tool ceiling (`tool_registry_for_options`,
`crates/roko-agent/src/provider/openai_compat.rs`); a CLI agent gets the same narrowing as
its CLI's own tool flags. `validate_tool_catalog()` audits a registry statically for unhandled
tools, duplicate names, missing handlers and deprecated entries.

---

## 2. The ToolDef Pattern

Every tool in Roko is defined via a `ToolDef` struct. `ToolDef` is the canonical declaration
format -- it describes the tool's name, description, parameter schema, category, permission
flags, limits and source provenance. It does not hold the handler that runs the tool.

### 2.1 Core ToolDef Struct

```rust
// crates/roko-core/src/tool/def.rs
pub struct ToolDef {
    /// Canonical name: `snake_case` for roko-std's tools ("read_file", "bash"),
    /// `<namespace>.<tool>` for the rest ("github.create_pr").
    pub name: String,
    /// LLM-facing description: when to call, what it returns, what it does NOT do.
    pub description: String,
    /// JSON Schema for the input arguments.
    pub parameters: ToolSchema,
    /// What the tool touches. No runtime decision reads it.
    pub category: ToolCategory,
    /// The capabilities the tool needs: read, write, exec, git, network.
    pub permission: ToolPermission,
    /// Wall-clock limit before the dispatcher cancels the call.
    pub timeout_ms: u64,
    /// Whether the call may run beside others in the same turn (Serial or Parallel).
    pub concurrency: ToolConcurrency,
    /// Whether a second identical call has no further effect.
    pub idempotent: bool,
    /// Provenance: Builtin, Mcp, WebSearch, Retrieval or Plugin.
    pub source: ToolSource,
    /// Source-specific data, such as an MCP tool's annotations.
    pub metadata: Option<serde_json::Value>,
}
```

### 2.2 ToolPermission Flags

```rust
pub struct ToolPermission {
    pub read: bool,     // reads files or data
    pub write: bool,    // writes files or changes state
    pub exec: bool,     // runs processes
    pub git: bool,      // git operations
    pub network: bool,  // outbound network requests
}
```

A tool sets the flags it needs; `ToolPermission::satisfied_by` checks them against a grant
(`ToolPermissions`), and a flag the tool does not set is not checked. Named constructors:

| Constructor | Flags set | roko's tools |
|---|---|---|
| `read_only()` | `read` | `read_file`, `glob`, `grep`, `ls` |
| `writes()` | `read`, `write` | `write_file`, `edit_file`, `multi_edit`, `apply_patch`, `notebook_edit`, `task` |
| `executes()` | `read`, `exec` | `bash`, `run_tests` |
| `writes_and_executes()` | `read`, `write`, `exec` | none |
| `git_ops()` | `read`, `write`, `exec`, `git` | none |
| `networked()` | `read`, `network` | `web_fetch`, `web_search` |
| `default()` | none | `todo_write`, `exit_plan_mode` |

### 2.3 ToolCategory Taxonomy

`ToolCategory` has eight variants. The category describes a tool; the permission flags, not
the category, decide what it may do
([Tool Categories](depth/19-tools/tool-categories.md) has every shipped tool's).

| Category | What the tool touches | roko's tools |
|---|---|---|
| `Read` | Reads, globs or searches files without changing them | `read_file`, `glob`, `grep`, `ls` |
| `Write` | Writes or edits files in the worktree | `write_file`, `edit_file`, `multi_edit`, `apply_patch` |
| `Exec` | Runs shell commands or subprocesses | `bash`, `run_tests`, a plugin's declarative tools |
| `Git` | Git operations | none |
| `Network` | Outbound network requests | `web_fetch`, `web_search`, the `chain.*` tools |
| `Meta` | Task delegation, plan mode, the agent's todo list | `task`, `todo_write`, `exit_plan_mode` |
| `Notebook` | Notebook (`.ipynb`) cells | `notebook_edit` |
| `Mcp` | Served by an MCP server | the `github.*` tools, an MCP server's tools |

### 2.4 ToolSource Provenance

```rust
pub enum ToolSource {
    /// Compiled into roko (the default `ToolDef::new` sets): a chain tool, ACP's `retrieve`.
    Builtin,
    /// One of roko-std's own sixteen, which roko-std's definitions mark as its own.
    Std,
    /// Discovered from an MCP server.
    Mcp { server: String },
    /// A provider's native web search.
    WebSearch { provider: String, config: serde_json::Value },
    /// A provider's native retrieval.
    Retrieval { knowledge_id: String },
    /// Declared by a plugin manifest.
    Plugin { name: String },
}
```

MCP-sourced tools are dispatched through an external MCP client and do not need a local
handler. The `validate_tool_catalog()` function exempts MCP tools from the unhandled-tool
check.

`Std` is what makes a tool one of roko-std's own to the tool policy, which holds every other
tool to the capabilities a role grants: a definition that takes `read_file`'s name but not the
mark is not roko-std's `read_file`, and roko-std's registry refuses it. `Std` is a builtin in
every other respect (`ToolSource::is_builtin`). It is written as `{"type": "std"}`; a record
that says `builtin` still reads as `Builtin`.

---

## 3. Builtin Tool Catalog

Roko ships 35 builtin tool definitions by default: 16 local executables and 19 GitHub MCP
catalog entries. With the `chain` cargo feature enabled, 17 chain-domain tools are added
for a total of 52. (The 17 chain tools are feature-gated and slated for deprecation as the
chain domain migrates to a standalone crate; see CLAUDE.md for current status.)

### 3.1 The 16 Local Tools

Defined in `crates/roko-std/src/tool/builtin/`. Registration order follows
`roko_core::tool::aliases::ALIASES`.

| # | Name | Category | Permission flags | Description |
|---|---|---|---|---|
| 1 | `read_file` | `Read` | `read` | Read a file's text, or the lines an `offset` and `limit` select |
| 2 | `write_file` | `Write` | `read`, `write` | Write content to a file, creating it or replacing its contents |
| 3 | `edit_file` | `Write` | `read`, `write` | Replace exact string matches in a file |
| 4 | `multi_edit` | `Write` | `read`, `write` | Apply several exact-string replacements to one file atomically |
| 5 | `glob` | `Read` | `read` | Find files matching a glob pattern |
| 6 | `grep` | `Read` | `read` | Search file contents with a regular expression (the `regex` crate), optionally in the files an `include` glob matches |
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

Each module (`crates/roko-std/src/tool/builtin/<name>.rs`) exports:

- `pub const NAME: &str` -- canonical `snake_case` name
- `pub const DESCRIPTION: &str` -- LLM-facing help text
- `pub fn tool_def() -> ToolDef` -- full definition constructor

### 3.2 The 19 GitHub MCP Tools

Defined in `crates/roko-std/src/tool/builtin/github.rs`. All carry
`ToolSource::Mcp { server: "roko-mcp-github" }` and `ToolCategory::Mcp`. How roko uses GitHub as a whole
(credentials, `[github]`, what plan runs do, MCP setup, webhooks):
[depth/19-tools/github-integration.md](depth/19-tools/github-integration.md).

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

### 3.3 Chain Domain Tools (Feature-Gated)

The `chain` cargo feature adds 17 chain-domain tools from `roko-chain`. These tools are
typed placeholders covering optional on-chain operations. The chain domain is a domain
plugin -- not part of the core framework. See the chain integration section in CLAUDE.md
for boundaries.

### 3.4 Tool Counts

```rust
// crates/roko-std/src/tool/builtin/mod.rs

#[cfg(not(feature = "chain"))]
pub const TOOL_COUNT: usize = 35;  // 16 std + 19 GitHub MCP

#[cfg(feature = "chain")]
pub const TOOL_COUNT: usize = 52;  // 16 std + 17 chain + 19 GitHub MCP
```

---

## 4. Tool Registries

### 4.1 StaticToolRegistry

Zero-sized struct implementing `ToolRegistry`. All definitions live in the
`ROKO_BUILTIN_TOOLS` static `LazyLock`. Lookups are a linear scan -- the builtin set is
small enough that a hashmap would be slower after allocation overhead.

```rust
// crates/roko-std/src/tool/registry.rs
pub struct StaticToolRegistry;

impl ToolRegistry for StaticToolRegistry {
    fn get(&self, name: &str) -> Option<&ToolDef>;
    fn all(&self) -> &[ToolDef];
    fn validate_args(&self, name: &str, args: &serde_json::Value) -> Result<()>;
}
```

The registry does not filter by role. A role's tools are decided call by call by the tool
policy (`EffectiveToolPolicy`) from roko-std's role profiles, the role's contract, the task and
`[agent.roles.<role>] tools`, and what a role may do has one answer, `role_permissions`
([Tool Profiles §6](depth/19-tools/tool-profiles.md#6-what-a-role-may-do)):

| Role | May do | Rationale |
|---|---|---|
| **Implementer** | read + write + exec + git, no web | What code work needs; the web is the researcher's (q-d5b61d) |
| **Auditor**, **Quick reviewer** | read + exec (no write) | Can inspect and run checks, but not modify |
| **Researcher** | read + web | Can search and read, no write, no shell |
| **Strategist**, **Architect** | read | Can inspect and plan |
| **Scribe** | read + write | Can read and write docs, no shell |

### 4.2 DynamicToolRegistry

Runtime-extensible registry that merges builtins with plugin-declared tools. Starts
pre-populated with `ROKO_BUILTIN_TOOLS` and supports `register()`, `register_all()`,
`register_plugin()`, and `unregister()` operations.

Key features:

- **Deduplication**: when a plugin tool shares a name with an existing entry, the new entry
  replaces the old one and a `tracing::warn` is emitted. Under one of roko-std's own tools'
  names the registry takes roko-std's own definition (`ToolSource::Std`) alone, and only once:
  `register()` refuses any other, so nothing registered later stands in for a tool the role
  profiles name.
- **Per-plugin sandbox record**: `register_plugin()` stores a `SandboxConfig` under the
  plugin's name, which `sandbox_for()` and `sandbox_for_tool()` return. No runtime path
  reads it: what a plugin tool's command may do is checked by its handler (section 5.3).
- **Catalog validation**: `validate_tool_catalog()` checks for unhandled tools, duplicate
  names, missing handlers, and deprecated prefixes (`legacy.`, `deprecated.`, `old_`).

```rust
pub struct DynamicToolRegistry {
    tools: Vec<ToolDef>,
    sandbox_configs: HashMap<String, SandboxConfig>,
}

impl DynamicToolRegistry {
    pub fn register_plugin(
        &mut self,
        plugin_name: &str,
        tools: Vec<ToolDef>,
        sandbox: SandboxConfig,
    );
    pub fn by_extension(&self, extension: &str) -> Vec<&ToolDef>;
    pub fn by_category(&self, category: ToolCategory) -> Vec<&ToolDef>;
    pub fn sandbox_for_tool(&self, tool_name: &str) -> Option<&SandboxConfig>;
}
```

### 4.3 Plugin Tools

roko-plugin has no tool registry of its own. roko-cli's `resolve_plugin_tool_catalog`
(`crates/roko-cli/src/runner/extension_loader.rs`) builds a `ToolDef` for each `[[tools]]`
entry of every resolved plugin (`declarative_to_tool_def`) and registers them, beside the
built-ins, with `DynamicToolRegistry::register_plugin`:

| Field | A plugin tool's value |
|---|---|
| `name` | `<plugin>.<tool>`; a tool name that already has a dot is kept as it is |
| `category` | `Exec` |
| `permission` | the plugin's capabilities (section 5.4): `read` from `filesystem_read`, `write` from `filesystem_write`, `exec` from `exec`, `network` from `network_egress`; never `git` |
| `parameters` | any JSON object; the command receives the call's arguments as JSON in `ROKO_TOOL_ARGS` |
| `timeout_ms` | the tool's `timeout_ms` (default 30000) |
| `concurrency` | `Serial` |
| `source` | `ToolSource::Plugin { name }` |
| `metadata` | the tool's `command` and `working_dir` |

Only the highest version of a plugin is loaded (section 6.2). Two plugins can declare one tool
name only by spelling it with a dot; then the later in load order replaces the earlier, with a
warning. Building the catalog fails if a plugin tool is left without a handler.

---

## 5. Plugin Manifests

### 5.1 Manifest Format

A plugin is a `plugin.toml` file, parsed into `PluginManifestFile`
(`crates/roko-plugin/src/manifest.rs`). `discover_plugins` reads the `plugin.toml` in a directory
and the one in each of its subdirectories. roko looks in three roots, in this order:
`.roko/extensions/`, `plugins/` and `.roko/plugins/` (where `roko config plugins install` puts a
local plugin). A manifest in a subdirectory that fails to parse is skipped with a warning; one
directly in a root stops that root's scan.

```toml
tier = "standard"             # optional: inferred from the contents (section 5.2)

[capabilities]                # optional: inferred when absent (section 5.4)
exec = true
filesystem_read = true

[plugin]
name = "code-review"
version = "1.0.0"             # a semantic version
description = "Review prompts and a lint tool"
author = "Author Name"
license = "MIT"
enabled = true                # the default; false leaves the plugin out

[sandbox]                     # the default sandbox of this plugin's tools (section 5.3)
allowed_paths = ["crates/**"]

[[prompts]]
name = "pr-review"
role = "reviewer"
template = "Review the following PR for correctness and style."

[[profiles]]
name = "read-only"
allowed_tools = ["read_file", "grep", "glob"]
denied_tools = ["bash", "write_file"]

[[tools]]                     # an agent calls it as `code-review.fmt-check`
name = "fmt-check"
description = "Check the workspace's formatting"
command = "cargo fmt --all -- --check"
timeout_ms = 60000

[[triggers]]
kind = "webhook"
path = "/hooks/code-review"
scope = "write"
```

Every table but `[[prompts]]` refuses a key it does not know (`deny_unknown_fields`). Parsing
(`parse_manifest`) also requires a non-empty name and version; unique prompt, profile and tool
names; a non-empty command for each tool; a webhook trigger path that starts with `/` and a scope
among `read`, `write`, `admin`, `agent:write`, `plan:write` and `terminal:write` (`write` when left
out); a non-empty `signal_kind` for a `signal_match` trigger; capabilities the tier permits
(section 5.4); and valid sandboxes and commands (section 5.3). `[plugin] tier` is the older place
for the tier: a manifest may set both only if they agree. `[[dependencies]]` is section 6.1.

What reads each part:

| Part | What reads it |
|---|---|
| `[[tools]]` | Plan runs (sections 4.3 and 5.3), `roko config plugins list` and `audit` |
| `[[prompts]]`, `[[profiles]]` | `roko config plugins list` and `audit`, which count and name them. Nothing renders a plugin's template or applies its profile |
| `[[triggers]]` | `roko serve`, which at startup registers each `webhook` trigger's path and scope with its route guard; `roko config plugins audit` lists every kind (`cron`, `file_watch`, `webhook`, `signal_match`, `manual`). Nothing schedules or fires a plugin's trigger |
| `[[dependencies]]` | `resolve_plugins` (section 6.1) |

### 5.2 Trust Tiers

`PluginTier` (`crates/roko-core/src/plugin.rs`, re-exported by roko-plugin) is how far a plugin
is trusted, ordered `Untrusted < Sandboxed < Standard < Trusted < Kernel`. A manifest declares it
with a top-level `tier`, or `PluginManifestFile::tier` infers it from the contents:

| Tier | Level | Permits | Inferred when the manifest has |
|---|---|---|---|
| `untrusted` | 1 | nothing | `[[prompts]]` and no profiles or tools |
| `sandboxed` | 2 | filesystem reads | `[[profiles]]` and no tools, or nothing at all (the default) |
| `standard` | 3 | reads, writes, subprocesses, network | `[[tools]]` |
| `trusted` | 4 | all of the above, and secrets | never inferred |
| `kernel` | 5 | all of the above, and secrets | never inferred |

The tier is a ceiling on the plugin's capabilities (section 5.4). roko-std's
`SandboxConfig::for_tier_level` gives each level's default sandbox record (section 8.2).

The five extension shapes of earlier specs (prompt bundle, configuration profile, declarative,
WASM, native code) are `PackageTier`, the tier of an extension manifest, a different file
(section 8.3).

### 5.3 Declarative Tools

A `[[tools]]` entry (`DeclarativeTool`) is a shell command an agent can call. It takes `name`,
`description`, `command`, `timeout_ms` (default 30000), `working_dir`, `env` and its own
`[tools.sandbox]`, which overrides the plugin's `[sandbox]`. Under Seatbelt (macOS) a command can
write files only when the plugin has the `filesystem_write` capability, and only under its allowed
paths:

```toml
[[tools]]
name = "build"
description = "Build the crate"
command = "cargo build"
timeout_ms = 120000
working_dir = "crates/roko-plugin"   # worktree-relative; must be an allowed path

[tools.sandbox]
allowed_paths = ["crates/roko-plugin/**"]
max_output_bytes = 1048576           # the default: 1 MiB of stdout and stderr together
allow_shell_metacharacters = false   # the default
```

A sandbox (`SandboxConfig` in roko-plugin's manifest module) has `allowed_paths`, `env_allowlist`,
`max_output_bytes` and `allow_shell_metacharacters`. When the manifest is parsed:

- `allowed_paths` entries and `working_dir` must be worktree-relative, without `..`, and
  `working_dir` needs a sandbox with at least one allowed path. Duplicate paths and invalid or
  duplicate `env_allowlist` names are refused.
- The command may not contain `$(`, a backtick, `|` or `;` unless its sandbox sets
  `allow_shell_metacharacters = true`.

When an agent calls the tool, its handler (`DeclarativeToolHandler`) checks before it spawns
anything:

- the plugin's capabilities fit its tier, and it has `exec` at a tier that allows subprocesses;
- the call's context grants `exec`, and `read`, `write` or `network` for each of
  `filesystem_read`, `filesystem_write` and `network_egress` the plugin declares;
- a non-empty `env_allowlist` needs the `secrets` capability, each `env` name must be on it, and an
  allowlisted name containing `PROXY` needs network egress;
- the command passes roko-std's `SandboxConfig::validate_command` (no `&&`, `||`, `$(`, `<<`, `>>`,
  `|`, `;`, backtick, `>`, `<` or `&`) unless `allow_shell_metacharacters` is set;
- `working_dir` matches an allowed path.

The command then runs as `/bin/sh -c` under OS confinement (`PluginConfinement`): Seatbelt
(`/usr/bin/sandbox-exec`) on macOS, firejail on Linux, and on a host with neither the call is
refused. The Seatbelt profile lets the command read anywhere, write under `allowed_paths` only
when the plugin has `filesystem_write`, and use the network only with `network_egress`; firejail
runs it with seccomp, no new privileges, every capability dropped, the worktree as its private
home and, without `network_egress`, no network (it applies no per-path write rules). The
environment is cleared except for `PATH=/usr/local/bin:/usr/bin:/bin`, the tool's `env`,
`ROKO_TOOL_ARGS` and, with `secrets`, the allowlisted variables of roko's own environment. The
command starts in the worktree, or in `working_dir` inside it. It is stopped, with its process
group, at the shorter of its own timeout and the call's, or when stdout and stderr together pass
`max_output_bytes` (never more than 16 MiB). A non-zero exit is a tool error that carries the
output.

### 5.4 Plugin Capabilities

`PluginCapability` (`crates/roko-core/src/plugin.rs`) is a struct of capability flags, what a
plugin needs, declared in a top-level `[capabilities]` table:

```rust
pub struct PluginCapability {
    pub filesystem_read: bool,   // read files within sandbox-allowed paths
    pub filesystem_write: bool,  // write files within sandbox-allowed paths
    pub network_egress: bool,    // make outbound network requests
    pub secrets: bool,           // read allowlisted secrets or environment values
    pub exec: bool,              // execute a subprocess
}
```

A manifest that declares none gets them from `PluginManifestFile::capabilities`:
`PluginCapability::declarative_tools()` (`exec` alone) when it has tools, none otherwise.
`denied_by(tier)` names the declared capabilities a tier does not permit. A manifest with any
such capability fails to parse, as does one with tools and no `exec`; the tool handler checks the
same again at each call (section 5.3).

---

## 6. Dependencies and Signed Packages

### 6.1 Dependency Resolution

```toml
[[dependencies]]
name = "base-tools"
version = ">=1.2.0, <2.0.0"   # optional
```

`resolve_plugins` (`crates/roko-plugin/src/manifest.rs`) turns the plugins found in all three
roots into one load order:

1. Each plugin's version must parse as a semantic version (`semver::Version`), or resolution
   fails.
2. Plugins that share a name collapse to one (section 6.2).
3. Each dependency must name a selected plugin, or resolution fails.
4. A dependency's `version` is checked against the selected plugin's: a bare version is a minimum
   (`1.2.0` means `>= 1.2.0`), and one with an operator, `*` or a comma is a `semver::VersionReq`.
   A constraint that is not met is logged as a warning, and the plugin still loads.
5. A dependency cycle fails resolution, naming the plugins in it.
6. The order is a topological sort (Kahn's algorithm): every plugin after its dependencies, and
   plugins that are ready together in alphabetical order, so the order is deterministic.

The result is a `Vec<LoadedPlugin>`, each a manifest and its directory. A plan run whose plugins
do not resolve stops before it dispatches anything. Loading the run's extension chain skips the
plugin manifests with a warning instead (section 8.1).

### 6.2 Duplicate Plugins

When two discovered plugins share a name, `resolve_plugins` keeps the higher semantic version and
logs the one it skips. Of two equal versions it keeps the one discovered first, so a plugin in
`.roko/extensions/` wins over the same version in `plugins/`, which wins over one in
`.roko/plugins/`.

### 6.3 Signed Packages

The signed package contract (`crates/roko-plugin/src/registry.rs`) is about another file: an
extension package's `extension.toml` (or `manifest.toml`), roko-core's `ExtensionManifest`
(section 8.3), not a `plugin.toml`. `roko config plugins publish` and the relay
(`apps/agent-relay`) use this one module, so their checks cannot drift apart.

- `build_signed_package` collects the package directory's files (no symlinks), parses and
  validates its manifest, and signs it. Only the `wasm` tier can be published, and its module
  must pass `validate_wasm_abi` (section 7.2) and be at most 32 MiB.
- A `RegistryPackage` carries the schema version (`REGISTRY_SCHEMA_VERSION`, 2; schema 1 is still
  accepted), the name and version, a SHA-256 checksum over the files (each path and its contents,
  length-prefixed, in path order), the capabilities and dependencies its manifest declares, the
  dependency version requirements (schema 2), the publisher, the publisher's Ed25519 public key,
  the signature and the files, base64-encoded.
- `validate_signed_package` checks the schema, name and publisher; decodes the files (safe
  relative paths, at most `MAX_PACKAGE_FILES`, 1,024, and `MAX_PACKAGE_BYTES`, 64 MiB);
  recomputes the checksum; validates the manifest again; checks that the envelope's name,
  version, capabilities, dependencies and requirements match it; and verifies the Ed25519
  signature over the canonical envelope (those fields, the checksum and the publisher's key).

### 6.4 Range-Aware Validation

An install from the relay (section 9.1) takes a name and an optional semantic-version range
(`name@^1.2`). It asks the relay for the resolved graph of that root and its dependencies
(`GET <registry>/registry/extensions/<name>/resolve?requirement=<range>`), and
`validate_resolved_registry_graph` checks the answer before anything is written: each package's
signature and envelope (section 6.3), one version per name, the requested root last, every
package after its dependencies, each dependency's selected version inside its requirement, and no
package the root does not reach. A remote registry must use HTTPS; plain HTTP is allowed only on
loopback.

---

## 7. Bounded Typed WASM Hooks

> **Status: validation only.** The checks in 7.2 run when a package is published and installed.
> Nothing executes a hook: the WASM runtime was deleted with Runner-v2, and `WasmExtension::load`
> (`crates/roko-cli/src/runner/extension_loader.rs`) always returns an error, so a WASM extension
> is skipped and none of the 23 hooks below is ever called.

### 7.1 The 23 Hook Points

A WASM extension declares the lifecycle hooks it implements. Each hook would receive a serialized
JSON payload (`(ptr: i32, len: i32)`) and return a status code (`i64`).

| # | Hook | When It Fires |
|---|---|---|
| 1 | `on_init` | Plugin initialization |
| 2 | `on_shutdown` | Plugin teardown |
| 3 | `on_observe` | Signal observation |
| 4 | `on_filter` | Signal filtering |
| 5 | `filter_input` | Input pre-processing |
| 6 | `on_retrieve` | Knowledge retrieval |
| 7 | `on_store` | Knowledge storage |
| 8 | `pre_inference` | Before LLM call |
| 9 | `post_inference` | After LLM response |
| 10 | `on_gate` | Gate verdict |
| 11 | `pre_action` | Before tool execution |
| 12 | `post_action` | After tool execution |
| 13 | `on_tool_call` | Tool invocation |
| 14 | `on_message_send` | Outbound message |
| 15 | `on_message_receive` | Inbound message |
| 16 | `on_reflect` | Metacognitive reflection |
| 17 | `on_cost_update` | Cost accounting change |
| 18 | `on_error` | Error occurrence |
| 19 | `on_budget_exceeded` | Budget limit breach |
| 20 | `on_tick_start` | Tick begins |
| 21 | `on_tick_end` | Tick completes |
| 22 | `on_slot_assigned` | Task slot assigned |
| 23 | `on_slot_completed` | Task slot completed |

### 7.2 WASM Validation

`validate_wasm_abi` (`crates/roko-plugin/src/registry.rs`) checks a package's module:

- The module imports nothing from the host, and exports `memory` and a function
  `roko_alloc: (i32) -> i32`.
- The manifest declares at least one hook, each one of the 23 names and none twice, and each is
  a function export of type `(i32, i32) -> i64`.
- `fuel`, when set, is within 1..=10,000,000 (`MAX_WASM_FUEL`), and `memory_mb` within 1..=256.

A module may export other functions: only the declared hooks are checked.

### 7.3 WASM Extension Configuration

```toml
# .roko/extensions/audit-hooks/extension.toml
[extension]
name = "audit-hooks"
version = "1.0.0"
layer = "cognition"
tier = "wasm"
depends_on = ["base-hooks"]

[extension.dependency_requirements]
base-hooks = "^1.2"

[extension.config]
module = "hooks.wasm"
hooks = ["pre_inference", "post_inference", "on_gate"]
capabilities = ["bus.publish"]
fuel = 10000000
memory_mb = 256
```

`module` and `hooks` may also sit under `entrypoint`, and `fuel` and `memory_mb` under
`permissions`. The manifest may also be flat, without the `[extension]` table.

---

## 8. Loading Plugins and Extensions

### 8.1 What a Plan Run Loads

A plan run (`crates/roko-cli/src/graph_execution/plan_runner/run_services.rs`) resolves its
plugins with `resolve_plugin_tool_catalog`, limited to `[agent] extensions` when that list is set:

```mermaid
flowchart TD
    A["discover_plugins in .roko/extensions, plugins, .roko/plugins"] --> B{"parse_manifest: schema, tier,<br/>capabilities, sandboxes, commands"}
    B -->|invalid| S1["skipped with a warning"]
    B -->|ok| C{"enabled, and named in<br/>[agent] extensions if that is set"}
    C -->|no| S2["left out"]
    C -->|yes| D{"resolve_plugins: versions,<br/>dependencies, cycles"}
    D -->|error| X["the run stops before dispatch"]
    D -->|ok| E["one ToolDef and one DeclarativeToolHandler per tool;<br/>DynamicToolRegistry::register_plugin"]
    E --> F{"every plugin tool<br/>has a handler"}
    F -->|no| X
    F -->|yes| G["the plugin tools join the run's local tool runtime"]

    style A fill:#3498db,color:#fff
    style G fill:#27ae60,color:#fff
    style X fill:#e74c3c,color:#fff
```

Each call is then checked by its handler (section 5.3). An agent of roko's own tool loop runs
plugin tools in process. A Cursor CLI agent, or a Hermes agent over ACP, reaches them through a
per-call MCP endpoint, and every other provider refuses a run that has plugin tools
([MCP Integration](depth/05-agent/mcp-integration.md#11-plugin-mcp-integration)).

The resolved plugins also join the run's extension chain as `PluginExtension`s, whose hooks only
log. There a plugin named in `[agent] extensions` is required, so a name in that list that no
plugin or extension answers stops the run at startup (section 8.3).

### 8.2 Sandbox Configuration

roko-std's `SandboxConfig` is a different type from a manifest's `[sandbox]` table. It is the
default a plugin's registry entry records (`for_tier_level`, narrowed to the manifest's allowed
paths and network), and it gives roko-agent's sandbox levels their path and network bounds
(`SandboxLevel::effective_policy`, `crates/roko-agent/src/safety/sandbox.rs`: `restrict` takes
level 3's, `isolate` level 2's, `quarantine` `most_restricted()`).

```rust
// crates/roko-std/src/tool/sandbox_config.rs
pub struct SandboxConfig {
    pub allowed_paths: Vec<String>,   // Glob patterns the tool may access
    pub denied_paths: Vec<String>,    // Explicit denials (priority over allows)
    pub network_access: bool,         // May make outbound connections
    pub max_memory_mb: u64,           // RSS cap in MB (0 = unlimited)
    pub max_cpu_seconds: u64,         // Wall-clock CPU cap (0 = unlimited)
}
```

| Level | `allowed_paths` | `network_access` | `max_memory_mb` | `max_cpu_seconds` |
|---|---|---|---|---|
| 1 Untrusted | none | false | 64 | 5 |
| 2 Sandboxed | read-only worktree (`.env`/secrets denied) | false | 128 | 10 |
| 3 Standard | worktree r/w (`.env`/secrets denied) | true | 256 | 30 |
| 4 Trusted | full | true | 512 | 120 |
| 5 Kernel | unrestricted | true | 0 (unlimited) | 0 (unlimited) |

Denial takes priority over allowance. `SandboxConfig::validate()` reports a path both allowed and
denied, `../` in either list, and `**` among the denials while paths are allowed; no load step
calls it. The memory and CPU caps are recorded, and nothing enforces them.

### 8.3 Extension Manifests

`.roko/extensions/<name>/extension.toml` (or `manifest.toml`) holds roko-core's
`ExtensionManifest` (`crates/roko-core/src/extension.rs`): a name, a semantic version, a `layer`,
`depends_on` with `dependency_requirements`, `optional`, `tags`, a `tier` (`PackageTier`),
`timeout_ms` and a free-form `config`. `scan_extension_manifests` validates each one, and the
loader adds what it can to the run's extension chain:

| `tier` | What loading does |
|---|---|
| `prompt`, `config_profile`, `declarative` | Adds a `ManifestExtension`, which logs its start and runs nothing |
| `wasm` | Skips it: `WasmExtension::load` always fails (section 7) |
| `native_rust` | Refuses it: out-of-tree native code is not supported |

A run first fetches from the relay each `[agent] extensions` name that is not installed, when a
registry is configured (section 9.1). An extension that fails to load is skipped with a warning
when its manifest says `optional = true`; otherwise the failure, like a configured name found
nowhere, becomes a startup failure that stops the run before dispatch
(`load_extensions_for_startup`, `initialize_extensions`).

---

## 9. Verified Relay and Install

### 9.1 Publish and Install

**Publish** (`roko config plugins publish <dir> --publisher <id>`):

1. The registry is `--registry`, else `ROKO_EXTENSION_REGISTRY_URL`, else `relay.url` (a `ws` or
   `wss` URL is taken as `http` or `https`).
2. `build_signed_package` builds and signs the package with the Ed25519 key in
   `ROKO_EXTENSION_REGISTRY_SIGNING_KEY` (section 6.3).
3. The CLI posts it to `<registry>/registry/extensions` with the bearer token in
   `ROKO_EXTENSION_REGISTRY_PUBLISH_TOKEN`. The relay accepts it only from a configured publisher
   whose token hash and public key match, validates it with `validate_signed_package`, refuses it
   if its dependencies do not resolve among the packages already published, and stores it; a
   published version is immutable.
4. The CLI validates the relay's answer and checks that it is the package it sent.

**Install from the relay** (`roko config plugins install <name>` or `<name>@<range>`, when the
argument is not an existing path):

1. The registry is `ROKO_EXTENSION_REGISTRY_URL`, else `relay.url`.
2. The resolved graph is fetched and validated (section 6.4), and every package in it again.
3. An installed root is refused, and so is a dependency installed at another version.
4. Each package not yet installed is staged and renamed into `.roko/extensions/<name>/`.

**Install from a path** (`roko config plugins install <path>`): the `plugin.toml` (a file, or the
one in a directory) is validated with `load_manifest` and copied, with the directory's other
top-level files, to `.roko/plugins/<name>/`.

### 9.2 CLI Surface

```bash
roko config plugins list                          # resolved plugins: tier, sandbox, tools (JSON with --json)
roko config plugins install <path | name[@range]> # a local plugin.toml, or a signed extension from the relay
roko config plugins remove <name>                 # delete .roko/plugins/<name>/
roko config plugins audit                         # capabilities, tier violations, catalog issues; exits 1 on any
roko config plugins publish <dir> --publisher <id> # sign a WASM extension and publish it to the relay
```

`audit` resolves the plugin set offline, dependencies included, and runs
`validate_tool_catalog_with_handler` over the composed catalog.

---

## 10. MCP Architecture

### 10.1 Protocol

The Model Context Protocol (MCP) is a JSON-RPC 2.0 protocol for extending LLM agents with
external tools at runtime. MCP provides dynamic tool discovery from external servers --
complementing the statically compiled builtins.

```mermaid
sequenceDiagram
    participant C as Client<br/>(roko-agent)
    participant P as stdio pipe<br/>(JSON-RPC 2.0)
    participant S as MCP Server<br/>(child process)

    Note over C,S: Process isolation: server runs<br/>in separate process via stdin/stdout

    C->>P: initialize(protocolVersion, capabilities)
    P->>S: newline-delimited JSON
    S-->>P: result(serverInfo, capabilities)
    P-->>C:

    C->>P: notifications/initialized
    P->>S:

    C->>P: tools/list
    P->>S:
    S-->>P: result(tools[name, schema, annotations])
    P-->>C: Convert to ToolDef[]

    loop Agent tool loop
        C->>P: tools/call(name, arguments)
        P->>S:
        S-->>P: result(content[text/image/resource])
        P-->>C: ToolResult
    end

    Note over C,S: Tools are listed once, when the<br/>agent's catalog is built
```

```
Client (roko-agent)          Server (roko-mcp-github)
       |                              |
       |  {"jsonrpc":"2.0",           |
       |   "method":"initialize",     |
       |   "id":1}                    |
       | ---------------------------> |
       |                              |
       |  {"result":{...},            |
       |   "id":1}                    |
       | <--------------------------- |
       |                              |
       |  {"method":"tools/list",     |
       |   "id":2}                    |
       | ---------------------------> |
       |                              |
       |  {"result":{"tools":[...]},  |
       |   "id":2}                    |
       | <--------------------------- |
       |                              |
       |  {"method":"tools/call",     |
       |   "params":{"name":"...",    |
       |    "arguments":{...}},       |
       |   "id":3}                    |
       | ---------------------------> |
       |                              |
       |  {"result":{"content":[...]},|
       |   "id":3}                    |
       | <--------------------------- |
```

### 10.2 Transport: stdio

The primary transport is JSON-RPC 2.0 over standard input/output. The client spawns the
server as a child process and communicates via newline-delimited JSON-RPC:

- **Process isolation**: MCP servers run in separate processes. A crashing server does not
  affect the agent.
- **Language agnostic**: servers can be written in any language.
- **Security boundary**: untrusted MCP tools run in their own process with their own
  permissions.

### 10.3 Initialization Handshake

The client sends `initialize` with its protocol version and capabilities. The server responds
with its version, capabilities, and info. The client then sends `notifications/initialized`.
Feature usage is gated by server capabilities -- the client does not call `resources/list`
if the server lacks the `resources` capability.

### 10.4 MCP Tool Conversion

MCP tool schemas are converted to Roko `ToolDef` format (`mcp_to_tool_def`,
`crates/roko-agent/src/mcp/to_tool_def.rs`):

- A tool is named `<server name>.<tool>`, the server name being the `name` its MCP config
  entry gives it: a server named `fs` exposes `fs.read_file`, and a server named `github`
  running `roko-mcp-github` exposes `github.github.get_pr`.
- Its permission comes from the server's annotations (`readOnlyHint`, `openWorldHint`, and
  the older `readOnly` and `openWorld` spellings), with the MCP spec's defaults filling what
  a server leaves out: it may write unless it is read-only, and reaches the network unless it
  says it is closed-world. When a hint's two spellings disagree, the dangerous reading wins:
  not read-only, open world, not idempotent. It never gets `exec` or `git`: an MCP tool runs
  in its server's process, not in the agent's shell.
- `idempotentHint: true` marks the tool as safe to retry on failure.
- The annotations stay in the tool's `metadata` (`mcp_annotations`), where the
  outbound-effect policy reads them.

### 10.5 Dynamic Registry Merge

In roko's own tool loops (`tool_registry_for_options`) the catalog is the local built-ins and
the run's plugin tools, with each MCP server's tools layered on top
(`crates/roko-agent/src/mcp/dynamic_registry.rs`). A plugin tool's name always has a dot and a
local built-in's never does, so those two cannot collide; an MCP tool whose name is already in
the catalog is dropped with a warning.

MCP tools are discovered when the agent's catalog is built. Nothing handles
`notifications/tools/list_changed`.

---

## 11. MCP Targets

### 11.1 Claude CLI MCP

roko reads MCP servers from a JSON file, not from `roko.toml`. `[agent] mcp_config` names
the file; without it, a Claude CLI agent uses the workdir's own `.mcp.json`, never a file
above it or in the home directory. The Claude CLI reads only Claude Code's own shape, so
roko writes the file's servers as `mcpServers` to a private file for the run
(`ClaudeCliAgent::claude_mcp_config`, `McpConfig::to_claude_mcp_servers`) and passes that
(`--mcp-config <file>`, with `--strict-mcp-config` so that no other server joins): a stdio
server keeps its command, arguments and `env`, an HTTP server becomes its `url` with its
`auth_token` as a bearer header, and an `untrusted` server is left out. A file already in
Claude Code's shape is passed as it is. The CLI runs the servers and their tools in its own
loop; under a role's contract, its PreToolUse hook holds each MCP tool call to the tool
policy. roko gives the Codex CLI no MCP servers.

Configuration:

```toml
# roko.toml
[agent]
mcp_config = ".roko/mcp.json"
```

```json
{
  "servers": [
    {
      "name": "github",
      "transport": "stdio",
      "command": "roko-mcp-github",
      "args": [],
      "env": { "GITHUB_TOKEN": "${GITHUB_TOKEN}" }
    }
  ]
}
```

The file lists `servers`: roko's own tool loops read a file in Claude Code's `mcpServers`
shape as no servers. Each server's `tier` bounds what roko's own tool loops may call on it,
and a server with no `tier` is `sandboxed` ([MCP Architecture](depth/19-tools/mcp-architecture.md)).
`roko-mcp-github` takes no arguments: each tool call names its repository.
[GitHub Integration](depth/19-tools/github-integration.md#5-mcp-github-tools-for-agents)
says where each other consumer looks for the file.

### 11.2 Cursor and Hermes ACP

A Cursor CLI agent, and a Hermes agent run over ACP, get roko's declarative-plugin tools
through an authenticated per-call MCP endpoint (`crates/roko-cli/src/dispatch/plugin_mcp.rs`),
which runs each call through roko's dispatcher. `roko-acp`, roko's ACP server for editors,
runs the stdio MCP servers an editor attaches, held to the `sandboxed` tier, and asks the
editor before one of its built-in tools writes a file or runs a command
([27-ACP](27-ACP.md)).

### 11.3 Gemini CLI MCP

roko gives the Gemini CLI no MCP servers. A run under a contract that restricts its role's
tools gets system settings of its own that shut out every MCP server and MCP tool
(`crates/roko-agent/src/provider/gemini_cli.rs`).

### 11.4 Definition-Only MCP

HTTP-provider MCP discovery retains executable clients and resolvers for
Anthropic/OpenAI/Gemini/Perplexity/Cerebras tool loops. Definition-only MCP
advertisements -- servers that list tools but cannot execute them -- fail closed.

---

## 12. Event Sources and Feedback Collectors

### 12.1 EventSource Trait

Event sources are push-based signal producers. They implement the `EventSource` trait from
`roko-plugin`:

```rust
#[async_trait]
pub trait EventSource: Send + Sync + 'static {
    fn name(&self) -> &str;
    fn kind(&self) -> EventSourceKind;
    async fn start(&self, sender: SignalSender, cancel: CancellationToken) -> Result<()>;
}
```

roko-plugin has three sources (`crates/roko-plugin/src/lib.rs`):

| Kind | Implementation | What runs it |
|---|---|---|
| `Cron` | `CronEventSource`: the `[scheduler]` config's `cron` crate expressions, seconds first, evaluated in UTC | `roko serve`'s scheduler; `roko config events` lists the schedules and their next fire times |
| `FileWatch` | `FileWatchEventSource`: `notify::RecommendedWatcher` with a 500 ms debounce and include/exclude globs, from `[watcher]` or a list of paths | `roko serve`'s file watcher, and its trigger runtime for a file-watch trigger binding |
| `Webhook` | `GitHubEventSource`: a channel a webhook route could feed | Nothing outside roko-plugin's tests |

A cron trigger binding does not use `CronEventSource`: `roko serve`'s trigger runtime has its own
timezone-aware source ([15-TRIGGERS](15-TRIGGERS.md)). `EventSourceKind::Custom(String)` names any
other source; only the SDK test's mock uses it. A plugin manifest cannot add an event source
(section 5.1).

### 12.2 FeedbackCollector Trait

Feedback collectors periodically poll external systems for outcomes of past work:

```rust
#[async_trait]
pub trait FeedbackCollector: Send + Sync + 'static {
    fn name(&self) -> &str;
    fn services(&self) -> Vec<String>;
    fn interval(&self) -> std::time::Duration;
    async fn collect(&self, since: DateTime<Utc>) -> Result<Vec<FeedbackSignal>>;
}
```

Each `FeedbackSignal` carries the original episode ID, service name, outcome
(`Approved`, `Rejected`, `Commented`, `Ignored`, `Merged`), metadata, and timestamp. No
collector is implemented, and nothing outside roko-plugin's tests
(`crates/roko-plugin/tests/sdk.rs`) calls one.

### 12.3 Plugin Builder

`PluginBuilder` assembles a `PluginManifest`: a name, a version, and boxed event sources and
feedback collectors. It is a different type from the `plugin.toml` schema
(`PluginManifestFile`, section 5.1), and only roko-plugin's tests build one:

```rust
let plugin = PluginBuilder::new("my-plugin")
    .event_source(CronEventSource::from_config(scheduler_config))
    .build();
```

---

## 13. Safety Hooks

### 13.1 Tool Execution Safety Chain

All tool calls pass through the safety layer in `roko-agent/src/safety/`:

1. **Role authorization** -- agents can only execute tools permitted by their role.
2. **Pre-call validation** -- parameter validation, rate limiting, budget enforcement.
3. **Post-call verification** -- output sanitization, sensitive data filtering.
4. **Taint propagation** -- untrusted inputs are tracked through the trust-origin lattice
   (see [12-SAFETY](12-SAFETY.md)).

### 13.2 AgentContract Tool Policy

One policy per call, `EffectiveToolPolicy`, decides whether a role may run a tool: the
names the role's contract and the task deny or allow, the role's `[agent.roles.<role>]
tools` globs, and the capabilities the tool needs, which an MCP or plugin tool must also
get from the role's own profile. Denials win over allows, and an unknown role gets no
tools ([12-SAFETY section 8.1](12-SAFETY.md#81-the-tool-policy)).

### 13.3 Provider Isolation and Tool Cooldown

The E34 safety closure enforces:

- **Provider isolation** -- each provider session operates within bounded workspace-rooted
  authority, independent of attempt worktrees.
- **Tool cooldown/isolation** -- rapid-fire tool calls are rate-limited per provider.
- **Content-addressed evidence** -- tool results are checksummed and persisted with security
  metadata.
- **Reciprocal incident links** -- quarantine incidents link back to the triggering tool
  call and forward to remediation.

### 13.4 Immune Graph Screening

Canonical provider primary outputs and every host-visible `ToolDispatcher` result traverse
the fixed five-stage immune Graph (Deference -> Switch -> Truth -> Impact -> Task). This
is the same immune pipeline described in [12-SAFETY](12-SAFETY.md); tool results are one
of its primary inputs.

---

## 14. Tool Configuration

### 14.1 roko.toml

To narrow what a role's agent may run, list its tools in `[agent.roles.<role>] tools` (globs),
which the tool policy applies:

```toml
[agent.roles.reviewer]
tools = ["read_file", "grep", "glob", "run_tests"]
```

roko.toml has no `[tools]` section. It took `allow`, `deny` and per-domain
`[tools.profiles.<name>]` lists that no tool call read, so it was removed (gap-0ea248): an old
file that still has one loads, the section dropped with a warning that says so, `roko config
validate` reports it as removed, and `roko config set` refuses its keys.

### 14.2 Configuration Hierarchy

roko has no command-line flag or environment variable for tool selection. A role's tools
come from roko-std's role profile, narrowed by its contract, the task's `allowed_tools` and
`denied_tools`, and `[agent.roles.<role>] tools`; an MCP server's tools come from the MCP
config file (section 11.1).

### 14.3 Tool Profiles

A tool profile is roko-std's list, per role, of the tools the role may never run
(`crates/roko-std/src/roles.rs`). No profile loads or leaves out tools: the tool policy refuses,
call by call, what the role's profile, its contract, the task and `[agent.roles.<role>] tools`
do not let it run. [Tool Profiles](depth/19-tools/tool-profiles.md) has the five profiles, the
roles each covers and the policy's rules; [Tool Categories](depth/19-tools/tool-categories.md)
has the category and permission flags each tool carries.

---

## 15. Open Work

### 15.1 WIT/Component-Model Hostcalls

The current WASM ABI is a bounded no-import typed interface. The target-state WASM surface
uses the Component Model (WIT) to expose typed Store/Bus/capability hostcalls:

```wit
interface roko-host {
    bus-publish: func(pulse: list<u8>) -> result<s64, string>;
    bus-subscribe: func(filter: list<u8>) -> result<s32, string>;
    substrate-query: func(fingerprint: list<u8>, radius: u32, limit: u32) -> result<list<u8>, string>;
    log: func(level: u32, msg: string);
    now-ms: func() -> s64;
}
```

This remains open product work.

### 15.2 OpenClaw/Legacy One-Shot Parity

The legacy one-shot tool execution model and OpenClaw adapter parity remain separate
roadmap items. Current tool execution is per-call through the dispatcher.

---

## 16. Verification

### 16.1 Source Locations

| Component | Path |
|---|---|
| Builtin tool definitions | `crates/roko-std/src/tool/builtin/` |
| Static registry | `crates/roko-std/src/tool/registry.rs` |
| Handler dispatch | `crates/roko-std/src/tool/handlers.rs` |
| Sandbox config | `crates/roko-std/src/tool/sandbox_config.rs` |
| Plugin manifest, tiers, dependency resolution | `crates/roko-plugin/src/manifest.rs` |
| Tier and capability types | `crates/roko-core/src/plugin.rs` |
| Signed packages (relay/install) | `crates/roko-plugin/src/registry.rs` |
| Event sources/feedback | `crates/roko-plugin/src/lib.rs` |
| Plugin loading, declarative tool handlers | `crates/roko-cli/src/runner/extension_loader.rs` |
| Registry install and publish | `crates/roko-cli/src/runner/extension_registry.rs` |
| `roko config plugins` | `crates/roko-cli/src/commands/config_cmd.rs` |
| MCP client | `crates/roko-agent/src/mcp/` |
| Safety layer | `crates/roko-agent/src/safety/` |
| GitHub MCP tools | `crates/roko-std/src/tool/builtin/github.rs` |

### 16.2 Key Tests

[Tool Testing](depth/19-tools/tool-testing.md) lists the tests by subject. The ones this page
leans on:

- `builtin_count_matches` -- `ROKO_BUILTIN_TOOLS.len() == TOOL_COUNT`
- `no_duplicate_names` -- all tool names are unique
- `github_tool_catalog_entries` -- all 19 GitHub MCP tools present with correct source/category
- `agent_role_tool_permissions_follow_the_profiles` (roko-agent) -- what each role may do,
  from its profile through the tool policy; a role with neither a contract nor a profile gets
  nothing
- `validate_default_registry_has_no_issues` -- clean catalog parity
- `sandbox_tiers_form_ascending_permissiveness` -- tier ordering invariant
- `resolve_plugins_selects_highest_version_and_dependency_order` and
  `resolve_plugins_rejects_missing_dependencies_and_cycles` (roko-plugin) -- plugin resolution
- `rejects_capabilities_outside_effective_tier` (roko-plugin) -- the tier bounds a manifest's
  capabilities
- `signed_package_rejects_tampered_checksum` (roko-plugin) -- a package changed after signing
  fails validation
- `declarative_handler_rechecks_runtime_capabilities_before_spawn` (roko-cli) -- a plugin tool
  runs only with the call's grants

### 16.3 Invariants

1. `TOOL_COUNT` matches `ROKO_BUILTIN_TOOLS.len()` (`builtin_count_matches`).
2. Every local built-in tool has a handler (`handler_for`).
3. Every MCP tool has `ToolSource::Mcp { .. }` and is exempt from local handler checks.
4. `SandboxConfig::for_tier_level(n)` is at least as permissive as level `n-1`.
5. Plugin resolution is deterministic: dependencies first, then alphabetical order.
6. Signed packages with invalid signatures are rejected before any content is extracted.
7. No WASM hook runs: `WasmExtension::load` always fails.
8. No plugin tool command starts without OS confinement.

---

## 17. References

- **MCP Specification 2025-11-25** (Anthropic / Linux Foundation) -- Current protocol version.
  [spec](https://modelcontextprotocol.io/specification/2025-11-25)
- **MCP Specification 2025-03-26** -- Introduced Streamable HTTP, tool annotations.
  [changelog](https://modelcontextprotocol.io/specification/2025-03-26)
- **SkillReducer** (Gao et al. 2026) -- Compresses agent skills (48% shorter descriptions, 39% shorter bodies) while keeping or improving functional quality for 86% of 600 skills (§V). [arXiv:2603.29919](https://arxiv.org/abs/2603.29919)
- **ReAct** (Yao et al. 2023) -- Interleaved reasoning and tool actions.
  [arXiv:2210.03629](https://arxiv.org/abs/2210.03629)
- **OpenAPI 3.1.0** (OAI 2021) -- JSON Schema 2020-12 alignment.
  [spec](https://github.com/oai/openapi-specification/blob/main/versions/3.1.0.md)
- **AGNTCY Agent Directory** (Cisco 2025) -- Distributed tool discovery.
  [arXiv:2509.18787](https://arxiv.org/abs/2509.18787)

---

## Depth Files (v1/18 Preservation)

The following depth files from the v1 specification are preserved for reference. Each covers
a specific subsystem in detail.

| # | File | Title | Summary |
|---|---|---|---|
| 00 | [archive/v1/18-tools/00-tool-architecture.md](../archive/v1/18-tools/00-tool-architecture.md) | Tool Architecture | ToolDef pattern, ToolContext, ToolResult, three trust tiers, Capability<T>, speculation engine, event bus, DecisionCycleRecord |
| 01 | [archive/v1/18-tools/01-builtin-tools.md](../archive/v1/18-tools/01-builtin-tools.md) | Built-in Tools | 16 built-in tools, StaticToolRegistry, role-based filtering, module structure |
| 02 | [archive/v1/18-tools/02-tool-categories.md](../archive/v1/18-tools/02-tool-categories.md) | Tool Categories Taxonomy | 17 chain domain categories, prefix conventions, risk tier scale, profile-to-category mapping |
| 03 | [archive/v1/18-tools/03-chain-domain-tools.md](../archive/v1/18-tools/03-chain-domain-tools.md) | Chain Domain Plugin | 423+ DeFi tools, two-layer model, typed context, Alloy, Revm, mirage-rs |
| 04 | [archive/v1/18-tools/04-safety-hooks.md](../archive/v1/18-tools/04-safety-hooks.md) | Safety Hooks & Capability Tokens | Capability<T> flow, SafetyHook trait, 7-hook chain, WASM sandbox, TaintedString, audit trail |
| 05 | [archive/v1/18-tools/05-tool-profiles.md](../archive/v1/18-tools/05-tool-profiles.md) | Tool Profiles & Configuration | Domain profile bundles, 13 chain profiles, config hierarchy, env vars, error taxonomy |
| 06 | [archive/v1/18-tools/06-wallet-management.md](../archive/v1/18-tools/06-wallet-management.md) | Wallet Management | Three custody modes, WalletHandle, session keys (ERC-7715), wallet tools |
| 07 | [archive/v1/18-tools/07-tool-testing.md](../archive/v1/18-tools/07-tool-testing.md) | Tool Testing Strategy | Four-layer testing: SessionShim, unit, property-based, evaluation, red-team |
| 08 | [archive/v1/18-tools/08-service-integrations.md](../archive/v1/18-tools/08-service-integrations.md) | Service Integrations | Three-layer architecture, chain services, operations adapters |
| 09 | [archive/v1/18-tools/09-mcp-architecture.md](../archive/v1/18-tools/09-mcp-architecture.md) | MCP Architecture | JSON-RPC 2.0, stdio transport, tool converter, dynamic registry, capabilities |
| 10 | [archive/v1/18-tools/10-mcp-github.md](../archive/v1/18-tools/10-mcp-github.md) | roko-mcp-github | 17 GitHub tools with full JSON Schema |
| 11 | [archive/v1/18-tools/11-mcp-slack.md](../archive/v1/18-tools/11-mcp-slack.md) | Slack MCP server (built, never wired, deleted 2026-09-21 in `244f564e1`) | 8 Slack tools, Socket Mode, Block Kit |
| 12 | [archive/v1/18-tools/12-mcp-scripts.md](../archive/v1/18-tools/12-mcp-scripts.md) | Scripts MCP server (built, never wired, deleted 2026-09-21 in `244f564e1`) | Config-driven tool wrappers, scripts.toml format |
| 13 | [archive/v1/18-tools/13-mcp-stdio.md](../archive/v1/18-tools/13-mcp-stdio.md) | roko-mcp-stdio | McpToolHandler trait, McpServerBuilder, protocol handler |
| 14 | [archive/v1/18-tools/14-plugin-sdk.md](../archive/v1/18-tools/14-plugin-sdk.md) | Plugin SDK | Five-tier SPI, manifest shape, examples |
| 15 | [archive/v1/18-tools/15-event-sources.md](../archive/v1/18-tools/15-event-sources.md) | Event Sources | Cron, FileWatch, webhooks, dispatch loop |
| 15-16 | [archive/v1/18-tools/15-16-agent-templates.md](../archive/v1/18-tools/15-16-agent-templates.md) | Agent Templates | 18 templates with full system prompts and triggers |
| 16 | [archive/v1/18-tools/16-plugin-loading.md](../archive/v1/18-tools/16-plugin-loading.md) | Plugin Loading | Discovery-first loader, profile composition, sandbox selection |
