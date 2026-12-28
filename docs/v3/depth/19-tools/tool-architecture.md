# Tool Architecture

> Depth file for [19-TOOLS-PLUGINS](../../19-TOOLS-PLUGINS.md) -- the ToolDef pattern,
> permission flags and categories, ToolResult, ToolContext, tool composition, and the
> cognitive loop integration.

---

## 1. The ToolDef Pattern

Every tool roko-std ships is a module whose `tool_def()` builds its `ToolDef`, the canonical
declaration of a tool: name, description, parameter schema, category, permission flags,
limits and source provenance. `ToolDef` does not hold the handler that runs the tool
(`ToolHandler`, section 3).

### 1.1 Core Struct

```rust
// crates/roko-core/src/tool/def.rs
pub struct ToolDef {
    pub name: String,                 // snake_case, or <namespace>.<tool>
    pub description: String,          // LLM-facing: when to call, what it returns
    pub parameters: ToolSchema,       // JSON Schema for the arguments
    pub category: ToolCategory,       // what it touches; no runtime decision reads it
    pub permission: ToolPermission,   // the capabilities it needs
    pub timeout_ms: u64,              // wall-clock limit per call
    pub concurrency: ToolConcurrency, // Serial or Parallel within a turn
    pub idempotent: bool,             // a repeated identical call changes nothing more
    pub source: ToolSource,           // Builtin, Std, Mcp, WebSearch, Retrieval or Plugin
    pub metadata: Option<serde_json::Value>, // source-specific, e.g. MCP annotations
}
```

`ToolDef::new(name, description, category, permission)` fills in the rest with defaults: an
open object schema, 60 seconds, `Parallel`, not idempotent, `Builtin`.

### 1.2 ToolPermission Flags

```rust
pub struct ToolPermission {
    pub read: bool,
    pub write: bool,
    pub exec: bool,
    pub git: bool,
    pub network: bool,
}
```

Each flag is `true` when the tool needs that capability. `ToolPermission::satisfied_by`
checks the flags against a grant (`ToolPermissions`); a flag the tool does not set is not
checked, so a tool with no flags runs under any grant. Named constructors:

| Constructor | Flags set | roko's tools |
|---|---|---|
| `read_only()` | `read` | `read_file`, `grep`, `glob`, `ls` |
| `writes()` | `read`, `write` | `write_file`, `edit_file`, `multi_edit`, `apply_patch`, `notebook_edit`, `task` |
| `executes()` | `read`, `exec` | `bash`, `run_tests` |
| `writes_and_executes()` | `read`, `write`, `exec` | none |
| `git_ops()` | `read`, `write`, `exec`, `git` | none |
| `networked()` | `read`, `network` | `web_fetch`, `web_search` |
| `default()` | none | `todo_write`, `exit_plan_mode` |

### 1.3 ToolCategory Taxonomy

| Category | What the tool touches | roko's tools |
|---|---|---|
| `Read` | Reads, globs or searches files without changing them | `read_file`, `glob`, `grep`, `ls` |
| `Write` | Writes or edits files in the worktree | `write_file`, `edit_file`, `multi_edit`, `apply_patch` |
| `Exec` | Runs shell commands or subprocesses | `bash`, `run_tests` |
| `Git` | Git operations | none |
| `Network` | Outbound network requests | `web_fetch`, `web_search` |
| `Meta` | Task delegation, plan mode, the agent's todo list | `task`, `todo_write`, `exit_plan_mode` |
| `Notebook` | Notebook (`.ipynb`) cells | `notebook_edit` |
| `Mcp` | Served by an MCP server | the `github.*` tools |

The category describes; the permission flags decide. [Tool Categories](tool-categories.md)
has the category and flags of every tool roko ships, MCP, plugin and chain tools included.

### 1.4 ToolSource Provenance

```rust
pub enum ToolSource {
    Builtin,                                                    // compiled into roko (the default)
    Std,                                                        // one of roko-std's own sixteen
    Mcp { server: String },                                     // discovered from an MCP server
    WebSearch { provider: String, config: serde_json::Value },  // a provider's native web search
    Retrieval { knowledge_id: String },                         // a provider's native retrieval
    Plugin { name: String },                                    // declared by a plugin manifest
}
```

MCP-sourced tools are dispatched through an external MCP client and are exempt
from local handler checks in `validate_tool_catalog()`. roko-std marks its own sixteen `Std`;
the tool policy treats a tool as roko-std's by that mark, never by its name.

---

## 2. ToolResult Format

A tool returns a `ToolResult` (`crates/roko-core/src/tool/call.rs`):

```rust
pub enum ToolResult {
    Ok {
        content: Vec<ToolResultContent>, // Text { text } or Image { media_type, data }
        is_structured: bool,             // the text is a JSON document
        artifacts: Vec<Artifact>,        // side-channel files, images, diffs
    },
    Err(ToolError),
}
```

Its constructors are `text`, `structured`, `with_artifacts`, `with_image`, `with_content` and
`err`. The result goes back to the model in the same turn, in the backend's own tool-result
shape. Nothing compares a result with an expected outcome: what a turn changed is judged
afterwards by the task's checks ([07-GATES](../../07-GATES.md)).

---

## 3. ToolContext

