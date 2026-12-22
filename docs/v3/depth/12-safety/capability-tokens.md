# Capability Tokens

> **v3 depth file** -- `/docs/v3/depth/12-safety/capability-tokens.md`
> Canonical source: v1 `docs/archive/v1/11-safety/01-capability-tokens.md`
> Status: **Design only**. roko does not implement capability tokens. What a role's agent may
> run is decided by the tool policy ([Permits and Allowlists](permits-allowlists.md)); this
> page is the research background for a compile-time alternative.

---

## 1. The Problem: Runtime Checks Alone Are Not Sufficient

The standard agent safety pattern: the LLM proposes a tool call, a safety hook checks
it, blocks if it violates policy. roko does this with the role's tool policy
(`EffectiveToolPolicy`) and the `SafetyLayer` checks, which the dispatcher runs before any
handler. The limitation is that this is a runtime guard. If the hook has a bug, if the hook
chain is bypassed by an unexpected code path, if a race condition opens a window between
check and execution, the tool may still execute.

Dennis and Van Horn (1966) established capability-based security: access rights should be
unforgeable tokens verified at the type level, not runtime guards. The WASM Component
Model (Haas et al. 2017) instantiates this for sandboxed execution.

---

## 2. Design: Compile-Time Capability<T>

The design uses Rust's ownership system for four properties:

**Unforgeability.** The `Capability<T>` constructor is `pub(crate)`. No code outside the
safety module can create one. No `Default`, `Clone`, or `Copy` implementation.

**Single-use.** When passed to `execute_write()`, Rust's move semantics transfer
ownership. The caller no longer has the capability. Double-spending is a compile error.

**Type-safety.** `Capability<SwapTool>` cannot be used with `execute_write()` on a
`DepositTool`. `PhantomData<T>` binds the token to a specific tool type.

**Temporal validity.** The `expires_at` field provides runtime temporal bounds.

```rust
pub struct Capability<T> {
    pub value_limit: f64,
    pub expires_at: u64,
    pub policy_hash: [u8; 32],
    pub permit_id: String,
    _marker: PhantomData<T>,
}
```

### Three tool tiers

| Tier | Trait | Capability requirement |
|------|-------|----------------------|
| 1 (Read) | `ReadTool` | None -- cannot modify state |
| 2 (Write) | `WriteTool` | `Capability<Self>` consumed on execution |
| 3 (Privileged) | `PrivilegedTool` | `Capability<Self>` plus `OwnerApproval` |

---

## 3. Interaction with Speculative Execution

Under this design, speculation could run only Tier 1 (read-only) tools. Speculating on a
Tier 2 tool would be impossible to write:

```rust
// This compiles -- read tools need no capability:
async fn speculate_read(tool: &dyn ReadTool) {
    let _ = tool.execute_read(serde_json::Value::Null).await;
}

// This does NOT compile -- no way to construct the Capability:
// async fn speculate_write(tool: &dyn WriteTool) {
//     tool.execute_write(serde_json::Value::Null, ???).await;
//     //                                          ^^^ no capability
// }
```

---

## 4. What roko Has Instead

- **The tool policy.** `EffectiveToolPolicy` (`crates/roko-agent/src/safety/tool_policy.rs`)
  decides once per call whether the role may run the tool: the names its contract and task
  deny or allow, the role's `tools` globs, and the capabilities (`ToolPermission`: read,
  write, exec, git, network) the tool needs. See [Permits and Allowlists](permits-allowlists.md).
- **Plugin tiers.** `check_tool_tier` holds an MCP server's tools to the server's trust tier,
  reading what each tool needs from its annotations, never its name: roko's own tool loops hold
  each server of an MCP config to its configured `tier`, `sandboxed` when it sets none
  (`McpHandlerResolver`), and an editor session's own tool loops hold the MCP servers its editor
  attaches to `sandboxed`, which permits only tools annotated read-only and closed-world
  ([12-SAFETY section 3.2](../../12-SAFETY.md#32-plugin-tier-enforcement)).
- **Non-widening grants.** A meta-agent's grant may not exceed its parent's;
  `validate_delegation_at` (`crates/roko-agent/src/safety/recursive.rs`) refuses one that
  does ([Loop Detection](loop-detection.md)).

---

## Academic References

| Paper | Contribution |
|---|---|
| Dennis & Van Horn (1966) | Capability-based security -- unforgeable tokens |
| Haas et al. (2017) | WASM Component Model -- sandboxed capabilities |
| Lampson (1974) | Protection -- formal access control model |
| Levy (1984) | Capability-Based Computer Systems |
| Miller et al. (2003) | Robust Composition -- object-capability patterns |
| Watson et al. (2015) | CHERI -- hardware-enforced capabilities |
