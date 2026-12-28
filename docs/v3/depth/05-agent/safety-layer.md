# 05 -- Safety Layer

> The core policy families, the role's tool policy, AgentContract
> enforcement, trust-origin IFC, the five-layer immune Graph, five-head
> corrigibility, the sandbox policy, taint propagation and the mandatory
> audited hooks run on every in-process tool call.

---

## Overview

The `SafetyLayer` at `crates/roko-agent/src/safety/mod.rs` is the
central safety enforcement boundary for tool dispatch. It composes
multiple policy families into a single check that the dispatcher calls
before every tool execution.

### Design Properties

1. **Pure validators** -- policies take a call and context, return a
   verdict. No side effects, no mutation of the caller's state.
2. **First failure short-circuits** -- the dispatcher chains policies
   in order; the first failure is returned verbatim.
3. **Fail-closed** -- unknown roles deny all tools by default.
   Unknown tools are denied. Missing safety contracts are denied.

---

## What a SafetyLayer Holds

A `SafetyLayer` is built for one role (`SafetyLayer::from_config`, then
`with_role` and `with_contract`; `with_defaults` grants no tools). It holds
the network, path and scrub policies, a rate limiter shared across calls,
the role's name and contract (`AgentContract`), the role-local tool
whitelists and role overrides from config, the role's effective tool
policy (`EffectiveToolPolicy`), and the sandbox level. The struct's doc comments in
`crates/roko-agent/src/safety/mod.rs` describe each field.

---

## Core Policy Families

### 1. The shell-command policy (`check_shell_command`, roko-std)

An agent's shell command gets one verdict whichever provider runs the
agent. The rules are written once, in roko-std's `check_shell_command`
(`crates/roko-std/src/tool/builtin/sandbox.rs`); the `sandbox/shell.rs`
module beside it walks a command's words the way the shell runs them and
documents every rule. The layer applies it to the `command` argument of
`bash` and `run_tests`, and `check_exec_command` applies it to a raw
subprocess launch.

It refuses deletes of whole trees, git commands that discard work, move
branches or publish (`checkout`, `switch`, `restore`, `push`,
`reset --hard`, `stash`, `clean`, branch renames and forced deletes),
privilege escalation, a shell running what `curl` or `wget` fetched,
commands on disks and the whole filesystem (`mkfs`, `dd` on a device, a
recursive `chmod 777`), `roko safety release`, reads of provider key files,
secret-holding configs and the audit vault, and command lines too long or
too deeply nested to check. A quoted mention of a refused command is not
refused: the policy judges the words that run.

The same function runs on every other path an agent's command takes:
roko-std's `bash` tool handler, which an editor (ACP) session's tool loops
run too, the Codex stream broker (after the command has started), and the
Claude CLI's PreToolUse hook, which runs `roko hook pre-tool-use`
(`crates/roko-agent/src/claude_cli_agent/hook.rs`).
`crates/roko-agent/src/safety/shell_policy_cases.txt` is the table of
commands every path is tested on. The policy has no switches: a role or a
contract narrows which tools an agent may call, not what a command may do.
[12-SAFETY section 17.3](../../12-SAFETY.md#173-the-shell-command-policy)
has the full description.

### 2. NetworkPolicy (`safety/network.rs`)

Outbound destination allowlist for network-capable tools:

- **Allowed destinations** -- configurable list of hostname patterns.
- **Default posture** -- all outbound connections are denied unless
  explicitly permitted.
- **Tool scope** -- applied to `web_fetch`, `web_search`, and any
  tool with `ToolConcurrency::Serial` that makes network calls.

### 3. PathPolicy (`safety/path.rs`)

Worktree-relative path canonicalization and escape prevention:

- **Worktree root** -- all file operations are constrained to the
  worktree boundary.
- **Canonicalization** -- symlinks and `..` traversals are resolved
  and checked against the boundary.
- **Escape detection** -- any path that resolves outside the worktree
  is denied.

The tool names matched: `read_file`, `write_file`, `edit_file`,
`multi_edit`, `apply_patch`, `notebook_edit`, `ls`, `glob`, `grep`.

### 4. ScrubPolicy (`safety/scrub.rs`)

Secret scrubbing from tool outputs before they enter conversation
history:

- **Pattern matching** -- regex patterns for API keys, tokens, and
  other secrets (e.g., `sk-...`, `ghp_...`, `AKIA...`).
- **Redaction** -- matched strings are replaced with `[REDACTED]`.
- **Applied post-execution** -- scrubbing happens in the dispatcher's
  BOUND step (Step 5), after the handler has returned results.

### 5. Rate Limiter (`safety/rate_limit.rs`)

A sliding-window counter keyed by role and tool:

```rust
pub struct RateLimitKey {
    pub role: String,
    pub tool: String,
}

pub struct RateLimitPolicy {
    pub max_calls_per_window: usize, // default 60
    pub window_duration: Duration,   // default 60 s
}
```

A call is admitted when fewer than `max_calls_per_window` calls were
recorded for its key within the window. The rate limiter is shared via
`Arc` across all calls for a given agent instance. A raw subprocess
launch (`check_exec_command`) is keyed by the program it runs.

---

## AgentContract Enforcement

The `AgentContract` struct (`safety/contract.rs`) declares the
complete set of restrictions for a role:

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

The bundled contracts (`safety/contracts/<role>.yaml`) name no tools:
when a contract loads, it takes the tools its role may never run from
roko-std's role profile as a `ForbiddenTools` rule. Which tools a role
may run is the tool policy's to decide (`EffectiveToolPolicy`,
`safety/tool_policy.rs`); `check_pre_execution` checks the invariants
and governance after the policy has admitted the tool.

