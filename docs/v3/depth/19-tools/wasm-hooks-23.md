# WASM Hooks (All 23)

> Depth file for [19-TOOLS-PLUGINS](../../19-TOOLS-PLUGINS.md) -- the 23
> validated WASM hook points available to plugin extensions, their lifecycle
> positions, and the bounded execution contract.
>
> **Status (2026-09-29, at `7c556bc0a`): validation only.** The registry still validates
> hook exports at install, but the runtime that executed hooks was removed with
> Runner-v2: `WasmExtension::load` (`crates/roko-cli/src/runner/extension_loader.rs`)
> always fails, so a WASM extension is skipped and no hook on this page is ever called.

---

## 1. Overview

The plugin registry (`crates/roko-plugin/src/registry.rs`) validates the module of
a WASM extension package when it is published and when it is installed: every hook
the extension's manifest declares must be one of a fixed set of 23 names and an
export of the module with the hook's type. The module may import nothing from the
host. The "When" and "Purpose" columns below are where each hook was meant to
run; nothing calls any of them (the status note above).

---

## 2. The 23 Hook Points

### 2.1 Lifecycle Hooks (2)

| Hook | When | Purpose |
|---|---|---|
| `on_init` | Plugin load | Initialize state, validate config |
| `on_shutdown` | Plugin unload | Clean up resources, flush state |

### 2.2 Observation Hooks (3)

| Hook | When | Purpose |
|---|---|---|
| `on_observe` | Signal observed | React to new signals in substrate |
| `on_filter` | Pre-routing | Filter signals before scoring |
| `filter_input` | Pre-composition | Transform or filter input data |

### 2.3 Storage Hooks (2)

| Hook | When | Purpose |
|---|---|---|
| `on_retrieve` | Substrate read | Intercept or augment retrieved data |
| `on_store` | Substrate write | Validate or transform stored data |

### 2.4 Inference Hooks (2)

| Hook | When | Purpose |
|---|---|---|
| `pre_inference` | Before LLM call | Modify prompt, add context, check budget |
| `post_inference` | After LLM response | Process output, extract metadata |

### 2.5 Gate Hooks (1)

| Hook | When | Purpose |
|---|---|---|
| `on_gate` | Gate verdict | React to gate pass/fail decisions |

### 2.6 Action Hooks (2)

| Hook | When | Purpose |
|---|---|---|
| `pre_action` | Before tool execution | Validate parameters, check policy |
| `post_action` | After tool execution | Process results, record outcomes |

### 2.7 Tool Hooks (1)

| Hook | When | Purpose |
|---|---|---|
| `on_tool_call` | Tool dispatch | Intercept tool calls for logging/policy |

### 2.8 Communication Hooks (2)

| Hook | When | Purpose |
|---|---|---|
| `on_message_send` | Outbound message | Transform or validate outgoing messages |
| `on_message_receive` | Inbound message | Process incoming messages |

### 2.9 Cognitive Hooks (1)

| Hook | When | Purpose |
|---|---|---|
| `on_reflect` | Meta-cognition step | Agent self-assessment and adaptation |

### 2.10 Budget Hooks (2)

| Hook | When | Purpose |
|---|---|---|
| `on_cost_update` | Cost recorded | React to cost changes |
| `on_budget_exceeded` | Ceiling hit | Handle budget exhaustion |

### 2.11 Tick Hooks (2)

| Hook | When | Purpose |
|---|---|---|
| `on_tick_start` | Tick begins | Setup per-tick state |
| `on_tick_end` | Tick completes | Cleanup, emit summaries |

### 2.12 Slot Hooks (2)

| Hook | When | Purpose |
|---|---|---|
| `on_slot_assigned` | Task slot assigned | Prepare for task execution |
| `on_slot_completed` | Task slot finished | Record completion, release resources |

---

## 3. Hook Validation

The registry validates WASM modules at admission time:

```rust
const WASM_HOOK_NAMES: [&str; 23] = [
    "on_init", "on_shutdown", "on_observe", "on_filter",
    "filter_input", "on_retrieve", "on_store",
    "pre_inference", "post_inference", "on_gate",
    "pre_action", "post_action", "on_tool_call",
    "on_message_send", "on_message_receive", "on_reflect",
    "on_cost_update", "on_error", "on_budget_exceeded",
    "on_tick_start", "on_tick_end",
    "on_slot_assigned", "on_slot_completed",
];
```

`validate_wasm_abi` rejects a package whose manifest declares no hook, a hook
name outside this set, or the same hook twice, or whose module lacks a declared
hook as an export of type `(i32, i32) -> i64`. There is no way to register another
hook name. Exports the manifest does not declare are not checked.

---

## 4. Resource Bounds

The bounds are checked on the package, at publish and at install; with no runtime, none is
enforced while code runs.

| Bound | Limit | Where it is checked |
|---|---|---|
| **Module size** | 32 MiB | `validate_publishable_manifest`, before parsing the module |
| **Fuel** | `fuel` within 1..=10,000,000 (`MAX_WASM_FUEL`) when set | `validate_wasm_abi`, on the manifest's value |
| **Memory** | `memory_mb` within 1..=256 when set | `validate_wasm_abi`, on the manifest's value |
| **Host access** | none: the module may import nothing | `validate_wasm_abi` |

`fuel` and `memory_mb` may sit in the extension's `config` or under `config.permissions`.

---

## 5. Hook Contract

The ABI the validation checks:

- the module exports `memory` and `roko_alloc: (i32) -> i32`, through which a host would place a
  hook's input in linear memory;
- each declared hook is `(i32, i32) -> i64`: the pointer and length of a JSON payload in, a
  status code out.

No host reads a hook's result, and no status codes or output buffer are defined beyond this.

---

## 6. Relationship to the Immune Graph

None: no hook runs, so no hook sees or changes a tool call before the immune Graph
([12-SAFETY](../../12-SAFETY.md)) does. A plugin's declarative tools are checked and confined by
their handlers ([19-TOOLS-PLUGINS section 5.3](../../19-TOOLS-PLUGINS.md#53-declarative-tools)).

---

## 7. Where Plugin Tools Reach Agents

WASM hooks reach no agent. A plugin's declarative tools do: an agent of roko's own tool loop runs
them in process, a Cursor CLI agent or a Hermes agent over ACP reaches them through a per-call
MCP endpoint, and every other provider, the Claude, Codex and Gemini CLIs among them, refuses a
run that has plugin tools ([MCP Integration](../05-agent/mcp-integration.md#11-plugin-mcp-integration)).

Component-model Store/Bus hostcalls and OpenClaw/legacy one-shot parity remain
open.

---

## 8. Source Locations

| Component | Path |
|---|---|
| Hook name constants | `crates/roko-plugin/src/registry.rs` (line 28) |
| WASM module validation | `crates/roko-plugin/src/registry.rs` |
| Extension hook points | `crates/roko-core/src/extension.rs` |
| Extension loader | `crates/roko-cli/src/runner/extension_loader.rs` |
| Extension chain of serve-hosted runs | `crates/roko-cli/src/serve_runtime.rs` |

---

*New file for v3. The 23 hook names are extracted from the
`WASM_HOOK_NAMES` constant in `crates/roko-plugin/src/registry.rs`.*
