# Plugin SDK

> Depth file for [19-TOOLS-PLUGINS](../../19-TOOLS-PLUGINS.md) -- the `roko-plugin` crate:
> the plugin manifest, trust tiers and capabilities, dependency resolution, the signed
> package contract and the event-source SDK.

---

## 1. Overview

`roko-plugin` (`crates/roko-plugin/`) depends only on roko-core. It parses, validates and
resolves plugins, and runs nothing itself:

- roko-cli turns a plugin's declarative tools into agent tools and runs them
  ([Plugin Loading and Admission](plugin-loading-and-admission.md)), and implements
  `roko config plugins`;
- roko-serve runs the cron and file-watch event sources and registers the scopes of plugin
  webhook triggers;
- the relay (`apps/agent-relay`) stores and serves signed extension packages.

**Modules:**

- `src/manifest.rs` -- the `plugin.toml` schema (`PluginManifestFile`), `parse_manifest`,
  `load_manifest`, `discover_plugins`, `resolve_plugins`, and tier and capability inference
- `src/registry.rs` -- the signed extension package contract: `build_signed_package`,
  `validate_signed_package`, `validate_resolved_registry_graph` and the WASM ABI check
- `src/lib.rs` -- the `EventSource` trait with `CronEventSource`, `FileWatchEventSource` and
  `GitHubEventSource`, the `FeedbackCollector` trait, and `PluginBuilder`

`PluginTier` and `PluginCapability` are defined in `crates/roko-core/src/plugin.rs` and
re-exported. The crate has no tool registry, trigger protocol or dependency module of its own:
those had no caller and were deleted (find-2acc74, `f1386baaf`).

---

## 2. A Plugin's Shape

A plugin is one `plugin.toml`. A minimal plugin with one tool:

```toml
[plugin]
name = "quality"
version = "0.1.0"

[[tools]]
name = "fmt-check"
description = "Check the workspace's formatting"
command = "cargo fmt --all -- --check"
```

Its tier is inferred as `standard` and its capabilities as `exec` alone (under macOS's Seatbelt
the command may then read but not write), and an agent calls the tool as `quality.fmt-check`. Put the file at `plugins/quality/plugin.toml`, or keep it anywhere and run
`roko config plugins install <its directory>`, which copies it to `.roko/plugins/quality/`;
`roko config plugins audit` then shows what the plugin may do.

| Table | Holds | What reads it |
|---|---|---|
| `tier`, `[capabilities]` | The trust tier and what the plugin needs (section 3) | Parsing, and each tool call |
| `[plugin]` | `name`, `version` (semantic), `description`, `author`, `license`, `enabled` | Everything |
| `[sandbox]` | The default sandbox of the plugin's tools | Each tool call |
| `[[prompts]]` | Prompt templates: `name`, `role`, `template`, `description` | `roko config plugins list` and `audit`, which count and name them; nothing renders them |
| `[[profiles]]` | Tool profiles: `name`, `allowed_tools`, `denied_tools`, `description` | `list` and `audit`; nothing applies them |
| `[[tools]]` | Declarative tools: a shell command, a timeout, a working directory, environment, a sandbox | Plan runs |
| `[[triggers]]` | `cron`, `file_watch`, `webhook`, `signal_match` or `manual` | `roko serve` registers a webhook trigger's path and scope; nothing fires a plugin's trigger |
| `[[dependencies]]` | Other plugins, each with an optional version | `resolve_plugins` (section 4) |