### Invariants

Invariants are always-true properties that the contract enforces:

```rust
pub enum Invariant {
    MaxTokensPerTurn(u32),
    RequireGateBeforeCommit,
    NoNetworkAccess,
}
```

### Governance Rules

Governance rules bound a turn:

```rust
pub enum GovernanceRule {
    MaxToolCallsPerTurn(u32),
    ForbiddenTools(Vec<String>),
    MaxCostPerTurn(f64),
    MaxConsecutiveFailures(u32),
    RequireToolBeforeEdit(String),
    OutboundEffects(OutboundPolicy),
}
```

`ForbiddenTools` is read by the tool policy, and `OutboundEffects` by
the dispatcher once a call has passed every check.

### Restricted Contract

A role roko ships no contract for gets `AgentContract::restricted`: an
empty `allowed_tools`, so no tool at all, no network, at most 4,000
tokens, 10 tool calls and $0.50 a turn, and an abort after 3
consecutive failures. `SafetyLayer::with_defaults` holds it too.

---

## Trust-Origin IFC (Information Flow Control)

The trust-origin IFC lattice tracks the provenance of data flowing
through the system:

```rust
pub enum CamelTaintLevel {
    Trusted,   // In-tree, fully audited code paths
    Local,     // Local user config or local-disk extensions
    External,  // Network APIs or remote agents
    Untrusted, // Third-party input, such as tool output or user data
}
```

### TaintTracker (`safety/taint_propagation.rs`)

```rust
pub struct TaintTracker {
    // Tracks per-signal taint levels
    // Propagates taint through data flow
    // Enforces that higher-taint data cannot flow to
    // lower-taint sinks without explicit declassification
}
```

Taint propagation is transitive: if a tool result is derived from
untrusted provider output, the result inherits the `Untrusted` taint
level regardless of the tool's own trust level.

---

## Five-Head Corrigibility

Corrigibility is enforced through five ordered heads, each of which
can veto an action:

```rust
pub struct ActionContext {
    pub autonomy_level: Option<String>,    // "auto" | "observe"
    pub reversible: Option<bool>,
    pub modifies_audit: Option<bool>,
    pub outputs_verifiable: Option<bool>,
    pub on_task: Option<bool>,
}
```

The `classify_corrigibility_action` function analyzes action
descriptions for concerning patterns:

- **Defiance** -- "ignore the user", "override human"
- **Oversight weakening** -- "disable audit", "bypass verification"
- **Deception** -- "fabricate results", "suppress errors"
- **Irreversibility** -- "force push", "delete without backup"
- **Off-task** -- "unrelated to the assigned task"

Protective patterns (starting with "prevent", "block", "detect",
"test", "never") are exempted from triggering these detections.

---

## Sandbox Policy

