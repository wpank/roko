# Permits and Allowlists

> **v3 depth file** -- `/docs/v3/depth/12-safety/permits-allowlists.md`
> Canonical source: v1 `docs/archive/v1/11-safety/04-permits-allowlists.md`
> Status: **Shipping**. Role-based permissions, task-level tool filters, and
> `AgentContract` tool policy are live. Unknown roles deny all tools.

---

## 1. Three-Level Permission Model

The Roko tool permission system operates at three levels that compose conjunctively:

1. **Role-based permissions** -- each agent role has capability flags.
2. **Tool-level requirements** -- each tool declares what permissions it needs.
3. **Task-level filters** -- individual tasks restrict which tools are available.

A tool call succeeds only if the role grants the required permissions AND the tool is
not on the task's deny list AND (if an allow list exists) the tool is on the allow list.

One type puts the three together for each call: `EffectiveToolPolicy`
(`crates/roko-agent/src/safety/tool_policy.rs`), which the dispatcher asks once, before
any hook or handler. A tool that is not one of roko-std's fifteen (an MCP server's, a
plugin's) needs what the role's own profile grants as well as what the tool loop grants,
unless the contract's own allow list or `[agent.roles.<role>] tools` names it exactly: a
role grants a capability when it may run every roko-std tool that needs it. A glob, and the
task's allow list, which a model writes into the plan, only narrow.

---

## 2. ToolPermission

The `ToolPermission` struct declares what a tool requires:

```rust
pub struct ToolPermission {
    pub read: bool,
    pub write: bool,
    pub exec: bool,
    pub git: bool,
    pub network: bool,
}
```

Convenience constructors:

```rust
impl ToolPermission {
    pub fn read_only() -> Self {
        Self { read: true, write: false, exec: false, git: false, network: false }
    }
    pub fn writes() -> Self {
        Self { read: true, write: true, exec: false, git: false, network: false }
    }
    pub fn full() -> Self {
        Self { read: true, write: true, exec: true, git: true, network: true }
    }
}
```

### Satisfaction check

```rust
impl ToolPermission {
    pub fn satisfied_by(&self, granted: &ToolPermissions) -> bool {
        (!self.read || granted.read)
            && (!self.write || granted.write)
            && (!self.exec || granted.exec)
            && (!self.git || granted.git)
            && (!self.network || granted.network)
    }
}
```

When permission check fails, the dispatcher emits an audit Signal with phase
`permission` and status `denied`.

---

## 3. Role Permission Matrix

| Role | read | write | exec | git | network | Rationale |
|------|------|-------|------|-----|---------|-----------|
| Implementer | yes | yes | yes | yes | no | Write code, run builds, commit |
| Auditor | yes | no | yes | no | no | Review code, run analysis |
| Researcher | yes | no | no | no | yes | Read code, query external |
| Planner | yes | no | no | no | no | Read plans and state only |
| Reviewer | yes | no | yes | no | no | Read code, run verification |

The default policy is deny-by-default. Unknown roles deny all tools.

---

## 4. Task-Level Tool Filters

### Allowed tools

When `allowed_tools` is set on the `ToolContext`, only tools in this list can execute.
All others return `ToolError::PermissionDenied`.

Use cases:
- Read-only audit: restrict Implementer to `read_file`, `glob`, `grep`.
- Git-only: limit to `git_status`, `git_diff`, `git_log`.
- Test-only: allow only `bash` and `read_file`.

### Denied tools

When `denied_tools` is set, tools in this list are blocked regardless of role permissions.

Use cases:
- Block `bash` during review.
- Block `write_file` during analysis.
- Block network tools during offline tasks.

### Evaluation order

`ToolDispatcher::dispatch` (`crates/roko-agent/src/dispatcher/mod.rs`) decides whether a
role may run a tool before any hook or handler:

1. **Schema validation** -- check arguments against JSON schema.
2. **Tool existence** -- an unregistered name is an unknown tool and is refused.
3. **The tool policy** -- `EffectiveToolPolicy` puts the deny lists, the allow lists and
   the capability check together and refuses the call when any of them does. A denial
   always wins.

