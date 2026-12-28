# Plugin Loading and Admission

> Depth file for [19-TOOLS-PLUGINS](../../19-TOOLS-PLUGINS.md) -- where roko finds plugins and
> extensions, what it checks before and while it runs a plugin's tools, and what stops a run.

---

## 1. Overview

roko reads two kinds of manifest:

- a **plugin**, `plugin.toml` (roko-plugin's `PluginManifestFile`), in `.roko/extensions/`,
  `plugins/` or `.roko/plugins/`, directly or one subdirectory down. Its declarative tools
  become agent tools ([Plugin SDK](plugin-sdk.md));
- an **extension**, `.roko/extensions/<name>/extension.toml` or `manifest.toml` (roko-core's
  `ExtensionManifest`), which joins a run's extension chain. Signed registry packages carry this
  kind.

The manifests are the catalog: `roko.toml` only narrows it, with `[agent] extensions`, an
allow-list that also makes each plugin or extension it names required. Loading lives in
roko-cli's `crates/roko-cli/src/runner/extension_loader.rs`; it is the same for a plan run from
the CLI or from `roko serve`.

---

## 2. Loading Lifecycle

```
discover -> parse -> filter -> resolve -> build tools and handlers -> register -> check each call
```

1. **Discover**: `discover_plugins` on each root, in the order above. A subdirectory's manifest
   that fails to parse is skipped with a warning; one directly in a root stops that root's scan.
2. **Parse**: `parse_manifest` checks the schema, tier, capabilities, sandboxes and commands
   (section 3).
3. **Filter**: a plugin with `enabled = false`, or outside a non-empty `[agent] extensions`, is
   left out.
4. **Resolve**: `resolve_plugins` keeps the highest version of each name, checks dependencies and
   cycles, and orders the plugins.
5. **Build**: `resolve_plugin_tool_catalog` makes a `ToolDef` (`declarative_to_tool_def`) and a
   `DeclarativeToolHandler` for each tool, and fails if a definition has no handler.
6. **Register**: `DynamicToolRegistry::register_plugin` adds the tools beside the built-ins.
   The run hands them to its agents as a local tool runtime.
7. **Check each call**: the handler re-checks the plugin's policy and runs the command under OS
   confinement (section 4).

Nothing unloads or monitors a plugin while a run goes on: the catalog is built once per run.

---

## 3. Admission Checks

**When a manifest is parsed** (`parse_manifest`):

- the TOML matches the schema, and every table but `[[prompts]]` refuses an unknown key;
- the name and version are not empty, and prompt, profile and tool names are unique;
- the declared capabilities are within the tier, and a plugin with tools has `exec`;
- each tool has a command without `$(`, a backtick, `|` or `;` (unless its sandbox sets
  `allow_shell_metacharacters`), and a worktree-relative `working_dir` with an allowed path;
- sandbox paths are worktree-relative without `..` or duplicates, and `env_allowlist` names are
  valid and unique;
- a webhook trigger's path starts with `/` and its scope is a known one.

**When plugins are resolved** (`resolve_plugins`): versions are semantic versions, dependencies
are present, and there is no cycle. An unmet version constraint only logs a warning.

**When a tool is called** (`DeclarativeToolHandler`), before anything is spawned: the
capabilities against the tier, the call's runtime grants, the environment allowlist and the
`secrets` capability, the command against roko-std's `SandboxConfig::validate_command`, and the
working directory against the allowed paths
([chapter section 5.3](../../19-TOOLS-PLUGINS.md#53-declarative-tools)).

**When a signed package is published or installed** (`validate_signed_package`): the checksum,
the publisher's Ed25519 signature, the manifest and the envelope's agreement with it, safe file
paths, at most 1,024 files and 64 MiB, and the WASM module's ABI
([Plugin SDK](plugin-sdk.md#5-signed-package-contract)).

### 3.1 Fail-Fast Startup

A plan run stops before it dispatches anything when:

- its plugin set does not resolve (a missing dependency, a cycle, an invalid version), or a
  plugin tool has no handler;
- a required extension fails: an extension manifest that is not `optional` (and is named in
  `[agent] extensions` when that list is set) fails validation or has the `wasm` or
  `native_rust` tier, or a name in `[agent] extensions` matches no plugin or extension and no
  configured registry provides it (`load_extensions_for_startup`, then
  `initialize_extensions`).

`roko config plugins audit` resolves the same catalog without running anything and reports the
plugins' capabilities, tier violations and catalog issues; it exits 1 when it finds any.

---

## 4. Sandbox Model

Two different sandboxes apply to plugins.

**The manifest's `[sandbox]`** (and a tool's `[tools.sandbox]`), roko-plugin's `SandboxConfig`:
`allowed_paths`, `env_allowlist`, `max_output_bytes` and `allow_shell_metacharacters`. The tool's
handler enforces it, and runs the command as `/bin/sh -c` under OS confinement chosen by
`PluginConfinement`: Seatbelt (`/usr/bin/sandbox-exec`) on macOS, whose profile allows writes
only under `allowed_paths` and network only with `network_egress`; firejail on Linux, with
seccomp, no new privileges, no capabilities, and no network without `network_egress`. A host with
neither refuses every plugin tool call.

**roko-std's per-tier `SandboxConfig`**, recorded for each plugin in the registry:

| Tier | Sandbox | Constraints |
|---|---|---|
| 1 Untrusted | Most restricted | No FS, no network, 64 MB / 5s |
| 2 Sandboxed | Read-only worktree | Deny `.env`, secrets, `.git/config`; no network, 128 MB / 10s |
| 3 Standard | Worktree r/w | Deny `.env`, secrets; network allowed, 256 MB / 30s |
| 4 Trusted | Full access | Full FS, full network, 512 MB / 120s |
| 5 Kernel | Unrestricted | No caps |

`resolve_plugin_tool_catalog` takes the plugin tier's row, replaces its allowed paths with those
of the manifest's `[sandbox]` when it has some, and sets network from the tier and the
`network_egress` capability. No runtime path reads the record, and nothing enforces its memory
and CPU caps.

### 4.1 SandboxConfig

```rust
// crates/roko-std/src/tool/sandbox_config.rs
pub struct SandboxConfig {
    pub allowed_paths: Vec<String>,   // glob patterns
    pub denied_paths: Vec<String>,    // deny takes priority
    pub network_access: bool,
    pub max_memory_mb: u64,           // 0 = unlimited
    pub max_cpu_seconds: u64,         // 0 = unlimited
}
```

Named constructors:
- `SandboxConfig::most_restricted()` -- tier 1
- `SandboxConfig::for_tier_level(n)` -- standard tier defaults
- `SandboxConfig::unrestricted()` -- tier 5

The same type gives roko-agent's sandbox levels their path and network bounds
(`SandboxLevel::effective_policy`, `crates/roko-agent/src/safety/sandbox.rs`).

### 4.2 Validation

`SandboxConfig::validate()` reports:
- Exact overlap between `allowed_paths` and `denied_paths`
- Path traversal (`../`) in allowed or denied paths
- Deny-all wildcard with non-empty allowed paths

No load step calls it.

`SandboxConfig::validate_command()` rejects shell metacharacters:
`|`, `;`, `&&`, `||`, `` ` ``, `$(`, `>`, `<`, `>>`, `<<`, `&`. A plugin tool's handler applies
it at each call unless the tool's sandbox sets `allow_shell_metacharacters`.

---

## 5. What Each Part Does When Loaded

A plugin's tables:

| Part | At load |
|---|---|
| `[[tools]]` | Registered as tools and run by their handlers (section 2) |
| `[[prompts]]` | Counted and listed by `roko config plugins list` and `audit`; nothing renders them |
| `[[profiles]]` | Counted and listed; nothing applies them to a role or a run |
| `[[triggers]]` | `roko serve` registers each webhook trigger's path and scope with its route guard; nothing schedules or fires a plugin's trigger |

Each resolved plugin also joins the run's extension chain as a `PluginExtension`, whose hooks
only log.

An extension manifest, by its `tier` (`PackageTier`):

| `tier` | At load |
|---|---|
| `prompt`, `config_profile`, `declarative` | Joins the chain as a `ManifestExtension`, which logs its start and runs nothing |
| `wasm` | Skipped: `WasmExtension::load` always fails, since roko has no WASM runtime ([WASM Hooks](wasm-hooks-23.md)) |
| `native_rust` | Refused: out-of-tree native code is not supported |

A required extension that is skipped or refused stops the run (section 3.1).

---

## 6. DynamicToolRegistry

Plugin tools are registered through `DynamicToolRegistry`:

```rust
impl DynamicToolRegistry {
    pub fn register_plugin(
        &mut self,
        plugin_name: &str,
        tools: Vec<ToolDef>,
        sandbox: SandboxConfig,
    );
    pub fn sandbox_for(&self, plugin_name: &str) -> Option<&SandboxConfig>;
    pub fn sandbox_for_tool(&self, tool_name: &str) -> Option<&SandboxConfig>;
}
```

Deduplication: when a plugin tool shares a name with an existing entry, the new
entry replaces the old one with a `tracing::warn`. Under one of roko-std's own tools' names
the registry takes roko-std's own definition alone, once: `register()` and
`register_plugin()` return an error for any other. A plugin tool is named
`<plugin>.<tool>` unless its name already has a dot, so it can only share a name with another
dotted name.

---

## 7. Catalog Validation

`validate_tool_catalog()` checks for four issue types:

| Issue | Description |
|---|---|
| `UnhandledTool` | Tool has no handler and is not MCP-dispatched |
| `DuplicateName` | Two tools share the same canonical name |
| `MissingHandler` | Handler exists but no corresponding `ToolDef` |
| `DeprecatedTool` | Tool name matches a deprecated prefix (`legacy.`, `deprecated.`, `old_`) |

MCP tools are exempt from `UnhandledTool` checks since they are dispatched
externally. `roko config plugins audit` runs `validate_tool_catalog_with_handler` over the
built-ins and the plugin tools, with the plugins' handlers.

---

## 8. Source Locations

| Component | Path |
|---|---|
| Plugin manifest parser and resolution | `crates/roko-plugin/src/manifest.rs` |
| Signed registry contract | `crates/roko-plugin/src/registry.rs` |
| Extension manifest | `crates/roko-core/src/extension.rs` |
| SandboxConfig | `crates/roko-std/src/tool/sandbox_config.rs` |
| DynamicToolRegistry | `crates/roko-std/src/tool/registry.rs` |
| Extension loader | `crates/roko-cli/src/runner/extension_loader.rs` |
| Extension registry | `crates/roko-cli/src/runner/extension_registry.rs` |
| Plan-run wiring | `crates/roko-cli/src/graph_execution/plan_runner/run_services.rs` |

---

*Derived from: v1/18-tools/16-plugin-loading.md, and rewritten from the loader as it is.*