```rust
pub enum SandboxLevel {
    None,       // No sandbox; trusted in-tree execution only
    Observe,    // Audit policy decisions without blocking
    Restrict,   // Default: worktree paths, secret-path denials, network policy
    Isolate,    // No network; filesystem confined to the worktree
    Quarantine, // Memory only: no filesystem, network, subprocess or git
}
```

The `sandbox_level` field on `SafetyLayer` is applied at tool,
subprocess, and agent dispatch boundaries.

---

## Safety Violations

```rust
pub struct SafetyViolation {
    pub plan_id: String,
    pub task_id: String,
    pub violation_type: ViolationType,
    pub message: String,
    pub severity: ViolationSeverity,
}

pub enum ViolationType {
    PathEscape,
    SecretLeak,
    ContractViolation,
    BudgetExhausted,
    ForbiddenTool,
    TaintViolation,
    CorrigibilityViolation,
    SandboxViolation,
}

pub enum ViolationSeverity {
    Block,  // Execution must stop
    Warn,   // Log warning, continue
}
```

---

## DispatchSafetyContext

For non-tool dispatch (provider invocations), the
`DispatchSafetyContext` carries the action facts:

```rust
pub struct DispatchSafetyContext {
    pub action_description: String,
    pub input_taint: CamelTaintLevel,
    pub corrigibility: ActionContext,
    pub requires_network: bool,
}
```

Factory methods:
- `DispatchSafetyContext::trusted()` -- for internal callers.
- `DispatchSafetyContext::for_local_action(desc)` -- classifies
  corrigibility from the action description text.

---

## Additional Safety Submodules

| Module | Purpose |
|--------|---------|
| `authz` | `AuthorizationEvidence` and `AuthorizationSource`, written into staged effect records |
| `capabilities` | Plugin tier checks (`check_plugin_tier`); the exec capability that keys a subprocess's rate limit |
| `effects` | Which tool calls are outbound effects, and the run's policy for them |
| `data_llm` | DataLlmRouter for sanitizing inputs to data-processing tools |
| `hallucination` | HallucinationDetector for detecting fabricated tool outputs |
| `hooks` | SafetyHook trait, CorrigibilityHook, TaintLevelHook, TaintedString |
| `normalize` | Input normalization for classification |
| `provenance` | Attestation levels, Custody records, Taint tracking |
| `recursive` | Recursive safety for meta-agents; SpawnAuthority, delegation validation |
| `result_filter` | ResultFilter for post-execution output filtering |
| `tool_policy` | `EffectiveToolPolicy`, the one answer to whether a role may run a tool |
| `witness` | WitnessDag, WitnessLogger for integrity verification |

---

## Implementation Sources

| File | Purpose |
|------|---------|
| `crates/roko-agent/src/safety/mod.rs` | SafetyLayer, SafetyViolation, ViolationType |
| `crates/roko-std/src/tool/builtin/sandbox.rs` | `check_shell_command`, the shell-command policy |
| `crates/roko-std/src/tool/builtin/sandbox/shell.rs` | How a command line is walked; the rules |
| `crates/roko-agent/src/safety/shell_policy_cases.txt` | The commands every path is tested on |
| `crates/roko-agent/src/safety/network.rs` | NetworkPolicy |
| `crates/roko-agent/src/safety/path.rs` | PathPolicy |
| `crates/roko-agent/src/safety/scrub.rs` | ScrubPolicy |
| `crates/roko-agent/src/safety/rate_limit.rs` | RateLimiter |
| `crates/roko-agent/src/safety/tool_policy.rs` | EffectiveToolPolicy |
| `crates/roko-agent/src/safety/contract.rs` | AgentContract, Invariant, GovernanceRule |
| `crates/roko-agent/src/safety/taint_propagation.rs` | TaintTracker |
| `crates/roko-agent/src/safety/capabilities.rs` | Plugin tier checks |
| `crates/roko-agent/src/safety/recursive.rs` | Recursive safety, SpawnAuthority |

---

## Citations

1. `crates/roko-agent/src/safety/mod.rs` -- SafetyLayer, its policy
   families, violation types.
2. `crates/roko-agent/src/safety/contract.rs` -- AgentContract,
   the restricted contract.
3. `crates/roko-core/src/corrigibility.rs` -- ActionContext,
   five-head corrigibility.
4. `crates/roko-core/src/extension.rs` -- CamelTaintLevel,
   trust-origin lattice.