Every table but `[[prompts]]` refuses an unknown key. The full format and what parsing checks
are in the chapter, [section 5.1](../../19-TOOLS-PLUGINS.md#51-manifest-format); what a tool
call checks and how its command is confined, in
[section 5.3](../../19-TOOLS-PLUGINS.md#53-declarative-tools).

---

## 3. Tiers and Capabilities

`PluginTier` is how far a plugin is trusted; `PluginCapability` is what it needs:

```rust
// crates/roko-core/src/plugin.rs
pub enum PluginTier {
    Untrusted = 1, // nothing
    Sandboxed = 2, // filesystem reads (the default)
    Standard = 3,  // reads, writes, subprocesses, network
    Trusted = 4,   // and secrets
    Kernel = 5,    // and secrets
}

pub struct PluginCapability {
    pub filesystem_read: bool,
    pub filesystem_write: bool,
    pub network_egress: bool,
    pub secrets: bool,
    pub exec: bool,
}
```

A manifest that declares no tier gets one from its contents: `standard` with tools, `sandboxed`
with profiles, `untrusted` with prompts alone, else `sandboxed`. One that declares no
capabilities gets `PluginCapability::declarative_tools()` (`exec` alone) when it has tools, and
none otherwise. `PluginCapability::denied_by(tier)` names the capabilities a tier does not
permit: a manifest with any fails to parse, as does one with tools and no `exec`, and the tool's
handler checks both again at each call. A plugin tool's permission flags are its plugin's
capabilities.

---

## 4. Dependency Resolution

```rust
pub fn resolve_plugins(discovered: Vec<LoadedPlugin>) -> Result<Vec<LoadedPlugin>>;
```

`resolve_plugins` takes the plugins found in every root and returns one load order. Plugins
that share a name collapse to the highest semantic version (the first discovered of two equal
ones); every dependency must be present, and a cycle fails resolution; a dependency's `version`
is a minimum when bare and a `semver::VersionReq` when it has an operator, `*` or a comma, and a
constraint that is not met only logs a warning. Dependencies come before their dependents, and
plugins ready together are ordered by name. Details:
[section 6.1](../../19-TOOLS-PLUGINS.md#61-dependency-resolution).

---

## 5. Signed Package Contract

The registry module covers extension packages, whose manifest is an `extension.toml` (or
`manifest.toml`, roko-core's `ExtensionManifest`), not a `plugin.toml`. Only the `wasm` tier can
be published, and no WASM runtime runs one
([section 7](../../19-TOOLS-PLUGINS.md#7-bounded-typed-wasm-hooks)).

```rust
pub struct RegistryPackage {
    pub schema_version: u32,          // REGISTRY_SCHEMA_VERSION, 2; schema 1 is still accepted
    pub name: String,
    pub version: String,
    pub sha256: String,               // SHA-256 over the package files
    pub capabilities: Vec<String>,    // as the manifest declares them
    pub dependencies: Vec<String>,
    pub dependency_requirements: BTreeMap<String, String>,
    pub publisher: String,
    pub publisher_public_key: String, // Ed25519, standard base64
    pub signature: String,            // Ed25519 over the canonical envelope, standard base64
    pub files: Vec<RegistryFile>,     // path and base64 contents
}
```

`validate_signed_package` checks:

- the schema version, the package name and the publisher identity;
- each file path is a safe relative path, with at most `MAX_PACKAGE_FILES` (1,024) files and
  `MAX_PACKAGE_BYTES` (64 MiB) decoded;
- the SHA-256 checksum, recomputed over the files (each path and its contents,
  length-prefixed, in path order);
- the manifest, and that the envelope's name, version, capabilities, dependencies and dependency
  requirements match it;
- the WASM module's ABI (`validate_wasm_abi`): no imports, `memory` and `roko_alloc` exported,
  each declared hook one of the 23 and typed `(i32, i32) -> i64`;
- the Ed25519 signature over the envelope's fields.

`validate_resolved_registry_graph` checks a relay's resolution of a root and its dependencies
before an install writes anything: every package valid, one version per name, the root last,
every package after its dependencies, each requirement met, nothing unreachable
([section 6.4](../../19-TOOLS-PLUGINS.md#64-range-aware-validation)).

---

## 6. Event Source SDK

```rust
#[async_trait]
pub trait EventSource: Send + Sync + 'static {
    fn name(&self) -> &str;
    fn kind(&self) -> EventSourceKind;
    async fn start(&self, sender: SignalSender, cancel: CancellationToken) -> Result<()>;
}
```

`CronEventSource` (from `[scheduler]`) and `FileWatchEventSource` (from `[watcher]`, or a list
of paths) are what `roko serve`'s scheduler, file watcher and trigger runtime run.
`GitHubEventSource`, the `FeedbackCollector` trait and `PluginBuilder` have no caller outside
the crate's tests. A plugin manifest cannot declare an event source
([section 12](../../19-TOOLS-PLUGINS.md#12-event-sources-and-feedback-collectors)).

---

## 7. CLI Surface

```bash
roko config plugins list                          # resolved plugins: tier, sandbox, tools
roko config plugins install <path | name[@range]> # a local plugin.toml, or a signed extension from the relay
roko config plugins remove <name>                 # delete .roko/plugins/<name>/
roko config plugins audit                         # capabilities, tier violations, catalog issues; exits 1 on any
roko config plugins publish <dir> --publisher <id> # sign a WASM extension and publish it to the relay
```

---

## 8. Source Locations

| Component | Path |
|---|---|
| Plugin manifest and resolution | `crates/roko-plugin/src/manifest.rs` |
| Signed registry contract | `crates/roko-plugin/src/registry.rs` |
| Event sources and feedback collectors | `crates/roko-plugin/src/lib.rs` |
| Tier and capability types | `crates/roko-core/src/plugin.rs` |
| Plugin loader and declarative tool handlers | `crates/roko-cli/src/runner/extension_loader.rs` |
| Registry install and publish | `crates/roko-cli/src/runner/extension_registry.rs` |
| Dynamic tool registry | `crates/roko-std/src/tool/registry.rs` |
| Per-tier sandbox defaults | `crates/roko-std/src/tool/sandbox_config.rs` |

---

*Derived from: v1/18-tools/14-plugin-sdk.md. roko builds no native-extension ABI and no WASM
runtime: an extension manifest of either tier is refused or skipped. Component-model Store/Bus
hostcalls plus OpenClaw/legacy one-shot parity are open product work.*