A handler implements `ToolHandler` (`crates/roko-core/src/tool/handler.rs`), whose
`execute` gets the call and a `ToolContext`. The dispatcher builds one context per call. It
has no domain-specific fields; it carries:

- `worktree_path`, the root a call may touch, and `immune_root_path`, the workspace root
  where isolation, rate-limit and quarantine state outlives a disposable worktree;
- `timeout`, from the tool's `timeout_ms`, and `max_timeout`, the most a call that asks for
  its own budget (`bash`'s and `run_tests`' `timeout_ms`) may get;
- `capabilities`, the `ToolPermission` grant the call runs under, and the task's
  `allowed_tools` and `denied_tools`;
- `env_passthrough`, the variables `bash` and `run_tests` may inherit beyond what the gate
  policy admits (`[agent] env_passthrough`);
- the audit, trace and metrics sinks, the cancel token, the log of external actions, the
  turn's taint level (it only rises) and the correlation envelope that ties the call to its
  run, task, attempt, turn and agent.

---

## 4. Tools in the Cognitive Loop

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

The VERIFY step runs after the agent's turn, on what its tool calls changed: the agent acts
via tools, the task's checks verify, and the policies adapt.

---

## 5. Tool Composition Patterns

Tools compose into three patterns:

**Sequential (pipe):** output of A feeds input of B.
```
read_file -> grep -> edit_file
```

**Parallel (fan-out):** multiple tools execute concurrently, results merged.
```
web_search("rust async") -+-> merge -> compose_answer
web_search("tokio guide") -+
```

**Iterative (loop):** repeated calls until a condition is met.
```
loop { edit_file -> run_tests -> if pass then break }
```

The predominant composition in Roko agents is ReAct (Yao et al. 2023):
interleaved reasoning traces and tool actions. The LLM decides at each step
which tool to call based on prior observations. No explicit pipeline
definition is needed -- the LLM is the pipeline controller.

---

## 6. Tool Audit Methodology

Tool surface reduction follows the SkillReducer methodology (Gao et al. 2026, arXiv:2603.29919). SkillReducer compresses skills (48% shorter descriptions, 39% shorter bodies) with functional quality kept or improved for 86% of 600 skills (§V); pruning whole tools is Roko's extension. Roko prunes
what a model is offered, not what is registered:

- **Narrowed offers** -- an agent of roko's own tool loop gets its run's catalog less the
  tools its contract forbids or leaves out of its allowlist, capped at the model's tool
  ceiling (`tool_registry_for_options`, `crates/roko-agent/src/provider/openai_compat.rs`); a
  CLI agent gets the same narrowing as its CLI's own tool flags
- **One policy per call** -- `EffectiveToolPolicy` refuses, call by call, what the role may not
  run ([Tool Profiles](tool-profiles.md)); no profile or category loads tools
- **Catalog validation** -- `validate_tool_catalog()` detects unhandled tools,
  duplicates, missing handlers, and deprecated entries

---

## 7. LLM-Optimized Descriptions

Tool descriptions serve two audiences: the LLM selecting which tool to call,
and the LLM filling in parameters.

**Selection guidance** (the `description` field):
- Starts with the tool's purpose in a single phrase
- Lists specific intents that map to this tool
- States what it does NOT do (disambiguates from similar tools)

**Anti-patterns** that degrade tool selection accuracy:
- Generic descriptions ("interact with files")
- Missing parameter docs
- Ambiguous scope between similar tools
- Response payloads exceeding ~25,000 tokens

---

## 8. Schemas on the Wire

A tool's schema is its `ToolDef::parameters`, a `ToolSchema` wrapping a JSON Schema object
that each tool's `tool_def()` writes by hand (`serde_json::json!`); no schema is derived from
Rust types. The translators in `crates/roko-agent/src/translate/` and the provider adapters
put it where each backend expects it:

| roko (`ToolDef`) | Anthropic API | OpenAI-compatible | MCP |
|---|---|---|---|
| `name` | `name` | `function.name`, sanitized for the API | `name` |
| `description` | `description` | `function.description` | `description` |
| `parameters` | `input_schema` | `function.parameters` | `inputSchema` |

The Claude CLI owns its tools' schemas: roko passes it tool names only (`--tools`, in
Claude's names), so for that backend roko's schema serves client-side validation alone.

---

## 9. Source Locations

| Component | Path |
|---|---|
| ToolDef, ToolPermission, ToolCategory, ToolSource | `crates/roko-core/src/tool/def.rs` |
| ToolResult | `crates/roko-core/src/tool/call.rs` |
| ToolHandler, ToolContext | `crates/roko-core/src/tool/handler.rs` |
| ToolRegistry trait | `crates/roko-core/src/tool/registry.rs` |
| Builtin definitions | `crates/roko-std/src/tool/builtin/` |
| Static and dynamic registries | `crates/roko-std/src/tool/registry.rs` |
| Handler dispatch | `crates/roko-std/src/tool/handlers.rs` |
| Sandbox config | `crates/roko-std/src/tool/sandbox_config.rs` |
| MCP client | `crates/roko-agent/src/mcp/` |
| Safety layer | `crates/roko-agent/src/safety/` |

---

*Derived from: v1/18-tools/00-tool-architecture.md. Chain-specific content
(Capability<T> tokens, Revm simulation, Alloy providers) moved to the chain
domain plugin documentation. Death/mortality framing removed.*