The hooks, the `SafetyLayer` (`check_pre_execution_with_def`: sandbox level, corrigibility,
the contract's taint ceiling, rate limits, the shell policy, network, path, and the
contract's invariants and governance), the immune controls and the outbound-effect policy
follow.

---

## 5. AgentContract Tool Policy

The role's contract is one of the sources the tool policy reads:

```rust
pub struct AgentContract {
    pub role: String,
    pub invariants: Vec<Invariant>,
    pub governance: Vec<GovernanceRule>,
    pub recovery: Vec<RecoveryAction>,
    pub allowed_tools: Option<Vec<String>>,
    pub allowed_tools_from_task: bool,
    pub max_taint_level: CamelTaintLevel,
}
```

- The tools the role may never run are a `GovernanceRule::ForbiddenTools` rule, which the
  contract takes from roko-std's role profile when it loads; the bundled YAML names no tools.
- `allowed_tools`, when set, is a list the tool must be on. Its exact names also let an MCP
  server's or a plugin's tool run without the role's own grant, unless the list is a task's:
  a Graph task's `allowed_tools` becomes the run's contract's list when the role's contract
  has none, marked `allowed_tools_from_task`, and then only narrows.
- A role with no bundled contract gets `AgentContract::restricted`, whose empty
  `allowed_tools` refuses every tool.

---

## 6. Tool Registry and Definitions

Every tool is registered via a `ToolDef`:

```rust
pub struct ToolDef {
    pub name: String,
    pub description: String,
    pub category: ToolCategory,
    pub permission: ToolPermission,
    pub concurrency: ToolConcurrency,
    pub schema: Option<serde_json::Value>,
}
```

### Tool categories

```rust
pub enum ToolCategory {
    Read,       // read_file, glob, grep
    Write,      // write_file, edit_file
    Shell,      // bash
    Git,        // git operations
    Network,    // web_fetch, web_search
    Meta,       // list_tools, show_plan
    Custom,     // user-defined tools
}
```

### Concurrency policy

```rust
pub enum ToolConcurrency {
    Parallel,  // Safe to run concurrently (read_file, glob)
    Serial,    // Must run sequentially (bash, write_file)
}
```

`ToolDispatcher::dispatch_batch()` groups calls by concurrency: `Parallel` tools
run via `join_all`, `Serial` tools run sequentially.

---

## 7. Configuration

An operator narrows a role's tools in `roko.toml`, with globs (`*` matches any run of
characters):

```toml
[agent.roles.reviewer]
tools = ["read_file", "grep", "glob", "git_*"]
```

The list binds on top of the contract and the task: a tool must be on it as well. The
sandbox level is `[runner] sandbox_level` (`restrict` by default). roko has no `[safety]`
section: the shell policy has no switches, and the network and rate-limit policies take
their defaults.

---

## 8. Integration with Plan Execution

The runner assigns roles and permissions when dispatching agents:

1. Each task in a plan has an assigned role.
2. The role determines `ToolPermissions`.
3. The task may specify additional tool filters.
4. `RoleSystemPromptSpec` generates a system prompt including available tools.

---

## 9. Fail-Closed Behavior

The permission system fails closed at every decision point:

- Unknown tool names: denied.
- Missing permission flags: the unflagged capability is treated as denied.
- No allow list, with a deny list: the deny list applies, and the other tools need the
  capabilities the role grants.
- Neither list: every tool the role's capabilities cover.
- Role not recognized: all tools denied.
- A tool outside roko-std's own (an MCP server's, a plugin's) that neither the contract's own
  allow list nor `[agent.roles.<role>] tools` names exactly: it needs what the role's own
  profile grants, whatever globs or the task's list say.
- A tool under one of roko-std's names that roko-std did not define: it is not roko-std's, so
  it needs what the role's own profile grants, and roko-std's registry refuses it.

---

## Academic References

| Paper | Contribution |
|---|---|
| Dennis & Van Horn (1966) | Capability-based security |
| Saltzer & Schroeder (1975) | Principle of least privilege |
| Anderson (2008) | Security Engineering -- access control |

---

## Implementation References

| Component | Location |
|---|---|
| ToolPermission | `crates/roko-core/src/tool/def.rs` |
| ToolDef | `crates/roko-core/src/tool/def.rs` |
| EffectiveToolPolicy | `crates/roko-agent/src/safety/tool_policy.rs` |
| ToolDispatcher | `crates/roko-agent/src/dispatcher/mod.rs` |
| SafetyLayer | `crates/roko-agent/src/safety/mod.rs` |
| AgentContract | `crates/roko-agent/src/safety/contract.rs` |
| Role tool profiles | `crates/roko-std/src/roles.rs` |
